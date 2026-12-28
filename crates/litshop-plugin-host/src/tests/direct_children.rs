// Owned TS and XPI fixtures only; never execute third-party code.
use super::*;
#[test]
fn owned_direct_children_exact_scope_revision_worker()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned item")?;let private=lib.create("Private item")?;
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;
  lib.add_attachment(&id,&file)?;lib.add_note(&id,"Owned note")?;lib.add_note(&private,"Hidden note")?;
  let m=lib.load(&id)?;let rev=m.revision;let private_rev=lib.load(&private)?.revision;
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?.with_selection(vec![id.clone()],None)?;
  assert_eq!(permission("items.children"),Some(READ));
  for bad in [json!({"id":private,"expectedRevision":private_rev,"kind":"note"}),json!({"id":id,"expectedRevision":rev-1,"kind":"note"}),json!({"id":id,"expectedRevision":rev,"kind":"note","recursive":true}),json!({"id":id,"expectedRevision":rev,"kind":"annotation"}),json!({"id":m.notes[0].id,"expectedRevision":rev,"kind":"note"})]{assert!(bridge.invoke("items.children",bad).is_err());}
  let direct=bridge.invoke("items.children",json!({"id":id,"expectedRevision":rev,"kind":"note"}))?;
  assert_eq!(direct["items"][0]["nativeID"],m.notes[0].id);
  for forbidden in ["Owned note","Hidden note","relative_path","sha256"]{assert!(!direct.to_string().contains(forbidden));}
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned children","version":"1","applications":{"zotero":{"id":"children-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned children","version":"1","lit_plugin":{"id":"children-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
    async function startup(){
      const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
      if(item.numNotes()!==1||!item.hasNotes()||item.numAttachments()!==1||!item.hasAttachments())throw Error('counts');
      let notes=await item.getNotesAsync(),atts=await item.getAttachmentsAsync();
      if(notes[0]!==item.getNotes()[0]||atts[0]!==item.getAttachments()[0]||typeof notes[0]!=='__IDTYPE__')throw Error('manifest order or ID mode');
      let denied=false;try{await item.getNotesAsync.call({_directChildren:item._directChildren,_data:{id:'__PRIVATE__'}})}catch(e){denied=true;}
      if(!denied)throw Error('forged parent accepted');
      const child=await Zotero.Items.getAsync(notes[0]);
      if(child.getNote()!=='Owned note')throw Error('existing typed body path');
      let stale=false;try{await item.getNotesAsync()}catch(e){stale=true;}
      if(!stale)throw Error('external revision change was not rejected');
      await item.reload(null,true);
      if((await item.getNotesAsync()).length!==2)throw Error('native refresh');
      return true;
    } function shutdown(){}
  "#.replace("__IDTYPE__",if legacy{"number"}else{"string"}).replace("__PRIVATE__",&private);
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
  let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{if m=="items.children"{self.calls+=1;if self.calls==3{self.writer.add_note(&self.id,"Fresh note")?;}}self.inner.invoke(m,p)}
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
 }
 Ok(())
}

#[test]
fn owned_direct_children_requires_read_before_bridge()->Result<()>{
 let td=tempfile::tempdir()?;let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned direct denial","version":"1","lit_plugin":{"id":"children-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
 async function startup():Promise<boolean>{
  const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
  let denial=false;try{await item.getNotesAsync()}catch(e){denial=String(e).includes('permission denied');}
  if(!denial)throw Error('READ bypass');return denial;
 } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize}
 impl Bridge for Denial{
  fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"selection":[{"id":"owned","nativeID":"owned","numericId":42,"kind":"item","itemType":"document","revision":1,"notes":[],"attachments":[]}]}))}
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized call reached native bridge")}
 }
 let mut d=Denial{calls:0};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
