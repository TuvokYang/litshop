//! Independently implemented compatibility validation against a pinned public
//! structural data model. No Zotero application code or runtime fetch.
use serde::Deserialize;
use std::collections::{BTreeMap,BTreeSet};
use std::sync::OnceLock;
pub(crate) const JSON:&str=include_str!("../schema/zotero-schema-v48-structural.json");
#[derive(Deserialize)]
struct Schema{version:u32,types:BTreeMap<String,Type>}
#[derive(Deserialize)]
struct Type{fields:Vec<(String,Option<String>)>,creators:Vec<(String,bool)>}
fn catalog()->&'static Schema{
    static C:OnceLock<Schema>=OnceLock::new();
    C.get_or_init(||{
        let s:Schema=serde_json::from_str(JSON).expect("pinned structural schema");
        assert_eq!(s.version,48);assert_eq!(s.types.len(),40);
        s
    })
}
pub(crate) fn type_name(name:&str)->Option<&'static str>{
    // Explicit native legacy alias, not a new official Zotero type.
    let name=if name=="software"{"computerProgram"}else{name};
    catalog().types.get_key_value(name).map(|(key,_)|key.as_str())
}
pub(crate) fn regular(kind:&str)->bool{
    type_name(kind).is_some_and(|t|!matches!(t,"note"|"attachment"|"annotation"))
}
pub(crate) fn known_fields()->&'static BTreeSet<String>{
    static F:OnceLock<BTreeSet<String>>=OnceLock::new();
    F.get_or_init(||{
        let mut set=BTreeSet::from(["itemType".into(),"dateAdded".into(),"dateModified".into(),"arXiv".into(),"title".into()]);
        for t in catalog().types.values(){for (name,base) in &t.fields{set.insert(name.clone());if let Some(b)=base{set.insert(b.clone());}}}
        set
    })
}
pub(crate) fn known_field(field:&str)->bool{known_fields().contains(field)}
fn ty(kind:&str)->Option<&'static Type>{catalog().types.get(type_name(kind)?)}
pub(crate) fn actual_field(kind:&str,requested:&str)->Option<(&'static str,Option<&'static str>)>{
    let t=ty(kind)?;
    // Direct valid fields win. A base request maps to its official actual
    // field only when exactly present in this type's pinned data.
    t.fields.iter().find(|(name,_)|name==requested)
        .or_else(||t.fields.iter().find(|(_,base)|base.as_deref()==Some(requested)))
        .map(|(name,base)|(name.as_str(),base.as_deref()))
}
fn native_shared_base(field:&str)->bool{
    matches!(field,"title"|"date"|"publicationTitle"|"publisher"|"place"|"volume"|"pages"|"edition"|"language"|"shortTitle"|"journalAbbreviation"|"DOI"|"ISBN"|"ISSN"|"PMID"|"citationKey"|"url"|"abstractNote")
}
/// Map a valid actual or base field to the native authority. Shared
/// structurally typed bases map to their canonical native field; other
/// fields retain their exact type-specific storage key. Arbitrary extra
/// source keys are never accepted as schema fields.
pub(crate) fn storage_field(kind:&str,field:&str)->Option<&'static str>{
    if field=="arXiv"&&regular(kind){return Some("arXiv");} // documented Lit extension
    let (actual,base)=actual_field(kind,field)?;
    Some(match base{Some(b) if native_shared_base(b)=>b,_=>actual})
}
pub(crate) fn creator_allowed(kind:&str,role:&str)->bool{
    ty(kind).is_some_and(|t|t.creators.iter().any(|(r,_)|r==role))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn official_structural_aliases_and_roles(){
        assert_eq!(storage_field("thesis","university"),Some("publisher"));
        assert_eq!(storage_field("case","caseName"),Some("title"));
        assert_eq!(storage_field("case","dateDecided"),Some("date"));
        assert_eq!(storage_field("bookSection","publicationTitle"),Some("publicationTitle"));
        assert_eq!(storage_field("report","reportType"),Some("reportType"));
        assert_eq!(storage_field("document","volume"),None);
        assert_eq!(storage_field("book","programmingLanguage"),None);
        assert!(!creator_allowed("book","director")&&creator_allowed("film","director"));
        assert!(!regular("attachment")&&!regular("arbitrary"));
    }
}
