//! Main SQLite disposable reverse projection. Explicit bounded rebuild,
//! generation/closure seal and exact candidate revalidation. No sidecar.
use super::*;
use rusqlite::OptionalExtension;
const VERSION: i64 = 2;
const MAX_BUILD_EDGES: usize = 200_000;
const MAX_BUILD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BUILD_NOTES: usize = 100_000;
const MAX_PACK_BUILD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BacklinkIndexReport {
    pub complete: bool,
    pub units: usize,
    pub notes: usize,
    pub edges: usize,
    pub warnings: Vec<String>,
}
pub(crate) fn install_schema(db: &Connection) -> Result<()> {
    db.execute_batch("
    CREATE TABLE IF NOT EXISTS note_backlink_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),format INTEGER NOT NULL,generation TEXT NOT NULL,units_identity TEXT NOT NULL,seal TEXT NOT NULL,complete INTEGER NOT NULL,units INTEGER NOT NULL,edges INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS note_backlink_sources(unit_id TEXT PRIMARY KEY,revision INTEGER NOT NULL,manifest_sha TEXT NOT NULL,complete INTEGER NOT NULL,notes INTEGER NOT NULL,edges INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS note_backlink_documents(unit_id TEXT NOT NULL,note_id TEXT NOT NULL,note_revision INTEGER NOT NULL,document_sha TEXT NOT NULL,edges INTEGER NOT NULL,PRIMARY KEY(unit_id,note_id));
    CREATE TABLE IF NOT EXISTS note_backlink_edges(source_unit TEXT NOT NULL,source_note TEXT NOT NULL,source_block TEXT NOT NULL,occurrence INTEGER NOT NULL,target_unit TEXT NOT NULL,target_attachment TEXT,target_version INTEGER,target_annotation TEXT,target_block TEXT,hit TEXT NOT NULL,PRIMARY KEY(source_unit,source_note,source_block,occurrence));
    CREATE INDEX IF NOT EXISTS note_backlink_target ON note_backlink_edges(target_unit,source_unit,source_note,source_block,occurrence);
    CREATE TRIGGER IF NOT EXISTS note_backlink_doc_insert AFTER INSERT ON note_backlink_documents BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_doc_update AFTER UPDATE ON note_backlink_documents BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_doc_delete AFTER DELETE ON note_backlink_documents BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_edge_insert AFTER INSERT ON note_backlink_edges BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_edge_update AFTER UPDATE ON note_backlink_edges BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_edge_delete AFTER DELETE ON note_backlink_edges BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_source_insert AFTER INSERT ON note_backlink_sources BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_source_update AFTER UPDATE ON note_backlink_sources BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    CREATE TRIGGER IF NOT EXISTS note_backlink_source_delete AFTER DELETE ON note_backlink_sources BEGIN UPDATE note_backlink_state SET complete=0 WHERE singleton=1 AND complete=1; END;
    ")?;
    Ok(())
}
fn hash_field(h: &mut Sha256, v: &[u8]) {
    h.update((v.len() as u64).to_le_bytes());
    h.update(v);
}
fn hash_row(h: &mut Sha256, row: &rusqlite::Row<'_>, cols: usize) -> Result<u64> {
    let mut bytes = 0u64;
    for i in 0..cols {
        match row.get_ref(i)? {
            rusqlite::types::ValueRef::Null => h.update([0]),
            rusqlite::types::ValueRef::Integer(n) => {
                h.update([1]);
                h.update(n.to_le_bytes());
            }
            rusqlite::types::ValueRef::Text(v) => {
                h.update([2]);
                hash_field(h, v);
                bytes = bytes.saturating_add(v.len() as u64);
            }
            _ => bail!("invalid backlink seal row"),
        }
    }
    Ok(bytes)
}
fn seal(db: &Connection) -> Result<(String, usize, usize)> {
    let mut h = Sha256::new();
    h.update(b"lit-note-backlink-v2");
    let mut bytes = 0u64;
    let mut units = 0usize;
    let mut edges = 0usize;
    let mut p=db.prepare("SELECT unit_id,revision,manifest_sha,complete,notes,edges FROM note_backlink_sources ORDER BY unit_id")?;
    let mut rows = p.query([])?;
    while let Some(row) = rows.next()? {
        units += 1;
        ensure!(units <= MAX_UNITS, "backlink inventory limit");
        bytes = bytes.saturating_add(hash_row(&mut h, row, 6)?);
        ensure!(bytes <= MAX_BUILD_BYTES, "backlink seal byte limit");
    }
    drop(rows);
    drop(p);
    h.update(b"documents");
    let mut p=db.prepare("SELECT unit_id,note_id,note_revision,document_sha,edges FROM note_backlink_documents ORDER BY unit_id,note_id")?;
    let mut rows = p.query([])?;
    let mut notes = 0usize;
    while let Some(row) = rows.next()? {
        notes += 1;
        bytes = bytes.saturating_add(hash_row(&mut h, row, 5)?);
        ensure!(
            notes <= MAX_BUILD_NOTES && bytes <= MAX_BUILD_BYTES,
            "backlink document seal limit"
        );
    }
    drop(rows);
    drop(p);
    h.update(b"edges");
    let mut p=db.prepare("SELECT source_unit,source_note,source_block,occurrence,target_unit,target_attachment,target_version,target_annotation,target_block,hit FROM note_backlink_edges ORDER BY source_unit,source_note,source_block,occurrence")?;
    let mut rows = p.query([])?;
    while let Some(row) = rows.next()? {
        edges += 1;
        bytes = bytes.saturating_add(hash_row(&mut h, row, 10)?);
        ensure!(
            edges <= MAX_BUILD_EDGES && bytes <= MAX_BUILD_BYTES,
            "backlink seal limit"
        );
    }
    Ok((hex::encode(h.finalize()), units, edges))
}
fn closure(db: &Connection) -> Result<bool> {
    // Every exact current committed native unit (including tombstones) has
    // one matching receipt. Each receipt owns the exact counted edge set.
    Ok(!db.query_row("SELECT EXISTS(SELECT 1 FROM unit_projection u LEFT JOIN note_backlink_sources s ON s.unit_id=u.id WHERE s.unit_id IS NULL OR s.revision!=u.revision OR s.manifest_sha!=u.manifest_sha256 OR s.complete!=1) OR EXISTS(SELECT 1 FROM note_backlink_sources s LEFT JOIN unit_projection u ON u.id=s.unit_id WHERE u.id IS NULL OR s.edges!=(SELECT count(*) FROM note_backlink_edges e WHERE e.source_unit=s.unit_id) OR s.notes!=(SELECT count(*) FROM note_backlink_documents d WHERE d.unit_id=s.unit_id)) OR EXISTS(SELECT 1 FROM note_backlink_documents d LEFT JOIN note_backlink_sources s ON s.unit_id=d.unit_id WHERE s.unit_id IS NULL OR d.edges!=(SELECT count(*) FROM note_backlink_edges e WHERE e.source_unit=d.unit_id AND e.source_note=d.note_id)) OR EXISTS(SELECT 1 FROM note_backlink_edges e LEFT JOIN note_backlink_documents d ON d.unit_id=e.source_unit AND d.note_id=e.source_note WHERE d.unit_id IS NULL OR json_extract(e.hit,'$.source_note_revision') IS NOT d.note_revision OR json_extract(e.hit,'$.source_document_sha256') IS NOT d.document_sha)",[],|r|r.get::<_,bool>(0))?)
}
impl Library {
    /// Explicit versioned rebuild into the existing library.sqlite transaction.
    /// On failure rollback old derived rows; stale old generation never serves.
    pub fn rebuild_note_backlink_index(&self) -> Result<BacklinkIndexReport> {
        let generation = generation_for_scan(self)?;
        // Durable unready intent before any attempted rebuild. If the
        // process dies or hard capacity/verification aborts the transaction,
        // old same-generation rows cannot silently regain readiness.
        self.db.execute(
            "UPDATE note_backlink_state SET complete=0 WHERE singleton=1",
            [],
        )?;
        let unit_root = self.root.join("units");
        let unit_identity = index::stat_identity(&unit_root, true)?;
        let mut ids = Vec::new();
        let mut report = BacklinkIndexReport {
            complete: true,
            units: 0,
            notes: 0,
            edges: 0,
            warnings: vec![],
        };
        for (i, e) in fs::read_dir(&unit_root)?.enumerate() {
            ensure!(i < MAX_UNITS, "backlink inventory bound");
            let os = e?.file_name();
            if let Some(id) = os.to_str().filter(|s| validate_id(s).is_ok()) {
                ids.push(id.to_owned());
            } else {
                report.complete = false;
                if report.warnings.len() < MAX_WARNINGS {
                    report
                        .warnings
                        .push("unrecognized native unit directory".into());
                }
            }
        }
        ids.sort_unstable();
        let tx = self.db.unchecked_transaction()?;
        tx.execute_batch("DELETE FROM note_backlink_state;DELETE FROM note_backlink_edges;DELETE FROM note_backlink_documents;DELETE FROM note_backlink_sources;")?;
        let mut total_body = 0u64;
        let mut pack_remaining = MAX_PACK_BUILD_BYTES;
        for id in ids {
            let mut budget = pack_budget();
            budget.bytes = budget.bytes.min(pack_remaining);
            let before = budget.bytes;
            let result = (|| -> Result<(UnitManifest, String, Vec<(String,u64,String,usize)>, Vec<NoteBacklink>)> {
                let (m, snapshot) = fresh_load(self, &id, &mut budget)?;
                let prior =
                    index::projection_state(&tx, &id)?.context("missing committed projection")?;
                ensure!(prior.revision == m.revision, "source revision differs");
                let mut hits = Vec::new();
                let mut notes = Vec::new();
                if !m.deleted {
                    for note in m.notes.iter().filter(|n| n.document.is_some()) {
                        ensure!(
                            report.notes.saturating_add(notes.len()) < MAX_BUILD_NOTES,
                            "backlink note count bound"
                        );
                        total_body =
                            total_body.saturating_add(note.document.as_ref().unwrap().size);
                        ensure!(total_body <= MAX_BUILD_BYTES, "backlink source byte bound");
                        let (v, sha, rev) =
                            document(&unit_root.join(&id), note, snapshot.as_ref(), &mut budget)?;
                        let title: String = text(&v, "title")?.chars().take(512).collect();
                        let links=extract_links(&v)?;notes.push((note.id.clone(),rev,sha.clone(),links.len()));
                        for r in links {
                            ensure!(
                                report.edges.saturating_add(hits.len()) < MAX_BUILD_EDGES,
                                "backlink edge bound"
                            );
                            hits.push(NoteBacklink {
                                source_unit_id: id.clone(),
                                source_unit_revision: m.revision,
                                source_note_id: note.id.clone(),
                                source_note_revision: rev,
                                source_block_id: r.block_id,
                                source_document_sha256: sha.clone(),
                                occurrence: r.occurrence,
                                source_link: r.source_link,
                                source_note_title: title.clone(),
                            });
                        }
                    }
                }
                Ok((m, prior.manifest_sha256, notes, hits))
            })();
            pack_remaining = pack_remaining.saturating_sub(before.saturating_sub(budget.bytes));
            match result {
                Ok((m, sha, notes, hits)) => {
                    tx.execute(
                        "INSERT INTO note_backlink_sources VALUES(?1,?2,?3,1,?4,?5)",
                        params![id, m.revision, sha, notes.len(), hits.len()],
                    )?;
                    for (note, rev, sha, count) in &notes {
                        tx.execute(
                            "INSERT INTO note_backlink_documents VALUES(?1,?2,?3,?4,?5)",
                            params![id, note, rev, sha, count],
                        )?;
                    }
                    for hit in &hits {
                        let s = &hit.source_link;
                        let raw = serde_json::to_string(hit)?;
                        total_body = total_body.saturating_add(raw.len() as u64);
                        ensure!(
                            total_body <= MAX_BUILD_BYTES,
                            "backlink projection byte bound"
                        );
                        tx.execute("INSERT INTO note_backlink_edges VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![hit.source_unit_id,hit.source_note_id,hit.source_block_id,hit.occurrence,s["unit_id"].as_str(),s["attachment_id"].as_str(),s["attachment_version"].as_u64(),s["annotation_id"].as_str(),s["block_id"].as_str(),raw])?;
                    }
                    report.units += 1;
                    report.notes += notes.len();
                    report.edges += hits.len();
                }
                Err(e) => {
                    report.complete = false;
                    if report.warnings.len() < MAX_WARNINGS {
                        report.warnings.push(format!("unit {id}: {e:#}"));
                    }
                    if let Some(p) = index::projection_state(&tx, &id)? {
                        tx.execute(
                            "INSERT INTO note_backlink_sources VALUES(?1,?2,?3,0,0,0)",
                            params![id, p.revision, p.manifest_sha256],
                        )?;
                    }
                }
            }
        }
        report.complete &= closure(&tx)?;
        ensure!(
            generation_for_scan(self)? == generation
                && index::stat_identity(&unit_root, true)? == unit_identity,
            "source changed during backlink rebuild"
        );
        let (digest, units, edges) = seal(&tx)?;
        report.complete &= edges == report.edges;
        tx.execute(
            "INSERT INTO note_backlink_state VALUES(1,?1,?2,?3,?4,?5,?6,?7)",
            params![
                VERSION,
                generation,
                unit_identity,
                digest,
                report.complete,
                units,
                edges
            ],
        )?;
        tx.commit()?;
        Ok(report)
    }
}
pub(super) fn query(lib: &Library, q: &NoteBacklinkQuery) -> Result<Option<NoteBacklinkPage>> {
    let gen = generation_for_scan(lib)?;
    let state:Option<(i64,String,String,String,bool,usize,usize)>=lib.db.query_row("SELECT format,generation,units_identity,seal,complete,units,edges FROM note_backlink_state WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
    let Some((version, generation, units_identity, digest, complete, units, edges)) = state else {
        return Ok(None);
    };
    if version != VERSION
        || !complete
        || generation != gen
        || units_identity != index::stat_identity(&lib.root.join("units"), true)?
        || !closure(&lib.db)?
        || seal(&lib.db)? != (digest, units, edges)
    {
        return Ok(None);
    }
    let after = q.after.as_ref();
    if after.is_some_and(|c| c.incomplete || c.block_id.is_none()) {
        return Ok(None);
    }
    let cursor = after
        .map(|c| {
            (
                c.unit_id.as_str(),
                c.note_id.as_deref().unwrap_or(""),
                c.block_id.as_deref().unwrap_or(""),
                c.occurrence.unwrap_or(0),
            )
        })
        .unwrap_or(("", "", "", 0));
    let mut stmt=lib.db.prepare("SELECT hit FROM note_backlink_edges WHERE target_unit=?1 AND (?2 IS NULL OR target_attachment=?2) AND (?3 IS NULL OR target_version=?3) AND (?4 IS NULL OR target_annotation=?4) AND (?5 IS NULL OR target_block=?5) AND (source_unit,source_note,source_block,occurrence)>(?6,?7,?8,?9) ORDER BY source_unit,source_note,source_block,occurrence LIMIT ?10")?;
    let mut rows = stmt.query(params![
        q.target.unit_id,
        q.target.attachment_id,
        q.target.attachment_version,
        q.target.annotation_id,
        q.target.block_id,
        cursor.0,
        cursor.1,
        cursor.2,
        cursor.3,
        q.limit + 1
    ])?;
    let mut hits = Vec::new();
    let mut more = false;
    let mut bytes = 0usize;
    let mut proof_budget = pack_budget();
    let mut proof_bytes = 0u64;
    while let Some(row) = rows.next()? {
        let raw = row.get_ref(0)?.as_str()?;
        if hits.len() == q.limit || bytes.saturating_add(raw.len()) > MAX_PAGE_HIT_BYTES {
            more = true;
            break;
        }
        let hit: NoteBacklink = serde_json::from_str(raw)?;
        ensure!(
            q.target.matches(&hit.source_link),
            "indexed backlink target differs"
        );
        let doc = lib.verify_note_backlink_budgeted(&hit, &mut proof_budget)?;
        proof_bytes = proof_bytes.saturating_add(serde_json::to_vec(&doc)?.len() as u64);
        ensure!(
            proof_bytes <= PAGE_BYTES,
            "indexed source verification page budget exhausted"
        );
        bytes += raw.len();
        hits.push(hit);
    }
    let next = if more {
        let h = hits
            .last()
            .context("indexed backlink page made no progress")?;
        Some(NoteBacklinkCursor {
            generation: gen,
            target: q.target.clone(),
            unit_id: h.source_unit_id.clone(),
            note_id: Some(h.source_note_id.clone()),
            block_id: Some(h.source_block_id.clone()),
            occurrence: Some(h.occurrence),
            incomplete: false,
        })
    } else {
        None
    };
    Ok(Some(NoteBacklinkPage {
        hits,
        next,
        warnings: vec![],
        scan_complete: !more,
        scanned_units: 0,
        scanned_notes: 0,
        target_unit_status: match fresh_load(lib, &q.target.unit_id, &mut pack_budget()) {
            Ok((m, _)) if m.deleted => "deleted",
            Ok(_) => "live",
            Err(_) => "missing_or_unverified",
        }
        .into(),
        indexed: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    #[ignore = "actual 10k native mixed literature including structured note authorities; performance fixture"]
    fn actual_mixed_10k_backlink_projection_profile() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut lib = Library::open(d.path())?;
        let target = lib.create("rare backlink target")?;
        let other = lib.create("common backlink target")?;
        let mut ids = Vec::new();
        let start = std::time::Instant::now();
        for from in (0..9998).step_by(64) {
            let records = (from..(from + 64).min(9998))
                .map(|i| MetadataBatchRecord {
                    title: format!("Synthetic literature {i:05}"),
                    metadata: Metadata::default(),
                })
                .collect::<Vec<_>>();
            let receipt =
                lib.ingest_metadata_batch(&new_metadata_batch_operation_id(), &records)?;
            ensure!(receipt.complete, "metadata source fixture incomplete");
            ids.extend(receipt.entries.into_iter().map(|e| e.unit_id));
        }
        let mut expected = BTreeSet::new();
        // A genuine mixed source catalog: 10k native units; 200 structured
        // note-bearing units with exact typed references (5 rare, 195 common).
        // Remaining units intentionally metadata-only, not fabricated notes.
        for (i, id) in ids.iter().step_by(49).take(200).enumerate() {
            let dest = if i < 5 { &target } else { &other };
            if i < 5 {
                expected.insert(id.clone());
            }
            let note = json!({"format_version":1,"note_id":Uuid::new_v4().to_string(),"revision":1,"title":"Synthetic research note","blocks":[{"id":Uuid::new_v4().to_string(),"content":{"kind":"reference","source":{"unit_id":dest,"label":"research citation"}}}]});
            lib.add_structured_note(id, &note, "synthetic typed note", &[])?;
        }
        let prepare_ms = start.elapsed().as_millis();
        let query = NoteBacklinkQuery {
            target: NoteLinkTarget {
                unit_id: target,
                attachment_id: None,
                attachment_version: None,
                annotation_id: None,
                block_id: None,
            },
            after: None,
            limit: 50,
        };
        let start = std::time::Instant::now();
        let mut q = query.clone();
        let mut actual = BTreeSet::new();
        let mut pages = 0;
        loop {
            let p = lib.note_backlinks(&q)?;
            ensure!(
                !p.indexed && p.warnings.is_empty(),
                "scanner source incomplete {:?}",
                p.warnings
            );
            actual.extend(p.hits.into_iter().map(|h| h.source_unit_id));
            pages += 1;
            if let Some(c) = p.next {
                q.after = Some(c)
            } else {
                ensure!(p.scan_complete, "scanner incomplete");
                break;
            }
        }
        ensure!(actual == expected, "scanner oracle mismatch");
        let scanner_ms = start.elapsed().as_secs_f64() * 1000.;
        let start = std::time::Instant::now();
        let report = lib.rebuild_note_backlink_index()?;
        let rebuild_ms = start.elapsed().as_secs_f64() * 1000.;
        ensure!(
            report.complete && report.units == 10000 && report.notes == 200 && report.edges == 200,
            "rebuild mismatch {:?}",
            report.warnings
        );
        let mut samples = Vec::new();
        for _ in 0..10 {
            let start = std::time::Instant::now();
            let p = lib.note_backlinks(&query)?;
            ensure!(
                p.indexed
                    && p.scan_complete
                    && p.hits
                        .into_iter()
                        .map(|h| h.source_unit_id)
                        .collect::<BTreeSet<_>>()
                        == expected,
                "indexed oracle mismatch"
            );
            samples.push(start.elapsed().as_secs_f64() * 1000.);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "{}",
            serde_json::json!({"native_units":10000,"structured_note_units":200,"typed_hits":5,"source_prepare_ms":prepare_ms,"scanner_complete_ms":scanner_ms,"scanner_pages":pages,"explicit_rebuild_ms":rebuild_ms,"indexed_query_samples_ms":samples,"indexed_query_p50_ms":samples[5],"indexed_query_p95_ms":samples[9],"exact_oracle":true,"scope":"actual Core API same synthetic mixed units; not cross-app"})
        );
        Ok(())
    }
    #[test]
    fn main_sqlite_backlink_seal_rebuild_stale_corruption_and_source_only() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let a = lib.create("source")?;
        let b = lib.create("target")?;
        let note = Uuid::new_v4().to_string();
        let block = Uuid::new_v4().to_string();
        let doc = json!({"format_version":1,"note_id":note,"revision":1,"title":"note","blocks":[{"id":block,"content":{"kind":"reference","source":{"unit_id":b,"label":"exact"}}}]});
        lib.add_structured_note(&a, &doc, "exact", &[])?;
        let q = NoteBacklinkQuery {
            target: NoteLinkTarget {
                unit_id: b.clone(),
                attachment_id: None,
                attachment_version: None,
                annotation_id: None,
                block_id: None,
            },
            after: None,
            limit: 20,
        };
        // Simulate pre-backlink main schema, preserving unrelated derived
        // attachment coverage and searchable row identity on additive open.
        let source = td.path().join("plain.txt");
        fs::write(&source, b"source coverage witness")?;
        lib.add_attachment(&a, &source)?;
        let coverage = lib.source_coverage(&a)?;
        let before_row: i64 = lib.db.query_row(
            "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='text_segment'",
            [&a],
            |r| r.get(0),
        )?;
        lib.db.execute_batch("DROP TABLE note_backlink_edges;DROP TABLE note_backlink_documents;DROP TABLE note_backlink_sources;DROP TABLE note_backlink_state;")?;
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.source_coverage(&a)?, coverage);
        let after_row: i64 = lib.db.query_row(
            "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='text_segment'",
            [&a],
            |r| r.get(0),
        )?;
        assert_eq!(before_row, after_row);
        let scan = lib.note_backlinks(&q)?;
        assert!(!scan.indexed);
        assert_eq!(scan.hits.len(), 1);
        let r = lib.rebuild_note_backlink_index()?;
        assert!(r.complete);
        assert_eq!(r.edges, 1);
        let page = lib.note_backlinks(&q)?;
        assert!(page.indexed);
        assert!(page.scan_complete);
        assert_eq!(page.hits, scan.hits);
        // Candidate corruption and attempted state-only ready repair cannot
        // conceal source rows: triggers + seal and closure force scanner.
        lib.db.execute("DELETE FROM note_backlink_edges", [])?;
        lib.db
            .execute("UPDATE note_backlink_state SET complete=1", [])?;
        let fallback = lib.note_backlinks(&q)?;
        assert!(!fallback.indexed);
        assert_eq!(fallback.hits, scan.hits);
        lib.rebuild_note_backlink_index()?;
        let pack = root.join("units").join(&a).join(UNIT_META_FILE);
        let bytes = fs::read(&pack)?;
        let mtime = fs::metadata(&pack)?.modified()?;
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        let replace = |b: &[u8]| -> Result<()> {
            let mut f = OpenOptions::new().write(true).truncate(true).open(&pack)?;
            f.write_all(b)?;
            f.sync_all()?;
            f.set_times(std::fs::FileTimes::new().set_modified(mtime))?;
            Ok(())
        };
        replace(&bad)?;
        let fallback = lib.note_backlinks(&q)?;
        assert!(!fallback.indexed && !fallback.scan_complete);
        assert!(fallback.hits.is_empty());
        replace(&bytes)?;
        let rev = lib.load(&a)?.revision;
        lib.delete(&a)?;
        assert!(!lib.note_backlinks(&q)?.indexed);
        assert!(lib.note_backlinks(&q)?.hits.is_empty());
        assert!(lib.rebuild_note_backlink_index()?.complete);
        assert!(lib.note_backlinks(&q)?.indexed);
        lib.restore_revision(&a, rev)?;
        assert!(!lib.note_backlinks(&q)?.indexed);
        assert_eq!(lib.note_backlinks(&q)?.hits.len(), 1);
        let pack = td.path().join("a.lit");
        lib.export_lit(&a, &pack)?;
        let mut restored = Library::open(td.path().join("restored"))?;
        restored.import_lit(&pack)?;
        let r = restored.rebuild_note_backlink_index()?;
        assert!(r.complete);
        let p = restored.note_backlinks(&q)?;
        assert!(p.indexed);
        assert_eq!(p.target_unit_status, "missing_or_unverified");
        assert_eq!(p.hits.len(), 1);
        let rr = restored.root().to_owned();
        drop(restored);
        for n in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
            let p = rr.join(n);
            if p.exists() {
                fs::remove_file(p)?;
            }
        }
        let restored = Library::open(&rr)?;
        assert!(!restored.note_backlinks(&q)?.indexed);
        assert!(restored.rebuild_note_backlink_index()?.complete);
        assert!(restored.note_backlinks(&q)?.indexed);
        Ok(())
    }
}
