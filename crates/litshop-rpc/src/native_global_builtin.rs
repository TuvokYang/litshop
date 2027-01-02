//! Device-global packaged Skills/Workflows preference only. The physical
//! native settings owner supplies the already displayed view and verifies
//! its root/lifetime. No renderer path, arbitrary scope, external resource
//! or prompt mutation is accepted. Reuse the existing Policy transaction.
use anyhow::{ensure,Result};
use litshop_research::study_extensions::{global_catalog,global_builtin_selections,Policy};
use serde_json::Value;
use std::{collections::BTreeMap,path::Path};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NativeGlobalBuiltinPublication{Applied,Rejected,Uncertain}
struct Row{id:String,digest:String,module:&'static str,name:String,selected:bool}
pub(super) struct GlobalBuiltinWitness{revision:u64,rows:BTreeMap<String,Row>}
pub(super) struct GlobalBuiltinChange<'a>{row:&'a Row,enabled:bool}
impl GlobalBuiltinWitness{
 /// Bind immutable shipped document digest and actual selected bool to the
 /// exact displayed native view. No digest/body or internal path crosses it.
 pub(super) fn capture(value:&Value,revision:u64)->Option<Self>{
  let rows=value.get("resources")?.as_array()?;
  let catalog=global_catalog();
  if rows.is_empty()||rows.len()!=catalog.entries.len()||rows.len()>16{return None}
  let mut witnesses=BTreeMap::new();
  for r in rows{
   let id=r.get("id")?.as_str()?;let module=r.get("module")?.as_str()?;let name=r.get("name")?.as_str()?;
   let resource=catalog.entries.iter().find(|entry|entry.source.is_none()&&matches!(entry.module,"skills"|"workflows")&&
     entry.id.replace('/',".")==id&&entry.module==module&&entry.title==name)?;
   let selected=r.get("selected")?.as_bool()?;
   // This is the pristine read-only local owner projection, before the
   // physical GUI independently enables a dedicated Apply affordance.
   if r.get("level")?.as_str()?!="global"||r.get("revision")?.as_u64()?!=revision||r.get("editable")?.as_bool()?||
      r.get("effective")?.as_bool()?!=selected||r.get("applied").is_some(){return None}
   if witnesses.insert(id.to_string(),Row{id:resource.id.clone(),digest:resource.digest.clone(),module:resource.module,name:resource.title.clone(),selected}).is_some(){return None}
  }
  Some(Self{revision,rows:witnesses})
 }
 pub(super) fn change(&self,id:&str,revision:u64,enabled:bool)->Option<GlobalBuiltinChange<'_>>{
  if revision!=self.revision{return None}
  let row=self.rows.get(id)?;if row.selected==enabled{return None}
  Some(GlobalBuiltinChange{row,enabled})
 }
}
fn actual_selected(registry:&Path,row:&Row)->Result<bool>{
 let rows=global_builtin_selections(registry)?;
 let mut found=rows.iter().filter(|r|r.id==row.id&&r.module==row.module&&r.name==row.name);
 let first=found.next();ensure!(first.is_some()&&found.next().is_none(),"Packaged resource changed");
 Ok(first.expect("checked resource").selected)
}
/// Actual publication, deliberately synchronous here; caller must arrange
/// a trusted native owner operation with verified current callback, never
/// call from a renderer callback or an Agent tool. SQLite may wait for its
/// ordinary lock, so use an owner-controlled worker (see integration plan).
pub(super) fn publish(registry:&Path,change:GlobalBuiltinChange<'_>,verify:impl Fn()->bool)->NativeGlobalBuiltinPublication{
 use NativeGlobalBuiltinPublication::*;
 let row=change.row;let catalog=global_catalog();
 if !catalog.entries.iter().any(|r|r.source.is_none()&&r.id==row.id&&r.module==row.module&&r.title==row.name&&r.digest==row.digest)||!verify(){
  return Rejected
 }
 // First read is existing-only and must prove the unchanged prior bool;
 // an unavailable/corrupt policy never masquerades as default enabled.
 if actual_selected(registry,row).ok()!=Some(row.selected)||!verify(){return Rejected}
 // Policy::open is the existing trusted owner initializer. A first Apply
 // may create the previously absent DB; ordinary reads never do.
 let Ok(mut policy)=Policy::open(registry)else{return Rejected};
 if !verify(){return Rejected}
 // The existing transaction independently re-evaluates old selection and
 // exact packaged digest at write time. Scope is fixed in Rust, not wire.
 if policy.apply_global_builtin_checked(&catalog,&row.id,&row.digest,row.selected,change.enabled,&verify).is_err(){
  // SQLite commit failure could have crossed publication. Never retry or
  // claim unchanged; the owner obtains a real new settings snapshot.
  return Uncertain
 }
 drop(policy);
 // Actual commit must be followed by guarded readback. If publication
 // became unobservable or another owner changed it, report uncertainty.
 if !verify()||actual_selected(registry,row).ok()!=Some(change.enabled)||!verify(){return Uncertain}
 Applied
}
