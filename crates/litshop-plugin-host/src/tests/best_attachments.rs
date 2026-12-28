// Independent owned fixtures only. No third-party package or network calls.
use super::*;

#[test]
fn owned_node_best_attachment_ts_and_legacy_native_scope_stale_recheck(){
    let node=find_node(Path::new("node")).expect("owned fixture requires actual Node 22.13+");
    for legacy in [false,true]{
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let root=td.path().join("library");let mut lib=Library::open(&root).unwrap();
        let id=lib.create("Owned article").unwrap();let empty=lib.create("Owned empty").unwrap();let private=lib.create("Private article").unwrap();
        let txt=td.path().join("notes.txt");let pdf1=td.path().join("first.pdf");let pdf2=td.path().join("second.pdf");let hidden=td.path().join("never-authorized.pdf");
        fs::write(&txt,b"owned text").unwrap();fs::write(&pdf1,b"%PDF-1.4 owned first bytes").unwrap();fs::write(&pdf2,b"%PDF-1.4 owned second bytes").unwrap();fs::write(&hidden,b"%PDF-1.4 private bytes").unwrap();
        // First attachment deliberately isn't a PDF. PDF tie order must stay
        // in native manifest order, not arbitrary alias or filename sorting.
        lib.add_attachment(&id,&txt).unwrap();lib.add_attachment(&id,&pdf1).unwrap();lib.add_attachment(&id,&pdf2).unwrap();lib.add_attachment(&private,&hidden).unwrap();
        let manifest=lib.load(&id).unwrap();let plain=manifest.attachments[0].clone();let first=manifest.attachments[1].clone();let second=manifest.attachments[2].clone();
        lib.add_annotation(&id,litshop_core::AnnotationInput{attachment_id:first.id.clone(),kind:"highlight".into(),text:"Owned quote".into(),comment:"Owned comment".into(),page:Some(1),timestamp_ms:None,anchor:json!({"hidden":"not a public attachment descriptor"}),color:Some("#ffff00".into())}).unwrap();
        lib.add_note(&id,"Owned note").unwrap();lib.migrate_unit_to_pack(&id).unwrap();
        let revision=lib.load(&id).unwrap().revision;let private_revision=lib.load(&private).unwrap().revision;let empty_revision=lib.load(&empty).unwrap().revision;
        let mut inner=LibraryBridge::readonly_scoped(&root,vec![id.clone(),empty.clone()]).unwrap().with_selection(vec![id.clone(),empty.clone(),private.clone()],None).unwrap();

        // Direct native bridge rejects unknown/private IDs, any child ID,
        // stale/missing revisions and attempted path/argument injection.
        assert_eq!(permission("attachments.best"),Some(READ));
        for bad in [
            json!({"id":private,"expectedRevision":private_revision}),
            json!({"id":first.id,"expectedRevision":revision}),
            json!({"id":id,"expectedRevision":revision-1}),
            json!({"id":id}),
            json!({"id":id,"expectedRevision":revision,"path":"/private/path"}),
            json!({"id":td.path().to_string_lossy(),"expectedRevision":revision}),
            json!({"id":compat::numeric_alias(&format!("item:{id}")),"expectedRevision":revision}),
        ]{assert!(inner.invoke("attachments.best",bad).is_err());}
        let native=inner.invoke("attachments.best",json!({"id":id,"expectedRevision":revision})).unwrap();
        assert_eq!(native["revision"],revision);
        assert_eq!(native["items"].as_array().unwrap().iter().map(|a|a["nativeID"].as_str().unwrap()).collect::<Vec<_>>(),[first.id.as_str(),second.id.as_str(),plain.id.as_str()]);
        assert_eq!(native["items"][0]["annotationCount"],1);
        let payload=native.to_string();
        for forbidden in ["relative_path","sha256","private bytes","owned first bytes","never-authorized.pdf","not a public attachment descriptor"]{assert!(!payload.contains(forbidden),"unexpected descriptor data: {forbidden}");}
        assert!(!payload.contains(td.path().to_string_lossy().as_ref()));
        assert_eq!(inner.invoke("attachments.best",json!({"id":empty,"expectedRevision":empty_revision})).unwrap()["items"],json!([]));

        struct RemoveDuringRead<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,unit:String,attachment:String,reads:usize}
        impl Bridge for RemoveDuringRead<'_>{
            fn bootstrap_context(&mut self,permissions:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(permissions)}
            fn invoke(&mut self,method:&str,params:Value)->Result<Value>{
                if method=="attachments.best"{
                    self.reads+=1;
                    if self.reads==3{
                        // Actual native removal of owned current attachment
                        // and its annotation, after a previously cached read.
                        self.writer.remove_attachment(&self.unit,&self.attachment,true)?;
                    }
                }
                self.inner.invoke(method,params)
            }
        }
        let xpi=td.path().join("owned-best.xpi");
        let manifest=if legacy{
            r#"{"manifest_version":2,"name":"Owned best attachment legacy fixture","version":"1.0","applications":{"zotero":{"id":"owned-best-legacy@lit.local"}}}"#
        }else{
            r#"{"manifest_version":3,"name":"Owned best attachment TS fixture","version":"1.0","lit_plugin":{"id":"owned-best-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#
        };
        let source=r#"
        async function startup(){
            const selected=Zotero.getActiveZoteroPane().getSelectedItems();
            if(selected.length!==2)throw Error('private selection leaked');
            const parent=selected.find(i=>i.nativeID==='__UNIT__');
            const empty=selected.find(i=>i.nativeID==='__EMPTY__');
            if(!parent||!empty||typeof parent.id!=='__IDTYPE__')throw Error('identity mode');
            const all=await parent.getBestAttachments();
            if(all.map(a=>a.getFilename()).join(',')!=='first.pdf,second.pdf,notes.txt')throw Error('native preference order');
            if(all[0]!==Zotero.Items.get(all[0].id)||all[0].parentItem!==parent||!all[0].isPDFAttachment())throw Error('canonical attachment parent');
            if((await parent.getBestAttachment())!==all[0])throw Error('best attachment identity');
            if(await all[0].getFilePathAsync()!==false||await all[0].fileExists()!==false)throw Error('implicit resource grant');
            let contentDenied=false;try{await all[0].attachmentText;}catch(e){contentDenied=true;}
            if(!contentDenied)throw Error('implicit original content');
            const ann=await all[0].getAnnotationsAsync();
            if(ann.length!==1||ann[0].annotationText!=='Owned quote')throw Error('typed annotation bridge from best attachment');
            let stale=false;try{await parent.getBestAttachments();}catch(e){stale=true;}
            if(!stale)throw Error('stale parent accepted after native removal');
            await parent.reload(null,true);
            const next=await parent.getBestAttachment();
            if(!next||next.nativeID!=='__SECOND__'||next===all[0])throw Error('native removal not reflected after explicit refresh');
            const remaining=await parent.getBestAttachments();
            if(remaining.map(a=>a.getFilename()).join(',')!=='second.pdf,notes.txt')throw Error('stale removed attachment returned');
            let wrongKind=false;try{await next.getBestAttachments();}catch(e){wrongKind=true;}
            let unsaved=false;try{await new Zotero.Item('document').getBestAttachment();}catch(e){unsaved=true;}
            parent.setField('title','Local draft');let dirty=false;try{await parent.getBestAttachment();}catch(e){dirty=true;}
            if(!wrongKind||!unsaved||!dirty)throw Error('invalid parent accepted');
            await parent.reload(null,true);
            if((await empty.getBestAttachments()).length!==0||await empty.getBestAttachment()!==false)throw Error('empty attachment semantics');
            let outside=false;try{await Zotero.Items.getAsync('__PRIVATE__');}catch(e){outside=true;}
            if(!outside)throw Error('scope escape');
            return {best:next.nativeID,stale,contentDenied,outside,mode:typeof parent.id};
        }
        function shutdown(){}
        "#.replace("__UNIT__",&id).replace("__EMPTY__",&empty).replace("__SECOND__",&second.id).replace("__PRIVATE__",&private).replace("__IDTYPE__",if legacy{"number"}else{"string"});
        let source=if legacy{source}else{source.replace("async function startup(){","async function startup(): Promise<object> {")};
        package(&xpi,manifest,(if legacy{"bootstrap.js"}else{"bootstrap.ts"},&source)).unwrap();
        let installed=registry.install_xpi(&xpi).unwrap();
        let mut bridge=RemoveDuringRead{inner,writer:&mut lib,unit:id.clone(),attachment:first.id.clone(),reads:0};
        let options=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into()]),..Default::default()};
        let out=registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&options).unwrap();
        assert!(out.shutdown_complete);
        assert_eq!(out.startup_result,json!({"best":second.id,"stale":true,"contentDenied":true,"outside":true,"mode":if legacy{"number"}else{"string"}}));
        assert_eq!(bridge.reads,7);
        assert!(bridge.inner.invoke("attachments.best",json!({"id":id,"expectedRevision":revision})).is_err());
        drop(bridge);
        assert_eq!(lib.load(&id).unwrap().revision,revision+1);lib.verify_unit(&id).unwrap();
        assert_eq!(lib.load_revision(&id,revision).unwrap().attachments.len(),3);
        assert_eq!(lib.load(&private).unwrap().revision,private_revision);
    }
}

#[test]
fn owned_node_best_attachment_host_denies_missing_read_permission(){
    let node=find_node(Path::new("node")).expect("owned fixture requires actual Node");
    let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
    let xpi=td.path().join("owned-best-deny.xpi");
    let manifest=r#"{"manifest_version":3,"name":"Owned best attachment host permission fixture","version":"1.0","lit_plugin":{"id":"owned-best-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
    let source=r#"
      async function startup(): Promise<boolean> {
        const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
        let denied=false;try{await item.getBestAttachments();}catch(e){denied=String(e).includes('permission denied');}
        if(!denied)throw Error('missing permission accepted');
        return denied;
      }
      function shutdown(){}
    "#;
    package(&xpi,manifest,("bootstrap.ts",source)).unwrap();let p=registry.install_xpi(&xpi).unwrap();
    // Deliberately expose a fabricated, owned item descriptor from a trusted
    // bridge fixture. Even if a native caller accidentally supplies context,
    // the host must enforce READ independently before the method callback.
    struct Deny{calls:usize}
    impl Bridge for Deny{
        fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{
            Ok(json!({"selection":[{"nativeID":"11111111-1111-4111-8111-111111111111","id":"11111111-1111-4111-8111-111111111111","numericId":1,"key":"AAAAAAA2","kind":"item","itemType":"document","revision":1,"title":"Synthetic fixture"}]}))
        }
        fn invoke(&mut self,_:&str,_:Value)->Result<Value>{self.calls+=1;bail!("unauthorized callback reached")}
    }
    let mut bridge=Deny{calls:0};
    let options=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::new(),..Default::default()};
    let report=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&options).unwrap();
    assert_eq!(report.startup_result,true);assert_eq!(bridge.calls,0);
}
