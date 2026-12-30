// Owned TS/XPI reverse direct-membership fixture. No third-party code.
use super::*;

#[test]
fn owned_collections_containing_items_exact_intersection_and_scope()->Result<()>{
    let node=find_node(Path::new("node"))?;
    for legacy in [false,true]{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let parent=lib.create_collection(lib.organization()?.revision,"Ancestor only",None)?;
        let common=lib.create_collection(lib.organization()?.revision,"Common direct",Some(&parent))?;
        let a_only=lib.create_collection(lib.organization()?.revision,"First only",None)?;
        let b_only=lib.create_collection(lib.organization()?.revision,"Second only",None)?;
        let hidden=lib.create_collection(lib.organization()?.revision,"PRIVATE_COLLECTION",None)?;
        let obsolete=lib.create_collection(lib.organization()?.revision,"DELETED_COLLECTION",None)?;
        let a=lib.create("Owned first")?;let b=lib.create("Owned second")?;
        let empty=lib.create("Owned unclassified")?;let private=lib.create("PRIVATE_ITEM")?;let deleted=lib.create("Tombstone")?;
        for (item,col) in [(&a,&common),(&a,&a_only),(&b,&common),(&b,&b_only),(&a,&obsolete),(&b,&obsolete),(&private,&common),(&private,&hidden),(&deleted,&common)]{
            lib.set_collection_membership(item,lib.load(item)?.revision,col,true)?;
        }
        lib.add_note(&a,"Owned child")?;lib.delete(&deleted)?;lib.delete_collection(lib.organization()?.revision,&obsolete)?;
        let ma=lib.load(&a)?;let mb=lib.load(&b)?;let me=lib.load(&empty)?;
        let note=ma.notes[0].id.clone();
        let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone(),b.clone(),empty.clone(),deleted.clone()])?.with_selection(vec![a.clone(),b.clone(),empty.clone()],None)?;
        let entry=|id:&str,revision:u64|json!({"id":id,"revision":revision});
        let good=json!({"items":[entry(&a,ma.revision),entry(&b,mb.revision)]});
        assert_eq!(permission("collections.containingItems"),Some(READ));
        let result=bridge.invoke("collections.containingItems",good.clone())?;
        assert_eq!(result.as_array().unwrap().len(),1);assert_eq!(result[0]["id"],common);
        assert!(!result.to_string().contains("PRIVATE_")&&!result.to_string().contains("DELETED_"));
        assert_eq!(bridge.invoke("collections.containingItems",json!({"items":[] }))?,json!([]));
        assert_eq!(bridge.invoke("collections.containingItems",json!({"items":[entry(&a,ma.revision),entry(&empty,me.revision)]}))?,json!([]));
        // An empty intersection cannot short-circuit the other item checks.
        for bad in [
            json!({"items":[entry(&empty,me.revision),entry(&private,lib.load(&private)?.revision)]}),
            json!({"items":[entry(&a,ma.revision),entry(&deleted,lib.load(&deleted)?.revision)]}),
            json!({"items":[entry(&a,ma.revision),entry(&b,mb.revision-1)]}),
            json!({"items":[entry(&note,ma.revision)]}),
            json!({"items":[entry(&compat::key_alias(&format!("item:{a}")),ma.revision)]}),
            json!({"items":[entry(&a,ma.revision),entry(&a,ma.revision-1)]}),
            json!({"items":[entry(&a,ma.revision)],"read_scope":"all"}),
            json!({"items":vec![entry(&a,ma.revision);129]}),
        ]{assert!(bridge.invoke("collections.containingItems",bad).is_err());}
        let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
        let manifest=if legacy{r#"{"manifest_version":2,"name":"Owned membership compatibility","version":"1","applications":{"zotero":{"id":"membership-legacy@lit.local"}}}"#}else{r#"{"manifest_version":3,"name":"Owned membership compatibility","version":"1","lit_plugin":{"id":"membership-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#};
        let source=r#"
            async function startup(){
              const fn=Zotero.Collections.getCollectionsContainingItems;
              const all=Zotero.getActiveZoteroPane().getSelectedItems();
              const a=all.find(x=>x.getField('title')==='Owned first'),b=all.find(x=>x.getField('title')==='Owned second'),empty=all.find(x=>x.getField('title')==='Owned unclassified');
              async function denied(f){try{await f()}catch(_){return true}return false}
              if((await fn([])).length!==0)throw Error('empty input');
              const both=await fn([a.id,b.id]);
              if(both.length!==1||both[0].name!=='Common direct'||both[0]!==Zotero.Collections.get(both[0].id))throw Error('intersection canonical object');
              const IDs=await fn([a.id,b.id],true);
              if(IDs.length!==1||IDs[0]!==both[0].id||typeof IDs[0]!=='__IDTYPE__')throw Error('intersection ID mode');
              const duplicate=await fn([b.id,a.id,a.id]);
              if(duplicate.length!==1||duplicate[0]!==both[0])throw Error('deduplicated direct intersection');
              const one=await fn([a.id]);
              if(one.length!==2||!one.some(c=>c.name==='First only')||one.includes(both[0])===false||one.some(c=>c.name==='Ancestor only'||c.name.includes('PRIVATE')))throw Error('single direct closure');
              if((await fn([a.id,empty.id])).length!==0)throw Error('empty intersection');
              const n=await Zotero.Items.getAsync(a.getNotes()[0]);
              for(const args of [
                [[a.id,__PRIVATE__]],[[a.id,__DELETED__]],[[a.id,n.id]],[[a.key]],[[a.id],'true'],[[a.id],false,{}],
                [Array(129).fill(a.id)]
              ])if(!await denied(()=>fn(...args)))throw Error('unsupported or foreign membership accepted');
              // 5 valid calls reached native; stale owner membership changes
              // just before the next exact query. No partial result permitted.
              if(!await denied(()=>fn([a.id,b.id])))throw Error('stale membership accepted');
              if(await Zotero.Items.getAsync(b.id)!==b)throw Error('canonical refresh');
              if((await fn([a.id,b.id])).length!==0)throw Error('refreshed membership not empty');
              // Independent native organization change invalidates catalog
              // even with correct current unit revisions.
              if(!await denied(()=>fn([a.id])))throw Error('stale organization accepted');
              empty.setField('title','Pending draft');
              if(!await denied(()=>fn([a.id,empty.id])))throw Error('dirty membership accepted');
              const saved=a._data.nativeID;a._data.nativeID='__TAMPER__';
              const bad=await denied(()=>fn([a.id]));a._data.nativeID=saved;
              if(!bad)throw Error('mutated membership identity accepted');
              return true;
            } function shutdown(){}
        "#.replace("__IDTYPE__",if legacy{"number"}else{"string"})
            .replace("__PRIVATE__",&if legacy{compat::numeric_alias(&format!("item:{private}")).to_string()}else{json!(private).to_string()})
            .replace("__DELETED__",&if legacy{compat::numeric_alias(&format!("item:{deleted}")).to_string()}else{json!(deleted).to_string()})
            .replace("__TAMPER__",&private);
        package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
        let plugin=registry.install_xpi(&xpi)?;
        struct Edit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,b:String,common:String,calls:usize}
        impl Bridge for Edit<'_>{
            fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
            fn invoke(&mut self,m:&str,p:Value)->Result<Value>{
                if m=="collections.containingItems"{
                    self.calls+=1;
                    if self.calls==6{self.writer.set_collection_membership(&self.b,self.writer.load(&self.b)?.revision,&self.common,false)?;}
                    if self.calls==8{self.writer.move_collection(self.writer.organization()?.revision,&self.common,None)?;}
                }
                self.inner.invoke(m,p)
            }
        }
        let mut wrapped=Edit{inner:bridge,writer:&mut lib,b:b.clone(),common:common.clone(),calls:0};
        let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(READ.into());
        assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut wrapped,&opts)?.startup_result,true);
        assert_eq!(wrapped.calls,8);
    }
    Ok(())
}

#[test]
fn owned_collections_containing_items_denied_before_bridge()->Result<()>{
    let td=tempfile::tempdir()?;let registry=PluginRegistry::open(td.path().join("plugins"))?;let xpi=td.path().join("owned.xpi");
    let manifest=r#"{"manifest_version":3,"name":"Owned membership denial","version":"1","lit_plugin":{"id":"membership-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
    let source=r#"
       async function startup():Promise<boolean>{
         const p=Zotero.getActiveZoteroPane().getSelectedItems()[0];
         let denied=false;try{await Zotero.Collections.getCollectionsContainingItems([p.id]);}catch(e){denied=String(e).includes('permission denied');}
         if(!denied)throw Error('READ bypass');return denied;
       } function shutdown(){}
    "#;
    package(&xpi,manifest,("bootstrap.ts",source))?;let plugin=registry.install_xpi(&xpi)?;
    // Deliberately forged but internally canonical bootstrap identity: even
    // if a host mistakenly sent this data, no READ gate means no live RPC.
    let id="aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";let seed=format!("item:{id}");
    let dto=json!({"id":id,"nativeID":id,"numericId":compat::numeric_alias(&seed),"key":compat::key_alias(&seed),"libraryID":1,"kind":"item","itemType":"document","revision":1,"collections":[]});
    struct Denial{calls:usize,dto:Value}
    impl Bridge for Denial{
        fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"selection":[self.dto.clone()]}))}
        fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized collection membership reached bridge")}
    }
    let mut d=Denial{calls:0,dto};let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
    assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut d,&opts)?.startup_result,true);assert_eq!(d.calls,0);Ok(())
}
