// Owned fixtures only; exact annotation attachment snapshot and continuation.
use super::*;
#[test]
fn owned_exact_annotation_pages_and_counts()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned parent")?;let private=lib.create("Private parent")?;
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;
  lib.add_attachment(&id,&file)?;lib.add_attachment(&private,&file)?;
  let att=lib.load(&id)?.attachments[0].id.clone();
  let annotate=|lib:&mut Library,text:&str|lib.add_annotation(&id,litshop_core::AnnotationInput{attachment_id:att.clone(),kind:"highlight".into(),text:text.into(),comment:"Owned comment".into(),page:Some(1),timestamp_ms:None,anchor:json!({}),color:Some("#ffff00".into())});
  annotate(&mut lib,"alpha")?;annotate(&mut lib,"beta")?;
  let m=lib.load(&id)?;let other=lib.load(&private)?;
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?.with_selection(vec![id.clone()],None)?;
  let query=json!({"id":att,"version":m.attachments[0].version,"expectedRevision":m.revision,"after":null,"snapshot":null,"limit":1});
  assert_eq!(bridge.invoke("annotations.count",json!({"id":att,"version":m.attachments[0].version,"expectedRevision":m.revision}))?,json!({"revision":m.revision,"count":2}));
  let first=bridge.invoke("annotations.list",query.clone())?;
  assert_eq!(first["items"].as_array().unwrap().len(),1);
  assert_eq!(first["snapshot"].as_str().unwrap().len(),64);
  assert!(!first.to_string().contains("relative_path"));
  let mut next=query.clone();next["after"]=first["next"].clone();next["snapshot"]=first["snapshot"].clone();
  let page=bridge.invoke("annotations.list",next.clone())?;
  assert_eq!(page["items"].as_array().unwrap().len(),1);assert!(page["next"].is_null());assert_ne!(page["items"][0]["nativeID"],first["items"][0]["nativeID"]);
  for (field,value) in [("id",json!(other.attachments[0].id)),("version",json!(999)),("expectedRevision",json!(m.revision-1)),("after",json!("forged")),("snapshot",json!("f".repeat(64))),("limit",json!(101))]{
   let mut bad=next.clone();bad[field]=value;assert!(bridge.invoke("annotations.list",bad).is_err(),"{field}");
  }
  let reg=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned annotation pages","version":"1","applications":{"zotero":{"id":"annotation-pages-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned annotation pages","version":"1","lit_plugin":{"id":"annotation-pages-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
   async function startup(){
     const p=Zotero.getActiveZoteroPane().getSelectedItems()[0], a=await Zotero.Items.getAsync(p.getAttachments()[0]);
     if(a.numAnnotations()!==2||!a.hasAnnotations())throw Error('cached count');
     const page=await a.getAnnotationsPage(null,1);
     let denied=false;try{await a.getAnnotationsPage({...page.next},1)}catch(e){denied=true;}
     if(!denied)throw Error('forged continuation accepted');
     denied=false;try{await a.getAnnotationsPage(page.next,1)}catch(e){denied=true;}
     if(!denied)throw Error('annotation list continued after external revision change');
     await Zotero.Items.getAsync(a.id);
     if(await a.numAnnotationsAsync()!==3||(await a.getAnnotationsAsync()).length!==3||typeof a.getAnnotations()[0].id!=='__IDTYPE__')throw Error('fresh exact traversal');
     return true;
   } function shutdown(){}
  "#.replace("__IDTYPE__",if legacy{"number"}else{"string"});
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
  let plugin=reg.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,att:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{if m=="annotations.list"{self.calls+=1;if self.calls==2{self.writer.add_annotation(&self.id,litshop_core::AnnotationInput{attachment_id:self.att.clone(),kind:"highlight".into(),text:"gamma".into(),comment:String::new(),page:Some(1),timestamp_ms:None,anchor:json!({}),color:None})?;}}self.inner.invoke(m,p)}
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),att:att.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(reg.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
  assert_eq!(wrapped.calls,3);
 }
 Ok(())
}
#[test]
fn owned_exact_annotations_requires_read()->Result<()>{
 let td=tempfile::tempdir()?;let reg=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned annotation denial","version":"1","lit_plugin":{"id":"annotations-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 package(&xpi,manifest,("bootstrap.ts",r#"async function startup():Promise<boolean>{
 const a=Zotero.getActiveZoteroPane().getSelectedItems()[0];
 try{await a.getAnnotationsPage(null,1)}catch(e){return String(e).includes('permission denied');}
 return false;
 } function shutdown(){}"#))?;
 let plugin=reg.install_xpi(&xpi)?;
 struct Denied{calls:usize}
 impl Bridge for Denied{
  fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"selection":[{"id":"owned","nativeID":"owned","numericId":42,"kind":"attachment","itemType":"attachment","revision":1,"attachmentVersion":1,"annotationCount":1}]}))}
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized bridge reached")}
 }
 let mut denied=Denied{calls:0};
 let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(reg.run(&plugin.manifest.id,&plugin.manifest.version,&mut denied,&opts)?.startup_result,true);assert_eq!(denied.calls,0);Ok(())
}
