// Owned TS/XPI compatibility fixtures; no third-party execution.
use super::*;
#[test]
fn owned_exact_parent_scope_revision_worker()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned parent")?;let private=lib.create("Private parent")?;
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;
  lib.add_attachment(&id,&file)?;lib.add_note(&id,"Owned note")?;lib.add_note(&private,"Hidden note")?;
  let m=lib.load(&id)?;let att=&m.attachments[0];
  lib.add_annotation(&id,litshop_core::AnnotationInput{attachment_id:att.id.clone(),kind:"highlight".into(),text:"Owned quote".into(),comment:"Owned comment".into(),page:Some(1),timestamp_ms:None,anchor:json!({}),color:Some("#ffff00".into())})?;
  let m=lib.load(&id)?;let rev=m.revision;let private_m=lib.load(&private)?;
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?.with_selection(vec![id.clone()],None)?;
  assert_eq!(permission("items.parent"),Some(READ));
  for bad in [
    json!({"id":private_m.notes[0].id,"expectedRevision":private_m.revision,"expectedParent":private}),
    json!({"id":m.notes[0].id,"expectedRevision":rev-1,"expectedParent":id}),
    json!({"id":m.notes[0].id,"expectedRevision":rev,"expectedParent":private}),
    json!({"id":id,"expectedRevision":rev,"expectedParent":id}),
    json!({"id":m.notes[0].id,"expectedRevision":rev,"expectedParent":id,"recursive":true}),
  ]{assert!(bridge.invoke("items.parent",bad).is_err());}
  let direct=bridge.invoke("items.parent",json!({"id":m.notes[0].id,"expectedRevision":rev,"expectedParent":id}))?;
  assert_eq!(direct["nativeID"],id);
  for forbidden in ["Owned note","Hidden note","Private parent","relative_path","sha256"]{assert!(!direct.to_string().contains(forbidden));}
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned exact parent","version":"1","applications":{"zotero":{"id":"parent-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned exact parent","version":"1","lit_plugin":{"id":"parent-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
    async function startup(){
      const parent=Zotero.getActiveZoteroPane().getSelectedItems()[0];
      const child=await Zotero.Items.getAsync(parent.getNotes()[0]);
      if((await child.getParentItemAsync()).id!==parent.id||typeof parent.id!=='__IDTYPE__')throw Error('note parent');
      const attachment=await Zotero.Items.getAsync(parent.getAttachments()[0]);
      if((await attachment.getParentItemAsync()).id!==parent.id)throw Error('attachment parent');
      const annotation=await Zotero.Items.getAsync('__ANN__');
      if((await annotation.getParentItemAsync()).id!==attachment.id)throw Error('annotation parent');
      let stale=false;try{await child.getParentItemAsync()}catch(e){stale=true;}
      if(!stale)throw Error('stale child parent allowed');
      await Zotero.Items.getAsync(child.id);
      if((await child.getParentItemAsync()).numNotes()!==2)throw Error('fresh current parent');
      if(await parent.getParentItemAsync()!==undefined)throw Error('regular item parent');
      return true;
    } function shutdown(){}
  "#.replace("__IDTYPE__",if legacy{"number"}else{"string"}).replace("__ANN__",&m.annotations[0].id);
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{if m=="items.parent"{self.calls+=1;if self.calls==4{self.writer.add_note(&self.id,"Fresh note")?;}}self.inner.invoke(m,p)}
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
 }
 Ok(())
}

#[test]
fn owned_exact_parent_requires_read_before_bridge()->Result<()>{
 let td=tempfile::tempdir()?;let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned parent denial","version":"1","lit_plugin":{"id":"parent-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
 async function startup():Promise<boolean>{
  const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
  let denial=false;try{await item.getParentItemAsync()}catch(e){denial=String(e).includes('permission denied');}
  if(!denial)throw Error('READ bypass');return denial;
 } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize}
 impl Bridge for Denial{
  fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"selection":[{"id":"owned","nativeID":"owned","numericId":42,"kind":"note","itemType":"note","revision":1,"parentNativeID":"parent","parentNumericId":43}]}))}
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized call reached native bridge")}
 }
 let mut d=Denial{calls:0};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
