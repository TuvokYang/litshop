// Owned, local TS/XPI fixtures for exact direct membership predicates.
use super::*;

fn owned_collection_ref(id:&str)->Result<Value>{
 let key=litshop_core::collection_membership_key(id)?;
 let seed=format!("collection:{key}");
 Ok(json!({"id":id,"key":compat::key_alias(&seed),"numericId":compat::numeric_alias(&seed)}))
}

#[test]
fn owned_membership_predicate_scope_and_worker()->Result<()>{
 let node=find_node(Path::new("node"))?;
 for legacy in [false,true]{
  let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
  let parent=lib.create_collection(lib.organization()?.revision,"Owned ancestor",None)?;
  let col=lib.create_collection(lib.organization()?.revision,"Owned direct",Some(&parent))?;
  let hidden=lib.create_collection(lib.organization()?.revision,"PRIVATE_COLLECTION",None)?;
  let obsolete=lib.create_collection(lib.organization()?.revision,"Obsolete",None)?;
  let a=lib.create("Owned A")?;let b=lib.create("Owned B")?;let private=lib.create("PRIVATE_ITEM")?;let deleted=lib.create("Tombstone")?;
  for (id,c) in [(&a,&col),(&b,&parent),(&a,&obsolete),(&private,&hidden),(&deleted,&col)]{
   lib.set_collection_membership(id,lib.load(id)?.revision,c,true)?;
  }
  let file=td.path().join("owned.pdf");fs::write(&file,b"%PDF-1.4 owned")?;
  lib.add_note(&a,"Owned note")?;lib.add_attachment(&a,&file)?;
  lib.delete(&deleted)?;lib.delete_collection(lib.organization()?.revision,&obsolete)?;
  let ma=lib.load(&a)?;let mb=lib.load(&b)?;
  let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone(),b.clone(),deleted.clone()])?.with_selection(vec![a.clone(),b.clone()],None)?;
  let c=owned_collection_ref(&col)?;let ancestor=owned_collection_ref(&parent)?;
  let req=|id:&str,revision:u64,collection:&Value|json!({"item":{"id":id,"revision":revision},"collection":collection});
  assert_eq!(permission("collections.hasItem"),Some(READ));
  assert_eq!(bridge.invoke("collections.hasItem",req(&a,ma.revision,&c))?,true);
  for target in [&ancestor,&owned_collection_ref(&hidden)?,&owned_collection_ref(&obsolete)?,&owned_collection_ref("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")?]{
   assert_eq!(bridge.invoke("collections.hasItem",req(&a,ma.revision,target))?,false);
  }
  assert_eq!(bridge.invoke("collections.hasItem",req(&b,mb.revision,&c))?,false);
  let mut wrong=c.clone();wrong["numericId"]=json!(1);assert_eq!(bridge.invoke("collections.hasItem",req(&a,ma.revision,&wrong))?,false);
  for bad in [
   req(&private,lib.load(&private)?.revision,&c),
   req(&deleted,lib.load(&deleted)?.revision,&c),
   req(&a,ma.revision-1,&c),
   req(&ma.notes[0].id,ma.revision,&c),
   req(&ma.attachments[0].id,ma.revision,&c),
   req(&compat::key_alias(&format!("item:{a}")),ma.revision,&c),
   json!({"item":{"id":a,"revision":ma.revision},"collection":c,"recursive":true}),
   json!({"item":{"id":a,"revision":ma.revision},"collection":{"id":col}}),
  ]{assert!(bridge.invoke("collections.hasItem",bad).is_err());}
  let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
  let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned membership predicate","version":"1","applications":{"zotero":{"id":"membership-predicate-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned membership predicate","version":"1","lit_plugin":{"id":"membership-predicate-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
  let source=r#"
    async function startup(){
      const I=Zotero.Items,C=Zotero.Collections;
      const a=await I.getAsync('__A__'),b=await I.getAsync('__B__');
      const col=C.get(a.getCollections()[0]),parent=C.get(b.getCollections()[0]);
      const assert=(v,m)=>{if(!v)throw Error(m);};
      const deny=async f=>{let denied=false;try{await f()}catch(_){denied=true;}assert(denied,'unexpected membership success');};
      assert(typeof col.id==='__IDTYPE__'&&col.name==='Owned direct'&&parent.name==='Owned ancestor','canonical collections');
      assert(a.inCollection(col.id)&&col.hasItem(a)&&col.hasItem(a.id)&&!a.inCollection(parent.id)&&!parent.hasItem(a)&&!col.hasItem(b),'direct cached membership');
      assert(await a.inCollectionAsync(col.id),'live direct');
      assert(await col.hasItemAsync(a.id),'live inverse');
      assert(!await a.inCollectionAsync(parent.id),'no ancestor inheritance');
      assert(!await col.hasItemAsync(b),'other item nonmember');
      const note=await I.getAsync(a.getNotes()[0]),att=await I.getAsync(a.getAttachments()[0]);
      for(const child of [note,att]){
       await deny(()=>child.inCollection(col.id));await deny(()=>col.hasItem(child));await deny(()=>child.inCollectionAsync(col.id));await deny(()=>col.hasItemAsync(child.id));
      }
      await deny(()=>a.inCollection(col.key));await deny(()=>col.hasItem(a.key));await deny(()=>col.hasItem(new Zotero.Item('book')));
      await deny(()=>col.hasItem(__PRIVATE__));await deny(()=>a.inCollection(__HIDDEN__));await deny(()=>a.inCollection(col.id,true));
      const old=a._data.collections;a._data.collections=[];await deny(()=>a.inCollection(col.id));a._data.collections=old;
      // Owner removes direct membership before the next exact request.
      await deny(()=>a.inCollectionAsync(col.id));
      assert(await I.getAsync(a.id)===a&&!a.inCollection(col.id),'refresh direct membership');
      assert(!await col.hasItemAsync(a),'fresh live nonmember');
      // An unrelated organization change invalidates live definition proofs.
      await deny(()=>a.inCollectionAsync(col.id));
      b.setField('title','Pending draft');await deny(()=>parent.hasItem(b));await deny(()=>parent.hasItemAsync(b));
      return true;
    } function shutdown(){}
  "#.replace("__A__",&a).replace("__B__",&b).replace("__IDTYPE__",if legacy{"number"}else{"string"})
  .replace("__PRIVATE__",&if legacy{compat::numeric_alias(&format!("item:{private}")).to_string()}else{json!(private).to_string()})
  .replace("__HIDDEN__",&if legacy{owned_collection_ref(&hidden)?["numericId"].to_string()}else{json!(hidden).to_string()});
  package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;let plugin=registry.install_xpi(&xpi)?;
  struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,a:String,col:String,calls:usize}
  impl Bridge for Edit<'_>{
   fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
   fn invoke(&mut self,m:&str,p:Value)->Result<Value>{
    if m=="collections.hasItem"{
     self.calls+=1;
     if self.calls==5{self.writer.set_collection_membership(&self.a,self.writer.load(&self.a)?.revision,&self.col,false)?;}
     if self.calls==7{self.writer.move_collection(self.writer.organization()?.revision,&self.col,None)?;}
    }
    self.inner.invoke(m,p)
   }
  }
  let mut wrapped=Edit{inner:bridge,writer:&mut lib,a:a.clone(),col:col.clone(),calls:0};
  let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
  assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);assert_eq!(wrapped.calls,7);
 }
 Ok(())
}

#[test]
fn owned_membership_predicate_read_denial()->Result<()>{
 let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
 let id=lib.create("Owned root")?;let col=lib.create_collection(lib.organization()?.revision,"Owned direct",None)?;
 lib.set_collection_membership(&id,lib.load(&id)?.revision,&col,true)?;
 let mut native=LibraryBridge::readonly_scoped(lib.root(),vec![id.clone()])?.with_selection(vec![id],None)?;
 // Deliberately send pre-reviewed cache even to a no-READ invocation. The
 // native bridge permission gate still must reject the live predicate.
 let host=native.bootstrap_context(&[READ.to_owned()].into_iter().collect())?;
 let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
 let manifest=r#"{"manifest_version":3,"name":"Owned predicate denial","version":"1","lit_plugin":{"id":"membership-predicate-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
 let source=r#"
   async function startup():Promise<boolean>{
     const a=Zotero.getActiveZoteroPane().getSelectedItems()[0];
     const c=Zotero.Collections.get(a.getCollections()[0]);
     let denied=false;try{await c.hasItemAsync(a)}catch(e){denied=String(e).includes('permission denied');}
     if(!denied)throw Error('live predicate READ bypass');return denied;
   } function shutdown(){}
 "#;
 package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
 struct Denial{calls:usize,host:Value}
 impl Bridge for Denial{
  fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(self.host.clone())}
  fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized membership predicate reached bridge")}
 }
 let mut d=Denial{calls:0,host};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
 assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
