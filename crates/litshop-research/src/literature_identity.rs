//! Host-owned reference re-location; never mutates literature, original study
//! references, dialogue history, or attachment/annotation IDs. Matching a DOI
//! or citation identifies a publication, not identical evidence bytes.
use crate::study_project::{LiteratureSnapshot, MAX_PROJECT_REFERENCES};
use anyhow::{ensure,Result};
use litshop_core::{identifier::normalize_doi,LibraryReader,DesktopSort};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},path::Path};
use unicode_normalization::UnicodeNormalization;

mod folding;
const MAX_CANDIDATES:usize=32;
const MAX_INDEX_ITEMS:usize=2_000_000;
const PAGE:usize=128;

/// Versioned deterministic identity scheme. NFKC data from pinned
/// unicode-normalization 0.1.26; full default casefold data Unicode 15.1.
/// Unicode data upgrades require a new fingerprint scheme, not silent aliasing.
pub const CITATION_IDENTITY_SCHEME:&str="citation-nfkc-u18-casefold-u15.1-v1";

fn fold(value:&str)->String{
    let mut out=String::new();
    for c in value.nfkc(){
        if c.is_whitespace(){continue;}
        match folding::FULL_FOLD.binary_search_by_key(&c, |(k,_)|*k){
            Ok(i)=>out.push_str(folding::FULL_FOLD[i].1),
            Err(_)=>out.push(c),
        }
    }
    // A full fold can introduce combining characters; compose again so
    // canonical-equivalent spellings stay equivalent.
    out.nfkc().filter(|c|!c.is_whitespace()).collect()
}
fn year(value:Option<&str>)->Option<String>{
    let raw=value?.nfkc().collect::<String>();
    let raw=raw.trim();
    let digits=raw.get(..4)?;
    if !digits.bytes().all(|b|b.is_ascii_digit())||digits=="0000"{return None;}
    if raw.len()==4{return Some(digits.to_owned());}
    // An exact ISO bibliographic date supplies a year. A range, unknown
    // year, or free text remains a candidate only.
    let b=raw.as_bytes();
    if !matches!(b.len(),7|10)||b[4]!=b'-'||!b[5..7].iter().all(u8::is_ascii_digit){return None;}
    let month=raw.get(5..7)?.parse::<u8>().ok()?;
    if !(1..=12).contains(&month){return None;}
    if b.len()==10{
        if b[7]!=b'-'||!b[8..10].iter().all(u8::is_ascii_digit){return None;}
        let day=raw.get(8..10)?.parse::<u8>().ok()?;
        if !(1..=31).contains(&day){return None;}
    }
    Some(digits.to_owned())
}
pub fn citation_identity_sha256(snapshot:&LiteratureSnapshot)->Option<String>{
    // A malformed DOI is not absence; do not silently replace it by a weaker
    // bibliographic identity. A valid DOI always takes precedence.
    if snapshot.doi.as_ref().is_some_and(|v|!v.trim().is_empty()){return None;}
    citation_fields_sha256(snapshot)
}
// This comparison-only hash does not change the canonical identity scheme.
// It also lets a valid newly recorded DOI be considered as an owner-review
// suggestion for a retained citation which had no DOI.
fn citation_fields_sha256(snapshot:&LiteratureSnapshot)->Option<String>{
    let title=fold(&snapshot.title);
    let author=fold(snapshot.creators.first()?);
    let year=year(snapshot.date.as_deref())?;
    if title.is_empty()||author.is_empty(){return None;}
    let mut hash=Sha256::new();
    hash.update(CITATION_IDENTITY_SCHEME.as_bytes());
    for field in [title,year,author]{
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    Some(format!("{:x}",hash.finalize()))
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum IdentityBasis{
    OriginalUuid,NormalizedDoi,CitationSha256,TitleOnly,
    /// Full citation tuple comparison with at least one DOI-enriched
    /// suggestion, never a canonical identity or automatically bound unit.
    CitationCandidate,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum IdentityStatus{
    ExactVersion,SameUuidNewer,RelocatedIdentity,Ambiguous,CandidateOnly,Missing,
    Deleted,LibraryUnavailable,IndexUnavailable,UnitUnavailable,
}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct IdentityResolution{
    pub status:IdentityStatus,
    pub local_id:Option<String>,
    pub local_revision:Option<u64>,
    pub candidates:Vec<String>,
    pub basis:Option<IdentityBasis>,
    pub index_generation:Option<String>,
}

impl IdentityResolution{
    fn state(status:IdentityStatus)->Self{
        Self{status,local_id:None,local_revision:None,candidates:Vec::new(),basis:None,index_generation:None}
    }
    fn local(status:IdentityStatus, m:&LiteratureSnapshot,basis:IdentityBasis)->Self{
        Self{status,local_id:Some(m.unit_id.clone()),local_revision:Some(m.revision),
            candidates:Vec::new(),basis:Some(basis),index_generation:None}
    }
}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub enum LibraryIdentityGeneration{Ready(String),LibraryUnavailable,IndexUnavailable}

pub fn probe_reference_generation(root:&Path)->LibraryIdentityGeneration{
    match LibraryReader::open(root){
        Err(_)=>LibraryIdentityGeneration::LibraryUnavailable,
        Ok(library)=>match library.reference_lookup_generation(){
            Ok(g)=>LibraryIdentityGeneration::Ready(g),
            Err(_)=>LibraryIdentityGeneration::IndexUnavailable,
        }
    }
}

fn check(guard:&dyn Fn()->bool)->Result<()>{ensure!(guard(),"Reference resolution cancelled");Ok(())}
fn doi(s:&LiteratureSnapshot)->Option<String>{s.doi.as_deref().and_then(normalize_doi)}

/// Compare two bibliographic snapshots only. It conveys no authority to
/// rewrite a reference, download a file, or replace an existing unit.
pub fn bibliographic_identity_match(original:&LiteratureSnapshot,candidate:&LiteratureSnapshot)->Option<IdentityBasis>{
    if original.validate().is_err()||candidate.validate().is_err()||[original,candidate].iter().any(|s|s.item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE)){return None;}
    if let (Some(a),Some(b))=(doi(original),doi(candidate)){
        return (a==b).then_some(IdentityBasis::NormalizedDoi);
    }
    if let (Some(a),Some(b))=(citation_identity_sha256(original),citation_identity_sha256(candidate)){
        return (a==b).then_some(IdentityBasis::CitationSha256);
    }
    None
}


/// Comparison only for a truly DOI-absent retained citation. A valid new DOI
/// does not become proof of the old source; malformed/conflicting DOI never
/// gains a stronger identity through this path.
fn citation_candidate_matches(original:&LiteratureSnapshot,candidate:&LiteratureSnapshot)->bool{
    if original.validate().is_err()||candidate.validate().is_err()
        ||[original,candidate].iter().any(|s|s.item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE)){
        return false
    }
    let Some(old)=citation_identity_sha256(original) else{return false};
    (citation_identity_sha256(candidate).is_some()||doi(candidate).is_some())
        &&citation_fields_sha256(candidate).as_deref()==Some(old.as_str())
}

fn direct(library:&LibraryReader,snapshot:&LiteratureSnapshot)->Option<IdentityResolution>{
    let m=match library.reference_unit(&snapshot.unit_id){
        Ok(None)=>return None,
        Ok(Some(m))=>m,
        Err(_)=>return Some(IdentityResolution::state(IdentityStatus::UnitUnavailable)),
    };
    if m.deleted{return Some(IdentityResolution::state(IdentityStatus::Deleted));}
    let Ok(current)=LiteratureSnapshot::from_manifest(&m) else{
        return Some(IdentityResolution::state(IdentityStatus::UnitUnavailable));
    };
    let exact=library.historical_manifest(&snapshot.unit_id,snapshot.revision).ok()
        .and_then(|m|LiteratureSnapshot::from_manifest(&m).ok()).is_some_and(|old|snapshot.matches_retained(&old));
    if exact{
        let status=if m.revision==snapshot.revision{IdentityStatus::ExactVersion}else{IdentityStatus::SameUuidNewer};
        Some(IdentityResolution::local(status,&current,IdentityBasis::OriginalUuid))
    }else{
        // Same UUID can itself be divergent/restored from an older copy.
        // Metadata equality of a different revision never proves history.
        let mut r=IdentityResolution::state(IdentityStatus::CandidateOnly);
        r.candidates.push(current.unit_id);r.basis=Some(IdentityBasis::OriginalUuid);Some(r)
    }
}

#[derive(Debug,Clone,PartialEq,Eq,PartialOrd,Ord)]
enum Key{Doi(String),Citation(String),Title(String),EnrichedCitation(String)}
fn key(s:&LiteratureSnapshot)->Key{
    if let Some(d)=doi(s){return Key::Doi(d);}
    if let Some(h)=citation_identity_sha256(s){return Key::Citation(h);}
    Key::Title(fold(&s.title))
}
fn basis(k:&Key)->IdentityBasis{
    match k{Key::Doi(_)=>IdentityBasis::NormalizedDoi,Key::Citation(_)=>IdentityBasis::CitationSha256,Key::Title(_)=>IdentityBasis::TitleOnly,Key::EnrichedCitation(_)=>IdentityBasis::CitationCandidate}
}
fn candidate_keys(m:&LiteratureSnapshot)->Vec<Key>{
    let mut keys=vec![Key::Title(fold(&m.title))];
    if let Some(d)=doi(m){
        keys.push(Key::Doi(d));
        if let Some(h)=citation_fields_sha256(m){keys.push(Key::EnrichedCitation(h));}
    }
    if let Some(h)=citation_identity_sha256(m){keys.push(Key::Citation(h));}
    keys
}
fn requested_keys(original:&LiteratureSnapshot)->Vec<Key>{
    let mut keys=vec![key(original),Key::Title(fold(&original.title))];
    if let Some(h)=citation_identity_sha256(original){keys.push(Key::EnrichedCitation(h));}
    keys
}
/// Include the strict no-DOI candidates as well when newly DOI-enriched
/// variants exist. Even a single enriched variant is only a suggestion;
/// multiple candidates must never make the old canonical identity unique.
fn enriched_suggestions(original:&LiteratureSnapshot,matches:&BTreeMap<Key,Vec<LiteratureSnapshot>>)->Option<Vec<String>>{
    let h=citation_identity_sha256(original)?;
    let enriched=matches.get(&Key::EnrichedCitation(h.clone()))?;
    let mut seen=BTreeSet::new();
    let mut ids=Vec::new();
    // Keep at least one validated DOI-enriched candidate when the strict
    // candidate list is already at the bound. Then interleave both lists.
    let strict=matches.get(&Key::Citation(h)).map(Vec::as_slice).unwrap_or_default();
    let mut has_enriched=false;
    for n in 0..MAX_CANDIDATES{
        for (candidate,is_enriched) in [(enriched.get(n),true),(strict.get(n),false)]{
            if ids.len()>=MAX_CANDIDATES{break}
            let Some(candidate)=candidate else{continue};
            if citation_candidate_matches(original,candidate)&&seen.insert(candidate.unit_id.clone()){
                has_enriched|=is_enriched;
                ids.push(candidate.unit_id.clone());
            }
        }
        if ids.len()>=MAX_CANDIDATES{break}
    }
    has_enriched.then_some(ids)
}
/// Same-generation cached lookup is only a previous index observation. A
/// retained UUID or its selected candidate can be moved outside the writer
/// without publishing a new index generation. Recheck only known IDs and
/// immutable citation witnesses; never scan, rebuild, or import here.
pub(crate) fn recheck_cached_identity(
    library:&LibraryReader,original:&LiteratureSnapshot,cached:&IdentityResolution,
    candidate_budget:&mut usize,guard:&dyn Fn()->bool,
)->Result<IdentityResolution>{
    check(guard)?;
    let unavailable=||IdentityResolution::state(IdentityStatus::IndexUnavailable);
    let prior_direct=matches!(cached.status,IdentityStatus::ExactVersion|IdentityStatus::SameUuidNewer);
    let candidate_current=|id:&str,revision:Option<u64>,basis:IdentityBasis,budget:&mut usize|->Result<bool>{
        check(guard)?;
        let Some(left)=budget.checked_sub(1)else{return Ok(false)};
        *budget=left;
        let Ok(Some(manifest))=library.reference_unit(id)else{return Ok(false)};
        if manifest.deleted||revision.is_some_and(|r|r!=manifest.revision){return Ok(false)}
        let Ok(actual)=LiteratureSnapshot::from_manifest(&manifest)else{return Ok(false)};
        Ok(match basis{
            IdentityBasis::OriginalUuid=>actual.unit_id==original.unit_id,
            IdentityBasis::NormalizedDoi=>bibliographic_identity_match(original,&actual)==Some(IdentityBasis::NormalizedDoi),
            IdentityBasis::CitationSha256=>bibliographic_identity_match(original,&actual)==Some(IdentityBasis::CitationSha256),
            IdentityBasis::CitationCandidate=>citation_candidate_matches(original,&actual),
            IdentityBasis::TitleOnly=>fold(&original.title)==fold(&actual.title)
                &&actual.item_type.as_deref()!=Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE),
        })
    };
    let candidates_current=|ids:&[String],basis:Option<IdentityBasis>,budget:&mut usize|->Result<bool>{
        if ids.is_empty(){return Ok(true)}
        let Some(basis)=basis else{return Ok(false)};
        for id in ids{if !candidate_current(id,None,basis,budget)?{return Ok(false)}}
        Ok(true)
    };
    if let Some(current)=direct(library,original){
        // Direct exact retained history remains authoritative even when an
        // index is not usable. A cached direct *different revision* under
        // the same stamp indicates external change, not an index update.
        if prior_direct && matches!(current.status,IdentityStatus::ExactVersion|IdentityStatus::SameUuidNewer)
            && current.local_revision!=cached.local_revision{return Ok(unavailable())}
        if current.status==IdentityStatus::Deleted&&cached.status==IdentityStatus::Deleted
            &&candidates_current(&cached.candidates,cached.basis,candidate_budget)?{
            return Ok(cached.clone())
        }
        return Ok(current)
    }
    if prior_direct||cached.basis==Some(IdentityBasis::OriginalUuid)
        ||matches!(cached.status,IdentityStatus::Deleted|IdentityStatus::UnitUnavailable|IdentityStatus::LibraryUnavailable){
        // An original present at the cached generation is now physically
        // absent. The generation alone cannot prove a fresh identity search.
        return Ok(unavailable())
    }
    match cached.status{
        IdentityStatus::RelocatedIdentity=>{
            let valid=match (cached.local_id.as_deref(),cached.local_revision,cached.basis){
                (Some(id),Some(rev),Some(basis @ (IdentityBasis::NormalizedDoi|IdentityBasis::CitationSha256)))=>
                    candidate_current(id,Some(rev),basis,candidate_budget)?,
                _=>false,
            };
            if !valid{return Ok(unavailable())}
        }
        IdentityStatus::CandidateOnly|IdentityStatus::Ambiguous=>{
            if !candidates_current(&cached.candidates,cached.basis,candidate_budget)?{return Ok(unavailable())}
        }
        _=>{}
    }
    check(guard)?;
    Ok(cached.clone())
}

/// Indexed generation-bound batch resolution: one bounded paged pass for all
/// missing UUIDs, no arbitrary filesystem scan or implicit index rebuild.
/// Only minimal requested candidate keys are retained, not the full library.
/// A stale projection or changed generation returns IndexUnavailable rather
/// than asserting a false Missing/unique match.
fn lookup(library:&LibraryReader, wanted:&BTreeSet<Key>, generation:&str,guard:&dyn Fn()->bool)
    ->Result<BTreeMap<Key,Vec<LiteratureSnapshot>>>{
    let mut matches:BTreeMap<Key,Vec<LiteratureSnapshot>>=BTreeMap::new();
    let mut cursor=None;
    let mut scanned=0usize;
    loop{
        check(guard)?;
        let page=library.desktop_page(DesktopSort::default(),None,cursor.as_ref(),PAGE)?;
        for row in page.items{
            check(guard)?;
            scanned+=1;
            ensure!(scanned<=MAX_INDEX_ITEMS,"Reference identity lookup budget exhausted");
            let m=library.reference_unit(&row.id)?.ok_or_else(||anyhow::anyhow!("Indexed reference unit is absent"))?;
            ensure!(!m.deleted&&m.revision==row.revision&&m.title==row.title,"Indexed reference identity changed");
            // An invalid optional DOI or date must not falsely match. Core
            // metadata is not automatically a valid research reference.
            if m.metadata.item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE){continue;}
            let s=LiteratureSnapshot{
                unit_id:m.id,revision:m.revision,title:m.title,doi:m.metadata.doi,url:m.metadata.url,
                creators:m.metadata.creators,date:m.metadata.date,publication:m.metadata.publication,item_type:m.metadata.item_type,result_seal_sha256:None,
            };
            for k in candidate_keys(&s).into_iter().filter(|k|wanted.contains(k)){
                let found=matches.entry(k).or_default();
                if found.len()<MAX_CANDIDATES{found.push(s.clone());}
            }
        }
        match page.next{Some(next)=>cursor=Some(next),None=>break}
    }
    check(guard)?;
    ensure!(library.reference_lookup_generation()?==generation,"Indexed reference lookup generation changed");
    Ok(matches)
}

pub fn resolve_reference_identity(root:&Path,snapshot:&LiteratureSnapshot,guard:&dyn Fn()->bool)
    ->Result<IdentityResolution>{
    Ok(resolve_reference_identities(root,std::slice::from_ref(snapshot),guard)?.remove(0))
}

pub fn resolve_reference_identities(root:&Path,snapshots:&[LiteratureSnapshot],guard:&dyn Fn()->bool)
    ->Result<Vec<IdentityResolution>>{
    ensure!(snapshots.len()<=MAX_PROJECT_REFERENCES,"Reference lookup exceeds project bounds");
    for snapshot in snapshots{snapshot.validate()?;}
    check(guard)?;
    let library=match LibraryReader::open(root){
        Ok(l)=>l,
        Err(_)=>return Ok(vec![IdentityResolution::state(IdentityStatus::LibraryUnavailable);snapshots.len()]),
    };
    let generation=library.reference_lookup_generation().ok();
    let mut outcomes=snapshots.iter().map(|s|direct(&library,s)).collect::<Vec<_>>();
    let unresolved=outcomes.iter().enumerate().filter(|(_,v)|v.is_none()||v.as_ref().is_some_and(|r|r.status==IdentityStatus::Deleted))
        .flat_map(|(i,_)|requested_keys(&snapshots[i])).collect::<BTreeSet<_>>();
    let matches=match (&generation,unresolved.is_empty()){
        (_,true)=>Some(BTreeMap::new()),
        (Some(g),false)=>match lookup(&library,&unresolved,g,guard){
            Ok(m)=>Some(m),Err(e)=>{check(guard)?;let _=e;None},
        },
        (None,false)=>None,
    };
    for (i,slot) in outcomes.iter_mut().enumerate(){
        check(guard)?;
        if snapshots[i].item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE){
            if slot.is_none(){*slot=Some(IdentityResolution::state(IdentityStatus::Missing));}
            continue;
        }
        if slot.is_none(){
            let k=key(&snapshots[i]);
            *slot=Some(match &matches{
                None=>IdentityResolution::state(IdentityStatus::IndexUnavailable),
                Some(m)=>if let Some(ids)=enriched_suggestions(&snapshots[i],m){
                    let mut r=IdentityResolution::state(IdentityStatus::CandidateOnly);
                    r.basis=Some(IdentityBasis::CitationCandidate);
                    r.candidates=ids;
                    r
                }else{
                    let (effective,found)=match m.get(&k).map(Vec::as_slice).filter(|v|!v.is_empty()){
                        Some(v)=>(k,v),
                        None=>{
                            let title=Key::Title(fold(&snapshots[i].title));
                            let v=m.get(&title).map(Vec::as_slice).unwrap_or(&[]);
                            (title,v)
                        }
                    };
                    match found{
                        []=>IdentityResolution::state(IdentityStatus::Missing),
                        [one] if !matches!(effective,Key::Title(_)) && bibliographic_identity_match(&snapshots[i],one).is_some()=>{
                            IdentityResolution::local(IdentityStatus::RelocatedIdentity,one,basis(&effective))
                        }
                        many=>{
                            let status=if matches!(effective,Key::Title(_))||many.len()==1{IdentityStatus::CandidateOnly}else{IdentityStatus::Ambiguous};
                            let mut r=IdentityResolution::state(status);
                            r.basis=Some(basis(&effective));
                            r.candidates=many.iter().map(|s|s.unit_id.clone()).collect();
                            r
                        }
                    }
                }
            });
        }
        if let Some(r)=slot.as_mut(){
            if r.status==IdentityStatus::Deleted{
                // Deletion is explicit history, not permission to resurrect.
                // Report matching replacements as owner-review candidates only.
                if let Some(m)=matches.as_ref(){
                    if let Some(ids)=enriched_suggestions(&snapshots[i],m){
                        r.basis=Some(IdentityBasis::CitationCandidate);r.candidates=ids;
                    }else{
                        let k=key(&snapshots[i]);
                        if let Some(found)=m.get(&k){
                            r.basis=Some(basis(&k));
                            r.candidates=found.iter().map(|s|s.unit_id.clone()).collect();
                        }
                    }
                }
            }
            r.index_generation=generation.clone();
        }
    }
    if let Some(g)=generation.as_deref(){
        if !library.reference_lookup_generation().is_ok_and(|current|current==g){
            for slot in outcomes.iter_mut(){
                if let Some(r)=slot.as_mut(){
                    r.index_generation=None;
                    if r.status==IdentityStatus::Deleted{r.candidates.clear();r.basis=None;}
                    if r.basis!=Some(IdentityBasis::OriginalUuid) && matches!(r.status,
                        IdentityStatus::RelocatedIdentity|IdentityStatus::Ambiguous|IdentityStatus::CandidateOnly|IdentityStatus::Missing){
                        *r=IdentityResolution::state(IdentityStatus::IndexUnavailable);
                    }
                }
            }
        }
    }
    check(guard)?;
    // Results are never an authorization to read or rewrite a candidate.
    // The sidecar binds these to the generation and uses scoped host tools.
    Ok(outcomes.into_iter().map(Option::unwrap).collect())
}

#[cfg(test)]
mod tests;
