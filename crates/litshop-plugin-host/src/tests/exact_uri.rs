// Owned TS/XPI fixtures using the real native READ bridge only.
use super::*;

#[test]
fn owned_exact_uri_scope_identity_reopen_and_revoke()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let id=lib.create("Owned URI parent")?;let hidden=lib.create("Hidden URI parent")?;
  let deleted=lib.create("Deleted URI parent")?;lib.delete(&deleted)?;
  let unselected=lib.create("Authorized unselected URI parent")?;lib.add_note(&unselected,"Authorized unselected URI note")?;
  lib.add_note(&id,"Owned URI note")?;lib.add_note(&hidden,"Hidden URI note")?;
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;lib.add_attachment(&id,&file)?;
  let m=lib.load(&id)?;let a=&m.attachments[0];
  lib.add_annotation(&id,litshop_core::AnnotationInput{attachment_id:a.id.clone(),kind:"highlight".into(),text:"Owned URI quote".into(),comment:"Owned URI comment".into(),page:Some(1),timestamp_ms:None,anchor:json!({}),color:Some("#ffff00".into())})?;
  let m=lib.load(&id)?;let h=lib.load(&hidden)?;
  let parent=format!("lit://items/{id}");
  let note=format!("{parent}/note/{}",m.notes[0].id);
  let attachment=format!("{parent}/attachment/{}",m.attachments[0].id);
  let annotation=format!("{parent}/annotation/{}",m.annotations[0].id);
  let private=format!("lit://items/{hidden}");let tombstone=format!("lit://items/{deleted}");
  let unloaded=format!("lit://items/{unselected}/note/{}",lib.load(&unselected)?.notes[0].id);
  let private_note=format!("{private}/note/{}",h.notes[0].id);
  let wrong_parent=format!("{parent}/note/{}",h.notes[0].id);
  let wrong_kind=format!("{parent}/attachment/{}",m.notes[0].id);
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone(),deleted.clone(),unselected.clone()])?.with_selection(vec![id.clone()],None)?;
  assert_eq!(permission("items.uri"),Some(READ));
  for raw in [&tombstone,&private,&private_note,&wrong_parent,&wrong_kind,&format!("{parent}?x=secret"),&format!("{parent}/"),&format!("https://zotero.org/users/0/items/{}",m.notes[0].id),&format!("{parent}/note/%2e%2e"),&format!("lit://items/{}",m.notes[0].id)]{
   assert!(bridge.invoke("items.uri",json!({"uri":raw}))?.is_null(),"URI unexpectedly resolved");
  }
  assert!(bridge.invoke("items.uri",json!({"uri":parent,"all":true})).is_err());
  for (uri,kind) in [(&parent,"item"),(&note,"note"),(&attachment,"attachment"),(&annotation,"annotation")]{
   let dto=bridge.invoke("items.uri",json!({"uri":uri}))?;
   assert_eq!(dto["kind"],kind);assert_eq!(dto["revision"],m.revision);
   for secret in ["Hidden URI note","Hidden URI parent","Deleted URI parent","relative_path","sha256","owned.pdf/"]{assert!(!dto.to_string().contains(secret));}
  }
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned URI compatibility","version":"1","applications":{"zotero":{"id":"uri-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned URI compatibility","version":"1","lit_plugin":{"id":"uri-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
    async function startup(){
      const p=Zotero.getActiveZoteroPane().getSelectedItems()[0],uri=Zotero.URI;
      const P='__PARENT__',N='__NOTE__',A='__ATTACHMENT__',Q='__ANNOTATION__';
      if(uri.getItemURI(p)!==P||uri.getURIItemID(P)!==p.id||uri.getURIItemLibraryKey(P).key!==p.key||typeof p.id!=='__IDTYPE__')throw Error('parent URI snapshot');
      if((await uri.getURIItem(P))!==p)throw Error('parent URI canonical instance');
      // Selected notes are intentionally preloaded by the native startup
      // context. This different, owner-authorized but unselected note has
      // no hydrated worker snapshot until the exact native URI query.
      const U='__UNLOADED__';
      if(uri.getURIItemID(U)!==false||uri.getURIItemLibraryKey(U)!==false)throw Error('unhydrated URI guessed');
      const u=await uri.getURIItem(U);
      if(u.getNote()!=='Authorized unselected URI note'||uri.getURIItemID(U)!==u.id||uri.getItemURI(u)!==U)throw Error('unhydrated authorized URI did not load');
      const n=await uri.getURIItem(N),a=await uri.getURIItem(A),q=await uri.getURIItem(Q);
      if(n.getNote()!=='Owned URI note'||a.parentID!==p.id||q.annotationText!=='Owned URI quote'||q.parentID!==a.id)throw Error('typed child identity');
      for(const [raw,item] of [[N,n],[A,a],[Q,q]]){
        if(uri.getItemURI(item)!==raw||uri.getURIItemID(raw)!==item.id||uri.getURIItemLibraryKey(raw).key!==item.key)throw Error('typed child URI snapshot');
      }
      for(const raw of ['__TOMBSTONE__','__PRIVATE__','__PRIVATE_NOTE__','__WRONG_PARENT__','__WRONG_KIND__',P+'?key=secret',P+'/',P+'/note/%2f','https://zotero.org/users/0/items/ABCDEFGH','file:///private','lit://items/'+n.nativeID]){
        if(uri.getURIItemID(raw)!==false||uri.getURIItemLibraryKey(raw)!==false||await uri.getURIItem(raw)!==false)throw Error('private/malformed URI exposed');
      }
      let denied=false;try{uri.getItemURI({nativeID:p.nativeID})}catch(e){denied=true};if(!denied)throw Error('forged URI object accepted');
      p.setField('title','Pending draft');denied=false;try{await uri.getURIItem(P)}catch(e){denied=true};
      if(!denied||uri.getURIItemID(P)!==false)throw Error('dirty URI item silently refreshed');
      // The controlled native writer removes the note immediately before the
      // next exact URI read. The previously hydrated URI must be invalidated.
      if(await uri.getURIItem(N)!==false||uri.getURIItemID(N)!==false||uri.getURIItemLibraryKey(N)!==false)throw Error('stale removed URI cache');
      return true;
    } function shutdown(){}
  "#.replace("__PARENT__",&parent).replace("__NOTE__",&note).replace("__ATTACHMENT__",&attachment).replace("__ANNOTATION__",&annotation)
    .replace("__UNLOADED__",&unloaded).replace("__TOMBSTONE__",&tombstone).replace("__PRIVATE__",&private).replace("__PRIVATE_NOTE__",&private_note).replace("__WRONG_PARENT__",&wrong_parent).replace("__WRONG_KIND__",&wrong_kind)
    .replace("__IDTYPE__",if legacy{"number"}else{"string"});
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
  let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,note:String,raw:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{
    if m=="items.uri"&&p["uri"]==self.raw{self.calls+=1;if self.calls==2{self.writer.remove_note(&self.id,&self.note)?;}}
    self.inner.invoke(m,p)
   }
  }
  let note_id=m.notes[0].id.clone();let mut wrapped=Edit{inner:bridge,writer:&mut lib,id:id.clone(),note:note_id,raw:note,calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
  assert_eq!(wrapped.calls,2);
 }
 Ok(())
}

#[test]
fn owned_exact_uri_requires_read_before_native_bridge()->Result<()>{
 let td=tempfile::tempdir()?;let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned URI denial","version":"1","lit_plugin":{"id":"uri-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
   async function startup():Promise<boolean>{
     const raw='lit://items/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
     if(Zotero.URI.getURIItemID(raw)!==false||Zotero.URI.getURIItemLibraryKey(raw)!==false)throw Error('URI cache without READ');
     let denial=false;try{await Zotero.URI.getURIItem(raw)}catch(e){denial=String(e).includes('permission denied');}
     if(!denial)throw Error('URI read permission bypass');return denial;
   } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize}
 impl Bridge for Denial{fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized URI reached native bridge")}}
 let mut d=Denial{calls:0};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
