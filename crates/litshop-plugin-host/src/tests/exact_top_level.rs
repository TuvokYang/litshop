// Independently authored TS and legacy XPI fixtures; never third-party code.
use super::*;
#[test]
fn owned_exact_top_level_scope_and_worker()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned parent")?;let other=lib.create("Other parent")?;let private=lib.create("Private parent")?;let unloaded=lib.create("Unloaded parent")?;
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;
  lib.add_attachment(&id,&file)?;lib.add_note(&id,"Owned note")?;lib.add_note(&other,"Other note")?;lib.add_note(&private,"Hidden note")?;lib.add_note(&unloaded,"Unloaded note")?;
  let m=lib.load(&id)?;
  lib.add_annotation(&id,litshop_core::AnnotationInput{attachment_id:m.attachments[0].id.clone(),kind:"highlight".into(),text:"Owned quote".into(),comment:"Owned comment".into(),page:Some(1),timestamp_ms:None,anchor:json!({}),color:Some("#ffff00".into())})?;
  let m=lib.load(&id)?;let p=lib.load(&private)?;let other_m=lib.load(&other)?;let unloaded_m=lib.load(&unloaded)?;
  let rev=m.revision;let att=&m.attachments[0];let ann=&m.annotations[0];let note=&m.notes[0];
  let request=|child:&str,revision:u64,root:&str,parent:Value,version:Value|json!({"id":child,"expectedRevision":revision,"expectedRoot":root,"expectedParent":parent,"attachmentVersion":version});
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone(),other.clone(),unloaded.clone()])?.with_selection(vec![id.clone(),other.clone()],None)?;
  assert_eq!(permission("items.topLevel"),Some(READ));
  for bad in [
   request(&p.notes[0].id,p.revision,&private,json!(private),Value::Null),
   request(&note.id,rev-1,&id,json!(id),Value::Null),
   request(&note.id,rev,&private,json!(id),Value::Null),
   request(&note.id,rev,&id,json!(other),Value::Null),
   request(&ann.id,rev,&id,json!(id),json!(att.version)),
   request(&ann.id,rev,&id,json!(att.id),json!(att.version+1)),
   request(&att.id,rev,&id,json!(id),json!(att.version+1)),
   request(&id,rev,&id,json!(id),Value::Null),
  ]{assert!(bridge.invoke("items.topLevel",bad).is_err());}
  let mut bad=request(&note.id,rev,&id,json!(id),Value::Null);bad["recursive"]=json!(true);assert!(bridge.invoke("items.topLevel",bad).is_err());
  for good in [
   request(&id,rev,&id,Value::Null,Value::Null),
   request(&note.id,rev,&id,json!(id),Value::Null),
   request(&att.id,rev,&id,json!(id),json!(att.version)),
   request(&ann.id,rev,&id,json!(att.id),json!(att.version)),
  ] {
   let result=bridge.invoke("items.topLevel",good)?;assert_eq!(result["nativeID"],id);
   for forbidden in ["Owned note","Owned quote","Owned comment","Hidden note","Private parent","relative_path","sha256"]{assert!(!result.to_string().contains(forbidden));}
  }
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned top level","version":"1","applications":{"zotero":{"id":"top-level-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned top level","version":"1","lit_plugin":{"id":"top-level-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
    async function startup(){
      const I=Zotero.Items,parent=await I.getAsync('__ROOT__'),other=await I.getAsync('__OTHER__');
      const note=await I.getAsync('__NOTE__'),attachment=await I.getAsync('__ATT__'),annotation=await I.getAsync('__ANN__'),otherNote=await I.getAsync('__OTHER_NOTE__');
      const assert=(v,m)=>{if(!v)throw Error(m);},same=(a,b)=>a.length===b.length&&a.every((v,i)=>v===b[i]);
      const deny=async fn=>{let denied=false;try{await fn()}catch(_){denied=true;}assert(denied,'unexpected ancestry result');};
      assert(typeof parent.id==='__IDTYPE__'&&parent.isTopLevelItem()&&parent.topLevelItem===parent,'root');
      for(const child of [note,attachment,annotation]){
        assert(!child.isTopLevelItem()&&child.topLevelItem===parent,'cached child root');
        assert(await child.getTopLevelItemAsync()===parent,'live child root');
      }
      assert(annotation.parentItem===attachment,'annotation immediate parent');
      assert(same(I.getTopLevel([otherNote,annotation,note,parent,other]),[other,parent]),'deduplicated order');
      assert(same(I.keepTopLevel([note,annotation,otherNote,attachment,parent,otherNote]),[otherNote,parent,otherNote]),'keep independent children and duplicates');
      assert(same(I.keepTopLevel([annotation,attachment,note]),[annotation,attachment,note]),'no selected root no removal');
      assert(same(I.getTopLevel([]),[])&&same(I.keepTopLevel([]),[]),'empty');
      assert(await parent.getTopLevelItemAsync()===parent,'live root');
      await deny(()=>I.getTopLevel([new Zotero.Item('note')]));
      await deny(()=>I.getTopLevel([parent.id]));
      await deny(()=>I.keepTopLevel(new Array(129).fill(parent)));
      await deny(()=>I.getAsync('__PRIVATE_NOTE__'));
      const unloaded=await I.getAsync('__UNLOADED_NOTE__');
      await deny(()=>unloaded.topLevelItem);
      assert((await unloaded.getTopLevelItemAsync()).nativeID==='__UNLOADED_ROOT__','native root hydration');
      assert(unloaded.topLevelItem.nativeID==='__UNLOADED_ROOT__','hydrated cache');
      // Exact current root or attachment changed; cannot silently substitute.
      await deny(()=>annotation.getTopLevelItemAsync());
      await I.getAsync(parent.id);
      await deny(()=>annotation.topLevelItem);
      await deny(()=>annotation.getTopLevelItemAsync());
      return true;
    } function shutdown(){}
  "#.replace("__IDTYPE__",if legacy{"number"}else{"string"}).replace("__ROOT__",&id).replace("__OTHER__",&other)
   .replace("__NOTE__",&note.id).replace("__ATT__",&att.id).replace("__ANN__",&ann.id)
   .replace("__OTHER_NOTE__",&other_m.notes[0].id).replace("__PRIVATE_NOTE__",&p.notes[0].id)
   .replace("__UNLOADED_NOTE__",&unloaded_m.notes[0].id).replace("__UNLOADED_ROOT__",&unloaded);
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,annotation:String,attachment:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{
    if m=="items.topLevel"&&p["id"]==self.annotation{self.calls+=1;if self.calls==2{self.writer.remove_attachment(&self.id,&self.attachment,true)?;}}
    self.inner.invoke(m,p)
   }
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),annotation:ann.id.clone(),attachment:att.id.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
  assert_eq!(wrapped.calls,2);
 }
 Ok(())
}

#[test]
fn owned_exact_top_level_requires_read_before_bridge()->Result<()>{
 let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;let id=lib.create("Owned local root")?;lib.add_note(&id,"Owned local note")?;
 let m=lib.load(&id)?;let mut native=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?;
 let note=native.invoke("items.get",json!({"id":m.notes[0].id}))?;
 let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned top-level denial","version":"1","lit_plugin":{"id":"top-level-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
   async function startup():Promise<boolean>{
     const note=Zotero.getActiveZoteroPane().getSelectedItems()[0];
     let denial=false;try{await note.getTopLevelItemAsync()}catch(e){denial=String(e).includes('permission denied');}
     if(!denial)throw Error('top-level read permission bypass');return denial;
   } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize,note:Value}
 impl Bridge for Denial{
  fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"selection":[self.note]}))}
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized ancestry reached native bridge")}
 }
 let mut d=Denial{calls:0,note};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
