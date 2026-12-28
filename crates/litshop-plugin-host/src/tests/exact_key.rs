// Owned TS and XPI tests for canonical key lookup and explicit revision binding.
use super::*;
#[test]
fn owned_exact_key_scope_revision_worker()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned key parent")?;let hidden=lib.create("Hidden key parent")?;
  lib.add_note(&id,"Owned note")?;lib.add_note(&hidden,"Hidden note")?;
  let m=lib.load(&id)?;let private=lib.load(&hidden)?;
  let key=compat::key_alias(&format!("item:{id}"));
  let note_key=compat::key_alias(&format!("note:{id}:{}",m.notes[0].id));
  let hidden_key=compat::key_alias(&format!("item:{hidden}"));
  let hidden_note=compat::key_alias(&format!("note:{hidden}:{}",private.notes[0].id));
  let args=|key:&str,revision:Value|json!({"libraryID":1,"key":key,"expectedRevision":revision});
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?.with_selection(vec![id.clone()],None)?;
  assert_eq!(permission("items.key"),Some(READ));
  for bad in [
   args(&hidden_key,Value::Null),args(&hidden_note,Value::Null),
   args(&id,Value::Null),args(&key,json!(m.revision-1)),
   json!({"libraryID":2,"key":key,"expectedRevision":null}),
   json!({"libraryID":1,"key":key,"expectedRevision":null,"scan":true}),
   json!({"libraryID":1,"key":compat::numeric_alias(&format!("item:{id}")),"expectedRevision":null}),
  ]{assert!(bridge.invoke("items.key",bad).is_err());}
  let dto=bridge.invoke("items.key",args(&note_key,json!(m.revision)))?;
  assert_eq!(dto["nativeID"],m.notes[0].id);assert_eq!(dto["note"],"Owned note");
  for secret in ["Hidden note","Hidden key parent","relative_path","sha256"]{assert!(!dto.to_string().contains(secret));}
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned exact key","version":"1","applications":{"zotero":{"id":"key-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned exact key","version":"1","lit_plugin":{"id":"key-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
   async function startup(){
    const p=Zotero.getActiveZoteroPane().getSelectedItems()[0],k=p.key,r=p.version;
    async function denied(f){try{await f()}catch(e){return true}return false}
    if(Zotero.Items.getByLibraryAndKey(1,k)!==p||Zotero.Items.getIDFromLibraryAndKey(1,k)!==p.id)throw Error('cache identity');
    if(!await denied(()=>Zotero.Items.getByLibraryAndKey(1,p.nativeID)))throw Error('UUID alias accepted');
    if(!await denied(()=>Zotero.Items.getByLibraryAndKeyAsync(2,k)))throw Error('foreign library accepted');
    if(!await denied(()=>Zotero.Items.getByLibraryAndKeyAsync(1,'__PRIVATE__')))throw Error('private key accepted');
    if(await Zotero.Items.getByLibraryAndKeyExactAsync(1,k,r)!==p)throw Error('native key identity');
    if(!await denied(()=>Zotero.Items.getByLibraryAndKeyExactAsync(1,k,r)))throw Error('stale exact revision accepted');
    const current=await Zotero.Items.getByLibraryAndKeyAsync(1,k);
    if(current!==p||current.version<=r||current.numNotes()!==2)throw Error('fresh snapshot');
    const note=await Zotero.Items.getByLibraryAndKeyAsync(1,'__NOTE__');
    if(note.getNote()!=='Owned note'||note.parentID!==p.id||typeof note.id!=='__IDTYPE__')throw Error('child key');
    if(await Zotero.Items.getIDFromLibraryAndKeyAsync(1,k)!==p.id)throw Error('async key ID');
    p.setField('title','pending');
    if(!await denied(()=>Zotero.Items.getByLibraryAndKeyAsync(1,k)))throw Error('dirty draft accepted');
    return true;
   } function shutdown(){}
  "#.replace("__PRIVATE__",&hidden_key).replace("__NOTE__",&note_key).replace("__IDTYPE__",if legacy{"number"}else{"string"});
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
  let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{if m=="items.key"{
      self.calls+=1;if self.calls==3{self.writer.add_note(&self.id,"Fresh note")?;}
   }self.inner.invoke(m,p)}
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
 }
 Ok(())
}
#[test]
fn owned_exact_key_requires_read_before_bridge()->Result<()>{
 let td=tempfile::tempdir()?;let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned key denial","version":"1","lit_plugin":{"id":"key-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
 async function startup():Promise<boolean>{
  let denial=false;try{await Zotero.Items.getByLibraryAndKeyAsync(1,'ABCDEFGH')}catch(e){denial=String(e).includes('permission denied');}
  if(!denial)throw Error('READ bypass');return denial;
 } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize}
 impl Bridge for Denial{
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized call reached native bridge")}
 }
 let mut d=Denial{calls:0};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
