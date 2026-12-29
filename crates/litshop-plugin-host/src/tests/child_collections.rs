// Independent owned fixtures, no third-party plugin or remote requests.
use super::*;
#[test]
fn owned_child_collection_scope_native_and_worker() -> Result<()> {
    let node=find_node(Path::new("node")).expect("actual Node fixture");
    for legacy in [true,false] {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let parent=lib.create_collection(lib.organization()?.revision,"Parent",None)?;
        let child=lib.create_collection(lib.organization()?.revision,"Visible child",Some(&parent))?;
        let grand=lib.create_collection(lib.organization()?.revision,"Visible grandchild",Some(&child))?;
        let private=lib.create_collection(lib.organization()?.revision,"Private sibling",Some(&parent))?;
        let empty=lib.create_collection(lib.organization()?.revision,"Empty sibling",Some(&parent))?;
        let a=lib.create("Owned item")?;
        let b=lib.create("Private item")?;
        for id in [&parent,&child,&grand] { lib.set_collection_membership(&a,lib.load(&a)?.revision,id,true)?; }
        lib.set_collection_membership(&b,lib.load(&b)?.revision,&private,true)?;
        let registry=PluginRegistry::open(td.path().join("plugins"))?;
        let xpi=td.path().join("owned.xpi");
        let manifest=if legacy{
            r#"{"manifest_version":2,"name":"Owned hierarchy","version":"1","applications":{"zotero":{"id":"hierarchy-legacy@lit.local"}}}"#
        }else{
            r#"{"manifest_version":3,"name":"Owned hierarchy","version":"1","lit_plugin":{"id":"hierarchy-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#
        };
        let private_key=crate::compat::key_alias(&format!("collection:{}",litshop_core::collection_membership_key(&private)?));
        let child_key=crate::compat::key_alias(&format!("collection:{}",litshop_core::collection_membership_key(&child)?));
        let source=r#"
        async function startup(){
          const all=await Zotero.Collections.getAll();
          const parent=all.find(c=>c.name==='Parent'),child=all.find(c=>c.name==='Visible child'),grand=all.find(c=>c.name==='Visible grandchild');
          if(all.length!==3||!parent||!child||!grand)throw Error('scoped catalog');
          if(parent.getChildCollections().length!==1||parent.getChildCollections()[0]!==child||parent.getChildCollections(true)[0]!==child.id)throw Error('cached canonical direct children');
          if(typeof child.id!=='__IDTYPE__'||(await parent.getChildCollectionsAsync())[0]!==child||(await parent.getChildCollectionsAsync(true))[0]!==child.id)throw Error('native direct children');
          if((await child.getChildCollectionsAsync())[0]!==grand||(await grand.getChildCollectionsAsync()).length!==0)throw Error('one level only');
          let bad=false;try{await parent.getChildCollectionsAsync('true');}catch(e){bad=true;}if(!bad)throw Error('invalid flag accepted');
          if(Zotero.Collections.getByLibraryAndKey(1,child.key)!==child||
             await Zotero.Collections.getByLibraryAndKeyAsync(1,child.key)!==child||
             Zotero.Collections.getIDFromLibraryAndKey(1,child.key)!==child.id||
             await Zotero.Collections.getIDFromLibraryAndKeyAsync(1,child.key)!==child.id)throw Error('canonical key and ID lookup');
          for(const args of [[1,child._data.id],[1,child.path],[1,child.collectionID],[2,child.key],[1,child.key,{noCache:true}]]){
             let rejected=false;try{await Zotero.Collections.getByLibraryAndKeyAsync(...args)}catch(e){rejected=true;}
             if(!rejected)throw Error('private or alias collection lookup accepted');
          }
          if(await Zotero.Collections.getByLibraryAndKeyAsync(1,'__PRIVATE_KEY__')!==false||
             await Zotero.Collections.getIDFromLibraryAndKeyAsync(1,'__PRIVATE_KEY__')!==false||
             Zotero.Collections.getIDFromLibraryAndKey(1,'__PRIVATE_KEY__')!==false)throw Error('private key visible');
          const old=child._data.key;child._data.key='AAAAAAAA';
          bad=false;try{Zotero.Collections.getByLibraryAndKey(1,old)}catch(e){bad=true;}
          child._data.key=old;if(!bad)throw Error('mutated collection key accepted');
          if(await Zotero.Collections.getAsync('__PRIVATE__'))throw Error('private sibling leaked');
          bad=false;try{await parent.getChildCollectionsAsync.call({_data:{id:'__PRIVATE__'}});}catch(e){bad=true;}if(!bad)throw Error('forged parent accepted');
          if(JSON.stringify(all).includes('Empty sibling')||JSON.stringify(all).includes('Private sibling'))throw Error('private definition leaked');
          return true;
        } function shutdown(){}
        "#.replace("__IDTYPE__",if legacy{"number"}else{"string"}).replace("__PRIVATE__",&private).replace("__PRIVATE_KEY__",&private_key);
        package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
        let installed=registry.install_xpi(&xpi)?;
        let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone()])?;
        assert_eq!(permission("collections.children"),Some(READ));
        assert_eq!(permission("collections.key"),Some(READ));
        assert_eq!(bridge.invoke("collections.key",json!({"libraryID":1,"key":child_key}))?["id"],child);
        assert_eq!(bridge.invoke("collections.key",json!({"libraryID":1,"key":private_key}))?,false);
        for bad in [
            json!({"libraryID":1,"key":child}),
            json!({"libraryID":2,"key":child_key}),
            json!({"libraryID":1,"key":child_key,"extra":true}),
        ] {assert!(bridge.invoke("collections.key",bad).is_err());}
        let children=bridge.invoke("collections.children",json!({"parentID":parent}))?;
        assert_eq!(children.as_array().unwrap().len(),1);assert_eq!(children[0]["id"],child);
        for bad in [json!({"parentID":private}),json!({"parentID":empty}),json!({"parentID":42}),json!({"parentID":parent,"recursive":true})] {
            assert!(bridge.invoke("collections.children",bad).is_err());
        }
        let mut opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        opts.permissions.insert(READ.into());
        assert_eq!(registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts)?.startup_result,true);
        let mut stale=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone()])?;
        lib.move_collection(lib.organization()?.revision,&child,None)?;
        assert!(stale.invoke("collections.children",json!({"parentID":parent})).is_err());
        assert!(stale.invoke("collections.key",json!({"libraryID":1,"key":child_key})).is_err());
        let mut fresh=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone()])?;
        assert_eq!(fresh.invoke("collections.children",json!({"parentID":parent}))?,json!([]));
        assert_eq!(fresh.invoke("collections.children",json!({"parentID":child}))?[0]["id"],grand);
        assert_eq!(fresh.invoke("collections.key",json!({"libraryID":1,"key":child_key}))?["id"],child);
        lib.set_collection_membership(&a,lib.load(&a)?.revision,&child,false)?;
        assert_eq!(fresh.invoke("collections.key",json!({"libraryID":1,"key":child_key}))?,false);
    }
    Ok(())
}

#[test]
fn owned_child_collection_host_permission_denial() -> Result<()> {
    let td=tempfile::tempdir()?;
    let registry=PluginRegistry::open(td.path().join("plugins"))?;
    let xpi=td.path().join("owned-denial.xpi");
    let manifest=r#"{"manifest_version":3,"name":"Owned hierarchy denial","version":"1","lit_plugin":{"id":"hierarchy-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
    let script=r#"
    async function startup(): Promise<boolean> {
       const parent=Zotero.Collections.get('fixture');
       let denied=false; try{await parent.getChildCollectionsAsync();}catch(e){denied=String(e).includes('permission denied');}
       if(!denied)throw Error('native permission bypass');
       denied=false;try{await Zotero.Collections.getByLibraryAndKeyAsync(1,'AAAAAAA2')}catch(e){denied=String(e).includes('permission denied');}
       if(!denied)throw Error('native key permission bypass');return denied;
    } function shutdown(){}
    "#;
    package(&xpi,manifest,("bootstrap.ts",script))?;
    let plugin=registry.install_xpi(&xpi)?;
    struct Denied { calls:usize }
    impl Bridge for Denied {
        fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value> {
            Ok(json!({"collections":[{"id":"fixture","name":"Owned synthetic parent","path":"Owned synthetic parent","numericId":42,"key":"AAAAAAA2"}]}))
        }
        fn invoke(&mut self,_:&str,_:Value)->Result<Value> {
            self.calls+=1;bail!("unauthorized bridge call reached");
        }
    }
    let mut bridge=Denied{calls:0};
    let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
    assert_eq!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut bridge,&opts)?.startup_result,true);
    assert_eq!(bridge.calls,0);Ok(())
}

#[test]
fn owned_live_key_disappearance_revokes_only_exact_cached_collection() -> Result<()> {
    let node=find_node(Path::new("node"))?;
    for legacy in [true,false] {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let target=lib.create_collection(lib.organization()?.revision,"Owner may remove",None)?;
        let retained=lib.create_collection(lib.organization()?.revision,"Retained",None)?;
        let private=lib.create_collection(lib.organization()?.revision,"Private",None)?;
        let unit=lib.create("Owned work")?;
        let other=lib.create("Other private work")?;
        for id in [&target,&retained]{lib.set_collection_membership(&unit,lib.load(&unit)?.revision,id,true)?;}
        lib.set_collection_membership(&other,lib.load(&other)?.revision,&private,true)?;
        let prior_private=lib.load(&other)?;
        let target_key=crate::compat::key_alias(&format!("collection:{}",litshop_core::collection_membership_key(&target)?));
        let registry=PluginRegistry::open(td.path().join("plugins"))?;
        let xpi=td.path().join("owner-removal.xpi");
        let manifest=if legacy{
            r#"{"manifest_version":2,"name":"Owned live membership","version":"1","applications":{"zotero":{"id":"livekey-legacy@lit.local"}}}"#
        }else{
            r#"{"manifest_version":3,"name":"Owned live membership","version":"1","lit_plugin":{"id":"livekey-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#
        };
        let script=r#"
        async function startup(){
          const all=await Zotero.Collections.getAll();
          const target=all.find(c=>c.name==='Owner may remove'),retained=all.find(c=>c.name==='Retained');
          if(all.length!==2||!target||!retained)throw Error('exact owned catalog');
          const key=target.key, retainedKey=retained.key, id=target.id;
          if(await Zotero.Collections.getByLibraryAndKeyAsync(1,key)!==target)throw Error('initial live key');
          // The real native owner removes membership after this response;
          // plugin never gets write authority. Cached snapshot still means
          // exactly the previously read record.
          if(Zotero.Collections.getByLibraryAndKey(1,key)!==target)throw Error('old snapshot altered');
          if(await Zotero.Collections.getByLibraryAndKeyAsync(1,key)!==false)throw Error('stale scope leaked');
          if(Zotero.Collections.getByLibraryAndKey(1,key)!==false||Zotero.Collections.getIDFromLibraryAndKey(1,key)!==false)throw Error('cached revoked key remained');
          if(await Zotero.Collections.getAsync(id)!==false)throw Error('revoked ID alias retained');
          if(Zotero.Collections.getByLibraryAndKey(1,retainedKey)!==retained)throw Error('unrelated identity lost');
          let denied=false;try{await target.getChildItemsAsync();}catch(e){denied=true;}if(!denied)throw Error('revoked object still authoritative');
          return true;
        } function shutdown(){}
        "#;
        package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},script))?;
        let installed=registry.install_xpi(&xpi)?;
        struct OwnerRemoval<'a>{
            native:LibraryBridge<'a>,owner:&'a mut Library,unit:String,target:String,key:String,removed:bool
        }
        impl Bridge for OwnerRemoval<'_>{
            fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.native.bootstrap_context(p)}
            fn begin_run(&mut self){self.native.begin_run();}
            fn finish_run(&mut self,success:bool)->Vec<PluginOutput>{self.native.finish_run(success)}
            fn invoke(&mut self,method:&str,params:Value)->Result<Value>{
                let first=method=="collections.key"&&params["key"]==self.key&&!self.removed;
                let value=self.native.invoke(method,params)?;
                if first{
                    // Synthetic host-owner action, not any worker-provided
                    // value or a method exposed to plugin permissions.
                    ensure!(value["id"]==self.target,"unexpected first native identity");
                    self.owner.set_collection_membership(&self.unit,self.owner.load(&self.unit)?.revision,&self.target,false)?;
                    self.removed=true;
                }
                Ok(value)
            }
        }
        let native=LibraryBridge::readonly_scoped(lib.root(),vec![unit.clone()])?;
        let mut bridge=OwnerRemoval{native,owner:&mut lib,unit:unit.clone(),target:target.clone(),key:target_key,removed:false};
        let opts=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into()]),..Default::default()};
        assert_eq!(registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts)?.startup_result,true);
        assert!(bridge.removed);drop(bridge);
        let saved=lib.load(&unit)?;
        assert!(!saved.metadata.collections.contains(&litshop_core::collection_membership_key(&target)?));
        assert!(saved.metadata.collections.contains(&litshop_core::collection_membership_key(&retained)?));
        assert_eq!(serde_json::to_vec(&lib.load(&other)?)?,serde_json::to_vec(&prior_private)?);
    }
    Ok(())
}
