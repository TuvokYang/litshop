//! Read-only bibliographic projections for legacy Zotero RDF and Citavi
//! exchange XML. Use only source fields; never fetch linked locations or
//! use account-linked IDs as native identities.
use super::{
    csl_record,
    mods::{parse_tree, Node},
    validate_notes, Record,
};
use anyhow::{ensure, Result};
use litshop_core::identifier::{normalize_doi, normalize_isbn};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn opaque(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}
fn item_type(t: &str) -> &str {
    match t.to_ascii_lowercase().as_str() {
        "journalarticle" | "article" | "journal article" => "article-journal",
        "book" => "book",
        "booksection" | "bookchapter" => "chapter",
        "conferencepaper" => "paper-conference",
        "thesis" => "thesis",
        "report" => "report",
        "webpage" | "internetdocument" => "webpage",
        "magazinearticle" => "article-magazine",
        "newspaperarticle" => "article-newspaper",
        "patent" => "patent",
        "dataset" => "dataset",
        "manuscript" => "manuscript",
        _ => "document",
    }
}
fn http_url(s: &str) -> Option<String> {
    let mut url = url::Url::parse(s).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    // No user account query strings or fragments are followed. Preserve only
    // explicit bibliography URL fields in the imported metadata.
    url.set_fragment(None);
    Some(url.into())
}
fn descendants<'a>(n: &'a Node, key: &str, out: &mut Vec<&'a Node>) {
    for c in &n.children {
        if c.name == key {
            out.push(c);
        }
        descendants(c, key, out);
    }
}
pub(super) fn parse_rdf(text: &str) -> Result<Vec<Record>> {
    let root = parse_tree(text)?;
    ensure!(root.name == "RDF", "not RDF XML");
    let mut nodes = BTreeMap::new();
    for n in &root.children {
        if let Some(key) = n.attr("about") {
            ensure!(nodes.insert(key, n).is_none(), "duplicate RDF subject");
        }
    }
    let mut claimed = BTreeSet::new();
    for n in &root.children {
        if n.name != "Memo" && n.name != "Attachment" {
            for r in n.children("isReferencedBy") {
                if let Some(key) = r.attr("resource") {
                    claimed.insert(key);
                }
            }
        }
    }
    let mut records = vec![];
    for n in &root.children {
        let key = n.attr("about").unwrap_or("");
        if n.name == "Attachment" || n.name == "Memo" && claimed.contains(key) {
            continue;
        }
        if n.name == "Memo" {
            let note = n.child_text("value").unwrap_or_default();
            if note.trim().is_empty() {
                continue;
            }
            let mut r = csl_record(&json!({"title":"Standalone imported note","type":"document"}))?;
            r.notes = vec![note];
            validate_notes(&r.notes)?;
            r.metadata
                .extra
                .insert("rdf_source_key".into(), opaque(key));
            records.push(r);
            continue;
        }
        let Some(title) = n.child_text("title") else {
            continue;
        };
        let ty = n.child_text("itemType").unwrap_or_else(|| n.name.clone());
        let mut v = json!({"title":title,"type":item_type(&ty)});
        for (k, dest) in [
            ("date", "date"),
            ("publisher", "publisher"),
            ("volume", "volume"),
            ("issue", "issue"),
            ("pages", "page"),
            ("description", "abstract"),
            ("language", "language"),
        ] {
            if let Some(x) = n.child_text(k) {
                v[dest] = json!(x);
            }
        }
        if let Some(host) = n.one("isPartOf") {
            let mut ts = vec![];
            descendants(host, "title", &mut ts);
            if let Some(t) = ts.first() {
                v["container-title"] = json!(t.all_text());
            }
        }
        for i in n.children("identifier") {
            let s = i.all_text();
            if let Some(rest) = s.strip_prefix("ISBN ") {
                if let Some(isbn) = normalize_isbn(rest) {
                    v["ISBN"] = json!(isbn);
                }
            } else if let Some(doi) = normalize_doi(&s) {
                v["DOI"] = json!(doi);
            } else if let Some(url) = http_url(&s) {
                v["URL"] = json!(url);
            }
        }
        for (parent, role) in [
            ("authors", "author"),
            ("editors", "editor"),
            ("translators", "translator"),
        ] {
            if let Some(p) = n.one(parent) {
                let mut people = vec![];
                descendants(p, "Person", &mut people);
                let values=people.iter().filter_map(|p|{
     let family=p.child_text("surname").or_else(||p.child_text("familyName"));let given=p.child_text("givenName").or_else(||p.child_text("firstName"));
     if family.is_some()||given.is_some(){Some(json!({"family":family.unwrap_or_default(),"given":given.unwrap_or_default()}))}else{p.child_text("name").map(|s|json!({"literal":s}))}
    }).collect::<Vec<_>>();
                if !values.is_empty() {
                    v[role] = json!(values);
                }
            }
        }
        let mut r = csl_record(&v)?;
        let mut note_keys = vec![];
        let mut relation_rows = vec![];
        let mut attachment_count = 0usize;
        for rel in n.children("relation") {
            if let Some(target) = rel.attr("resource") {
                relation_rows.push(json!({"target":opaque(target)}));
            }
        }
        for rel in n.children("isReferencedBy") {
            if let Some(target) = rel.attr("resource") {
                match nodes.get(target) {
                    Some(m) if m.name == "Memo" => {
                        if let Some(note) = m.child_text("value") {
                            r.notes.push(note);
                            let note_key = opaque(target);
                            note_keys.push(note_key.clone());
                            for related in m.children("relation") {
                                if let Some(t) = related.attr("resource") {
                                    relation_rows
                                        .push(json!({"from_note":note_key,"target":opaque(t)}));
                                }
                            }
                        }
                    }
                    Some(m) if m.name == "Attachment" => attachment_count += 1,
                    _ => relation_rows.push(json!({"target":opaque(target),"unresolved":true})),
                }
            }
        }
        validate_notes(&r.notes)?;
        if !key.is_empty() {
            r.metadata
                .extra
                .insert("rdf_source_key".into(), opaque(key));
        }
        r.metadata
            .extra
            .insert("rdf_note_keys".into(), serde_json::to_string(&note_keys)?);
        r.metadata.extra.insert(
            "rdf_relations".into(),
            serde_json::to_string(&relation_rows)?,
        );
        if attachment_count > 0 {
            r.metadata.extra.insert(
                "rdf_unresolved_attachments".into(),
                attachment_count.to_string(),
            );
        }
        records.push(r);
    }
    Ok(records)
}

pub(super) fn parse_citavi(text: &str) -> Result<Vec<Record>> {
    let root = parse_tree(text)?;
    ensure!(root.name == "CitaviExchangeData", "not Citavi exchange XML");
    let people = root
        .one("Persons")
        .into_iter()
        .flat_map(|p| p.children("Person"))
        .filter_map(|n| Some((n.attr("id")?, n)))
        .collect::<BTreeMap<_, _>>();
    let mut authors: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    // Citavi OnetoN relation text stores source reference ID followed by
    // semicolon-separated person IDs; optional :ordinal suffix stays internal.
    if let Some(rels) = root.one("ReferenceAuthors") {
        for rel in rels.children("OnetoN") {
            let s = rel.all_text();
            let ids = s.split(';').collect::<Vec<_>>();
            if ids.len() >= 2 {
                if let Some(target) = root
                    .one("References")
                    .and_then(|r| {
                        r.children("Reference")
                            .find(|n| n.attr("id") == Some(ids[0]))
                    })
                    .and_then(|r| r.attr("id"))
                {
                    for part in &ids[1..] {
                        let id = part.split(':').next().unwrap_or(part);
                        if let Some(person) = people.get(id) {
                            if let Some(f) = person.child_text("LastName") {
                                let given = person.child_text("FirstName").unwrap_or_default();
                                authors
                                    .entry(target)
                                    .or_default()
                                    .push(if given.is_empty() {
                                        json!({"literal":f})
                                    } else {
                                        json!({"family":f,"given":given})
                                    });
                            }
                        }
                    }
                }
            }
        }
    }
    let mut used = BTreeSet::new();
    let mut records = vec![];
    let knowledge = root.one("KnowledgeItems");
    for n in root
        .one("References")
        .into_iter()
        .flat_map(|r| r.children("Reference"))
    {
        let Some(title) = n.child_text("Title") else {
            continue;
        };
        let id = n.attr("id").unwrap_or("");
        let ty = n.child_text("ReferenceType").unwrap_or_default();
        let mut csl = json!({"title":title,"type":item_type(&ty)});
        if let Some(names) = authors.get(id) {
            csl["author"] = json!(names);
        }
        for (k, dest) in [
            ("Year", "date"),
            ("Date", "date"),
            ("Publisher", "publisher"),
            ("PlaceOfPublication", "publisher-place"),
            ("Periodical", "container-title"),
            ("Volume", "volume"),
            ("Issue", "issue"),
            ("PageRange", "page"),
            ("DOI", "DOI"),
            ("ISBN", "ISBN"),
            ("ISSN", "ISSN"),
            ("Abstract", "abstract"),
            ("CitationKey", "citation-key"),
        ] {
            if let Some(x) = n.child_text(k) {
                if csl.get(dest).is_none() {
                    csl[dest] = json!(x);
                }
            }
        }
        if let Some(u) = n.child_text("OnlineAddress").and_then(|u| http_url(&u)) {
            csl["URL"] = json!(u);
        }
        let mut record = csl_record(&csl)?;
        let mut notes_info = vec![];
        let mut linked_knowledge = BTreeSet::new();
        for k in knowledge
            .into_iter()
            .flat_map(|n| n.children("KnowledgeItem"))
            .filter(|k| k.child_text("ReferenceID").as_deref() == Some(id))
        {
            if let Some(kid) = k.attr("id") {
                used.insert(kid);
                linked_knowledge.insert(kid.to_owned());
            }
            let mut info = knowledge_info(k);
            if let Some(note) = knowledge_note(k) {
                info["note_index"] = json!(record.notes.len());
                info["status"] = json!("note_text_imported");
                record.notes.push(note);
            } else {
                info["status"] = json!("no_note_text; preserve source metadata");
            }
            notes_info.push(info);
        }
        validate_notes(&record.notes)?;
        record
            .metadata
            .extra
            .insert("citavi_source_key".into(), opaque(id));
        record.metadata.extra.insert(
            "citavi_knowledge_items".into(),
            serde_json::to_string(&notes_info)?,
        );
        let location_ids = root
            .one("Locations")
            .into_iter()
            .flat_map(|x| x.children("Location"))
            .filter(|l| l.child_text("ReferenceID").as_deref() == Some(id))
            .filter_map(|l| l.attr("id"))
            .collect::<BTreeSet<_>>();
        if !location_ids.is_empty() {
            record.metadata.extra.insert(
                "citavi_unresolved_locations".into(),
                location_ids.len().to_string(),
            );
        }
        let mut annotation_ids = BTreeSet::new();
        let mut unresolved = vec![];
        for ann in root
            .one("Annotations")
            .into_iter()
            .flat_map(|x| x.children("Annotation"))
        {
            if let Some(location) = ann
                .child_text("LocationID")
                .filter(|value| location_ids.contains(value.as_str()))
            {
                if let Some(id) = ann.attr("id") {
                    annotation_ids.insert(id.to_owned());
                }
                unresolved.push(json!({"source_key":ann.attr("id").map(opaque),"location_key":opaque(&location),"raw_quads":ann.child_text("Quads"),"visible":ann.child_text("Visible"),"status":"unresolved source attachment; no native annotation invented"}));
            }
        }
        if !unresolved.is_empty() {
            record.metadata.extra.insert(
                "citavi_unresolved_annotations".into(),
                serde_json::to_string(&unresolved)?,
            );
        }
        let mut links = vec![];
        for link in root
            .one("EntityLinks")
            .into_iter()
            .flat_map(|x| x.children("EntityLink"))
        {
            let source = link.child_text("SourceID").unwrap_or_default();
            let target = link.child_text("TargetID").unwrap_or_default();
            if linked_knowledge.contains(&source)
                || linked_knowledge.contains(&target)
                || annotation_ids.contains(&source)
                || annotation_ids.contains(&target)
            {
                links.push(json!({"source_key":opaque(&source),"target_key":opaque(&target),"source_type":link.child_text("SourceType"),"target_type":link.child_text("TargetType"),"relation_type":link.child_text("RelationType")}));
            }
        }
        if !links.is_empty() {
            record
                .metadata
                .extra
                .insert("citavi_entity_links".into(), serde_json::to_string(&links)?);
        }
        records.push(record);
    }
    // Standalone project knowledge remains an independent native note unit
    // rather than being guessed into an unrelated reference.
    for k in knowledge
        .into_iter()
        .flat_map(|n| n.children("KnowledgeItem"))
    {
        if k.attr("id").is_some_and(|id| used.contains(id)) {
            continue;
        }
        if let Some(text) = knowledge_note(k) {
            let title = k
                .child_text("CoreStatement")
                .filter(|s| s.len() <= 16384)
                .unwrap_or_else(|| "Imported Citavi knowledge item".into());
            let mut r = csl_record(&json!({"title":title,"type":"document"}))?;
            r.notes = vec![text];
            validate_notes(&r.notes)?;
            r.metadata.extra.insert(
                "citavi_knowledge_items".into(),
                serde_json::to_string(&vec![knowledge_info(k)])?,
            );
            records.push(r);
        }
    }
    Ok(records)
}
fn knowledge_note(n: &Node) -> Option<String> {
    let core = n.child_text("CoreStatement").unwrap_or_default();
    let text = n.child_text("Text").unwrap_or_default();
    let note = if core == text || text.is_empty() {
        core
    } else if core.is_empty() {
        text
    } else {
        format!("{core}\n\n{text}")
    };
    (!note.is_empty()).then_some(note)
}
fn knowledge_info(n: &Node) -> Value {
    json!({"source_key":n.attr("id").map(opaque),"knowledge_type":n.child_text("KnowledgeItemType"),"quotation_type":n.child_text("QuotationType"),"quotation_index":n.child_text("QuotationIndex"),"page_range":n.child_text("PageRange"),"page_range_number":n.child_text("PageRangeNumber")})
}
