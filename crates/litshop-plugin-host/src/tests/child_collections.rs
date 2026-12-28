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
        let source=r#"
        async function startup(){
          const all=await Zotero.Collections.getAll();
          const parent=all.find(c=>c.name==='Parent'),child=all.find(c=>c.name==='Visible child'),grand=all.find(c=>c.name==='Visible grandchild');
          if(all.length!==3||!parent||!child||!grand)throw Error('scoped catalog');
          if(parent.getChildCollections().length!==1||parent.getChildCollections()[0]!==child||parent.getChildCollections(true)[0]!==child.id)throw Error('cached canonical direct children');
          if(typeof child.id!=='__IDTYPE__'||(await parent.getChildCollectionsAsync())[0]!==child||(await parent.getChildCollectionsAsync(true))[0]!==child.id)throw Error('native direct children');
          if((await child.getChildCollectionsAsync())[0]!==grand||(await grand.getChildCollectionsAsync()).length!==0)throw Error('one level only');
          let bad=false;try{await parent.getChildCollectionsAsync('true');}catch(e){bad=true;}if(!bad)throw Error('invalid flag accepted');
          if(await Zotero.Collections.getAsync('__PRIVATE__'))throw Error('private sibling leaked');
          bad=false;try{await parent.getChildCollectionsAsync.call({_data:{id:'__PRIVATE__'}});}catch(e){bad=true;}if(!bad)throw Error('forged parent accepted');
          if(JSON.stringify(all).includes('Empty sibling')||JSON.stringify(all).includes('Private sibling'))throw Error('private definition leaked');
          return true;
        } function shutdown(){}
        "#.replace("__IDTYPE__",if legacy{"number"}else{"string"}).replace("__PRIVATE__",&private);
        package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source))?;
        let installed=registry.install_xpi(&xpi)?;
        let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone()])?;
        assert_eq!(permission("collections.children"),Some(READ));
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
        let mut fresh=LibraryBridge::readonly_scoped(lib.root(),vec![a.clone()])?;
        assert_eq!(fresh.invoke("collections.children",json!({"parentID":parent}))?,json!([]));
        assert_eq!(fresh.invoke("collections.children",json!({"parentID":child}))?[0]["id"],grand);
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
       if(!denied)throw Error('native permission bypass');return denied;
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
