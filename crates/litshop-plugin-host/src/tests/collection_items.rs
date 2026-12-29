// Original owned fixtures; no third party plugin code or Zotero core.
use super::*;

#[test]
fn owned_collection_items_synchronous_snapshot_and_exact_live_scope() -> Result<()> {
    let node = find_node(Path::new("node"))?;
    for legacy in [false, true] {
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path().join("library"))?;
        let collection =
            lib.create_collection(lib.organization()?.revision, "Selected papers", None)?;
        let nested = lib.create_collection(
            lib.organization()?.revision,
            "Nested papers",
            Some(&collection),
        )?;
        let hidden = lib.create_collection(lib.organization()?.revision, "Private folder", None)?;
        let first = lib.create("Owned first")?;
        let second = lib.create("Owned second")?;
        let nested_item = lib.create("Nested only")?;
        let private = lib.create("PRIVATE_UNAUTHORIZED")?;
        let hidden_item = lib.create("HIDDEN_UNAUTHORIZED")?;
        for (id, col) in [
            (&first, &collection),
            (&second, &collection),
            (&nested_item, &nested),
            (&private, &collection),
            (&hidden_item, &hidden),
        ] {
            lib.set_collection_membership(id, lib.load(id)?.revision, col, true)?;
        }
        lib.add_note(&first, "Owned child note")?;
        let registry = PluginRegistry::open(td.path().join("plugins"))?;
        let xpi = td.path().join("owned.xpi");
        let manifest = if legacy {
            r#"{"manifest_version":2,"name":"Owned collection fixture","version":"1","applications":{"zotero":{"id":"collection-legacy@lit.local"}}}"#
        } else {
            r#"{"manifest_version":3,"name":"Owned collection fixture","version":"1","lit_plugin":{"id":"collection-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#
        };
        let script = r#"
            async function startup(){
                const pane=Zotero.getActiveZoteroPane(), collection=pane.getSelectedCollection();
                const selected=pane.getSelectedItems()[0], rows=collection.getChildItems(), ids=collection.getChildItems(true);
                if(!Array.isArray(rows)||!Array.isArray(ids)||rows.length!==2||ids.length!==2)throw Error('not complete synchronous scoped array');
                if(!rows.includes(selected)||rows.some(r=>!r.isRegularItem())||!rows.some(r=>r.getField('title')==='Owned second')||
                   rows.some(r=>r.getField('title').includes('UNAUTHORIZED')||r.getField('title')==='Nested only')||
                   rows.some(r=>!ids.includes(r.id)||Zotero.Items.get(r.id)!==r))throw Error('wrong identity/scope');
                for(const args of [['true'],[true,false]]){let denied=false;try{collection.getChildItems(...args)}catch(e){denied=true;}if(!denied)throw Error('unsupported collection flags');}
                let privateDenied=false;try{await Zotero.Items.getAsync(__PRIVATE_FIXTURE_ID__)}catch(e){privateDenied=true;}
                if(!privateDenied)throw Error('private item read');
                let sql=false;try{await Zotero.DB.queryAsync('SELECT * FROM items')}catch(e){sql=true;}
                let transaction=false;try{await Zotero.DB.executeTransaction(()=>true)}catch(e){transaction=true;}
                let file=false;try{await Zotero.File.getContentsAsync('/synthetic/unauthorized/workspace.txt')}catch(e){file=true;}
                if(!sql||!transaction||!file||typeof require!=='undefined'||typeof process!=='undefined'||typeof fetch!=='undefined')
                    throw Error('privileged API or filesystem escape');
                // A worker-local identity mutation cannot widen the native
                // collection or substitute a different canonical record.
                const savedID=selected._data.nativeID;
                selected._data.nativeID=__PRIVATE_FIXTURE_ID__;
                let badIdentity=false;try{collection.getChildItems()}catch(e){badIdentity=true;}
                selected._data.nativeID=savedID;
                if(!badIdentity)throw Error('mutated canonical item accepted');
                const savedCollection=collection._data.id;
                collection._data.id=__PRIVATE_COLLECTION_ID__;
                let badCollection=false;try{await collection.getChildItemsAsync()}catch(e){badCollection=true;}
                collection._data.id=savedCollection;
                if(!badCollection)throw Error('mutated collection accepted');
                const nested=(await Zotero.Collections.getByLibraryAsync(1)).find(c=>c.name==='Nested papers');
                if(!nested)throw Error('nested fixture');
                let absent=false;try{nested.getChildItems()}catch(e){absent=true;}
                if(!absent)throw Error('implicit nonselected snapshot');
                const nestedRows=await nested.getChildItemsAsync();
                if(nestedRows.length!==1||nestedRows[0].getField('title')!=='Nested only')throw Error('nested exact membership');
                const fresh=await collection.getChildItemsAsync();
                if(fresh.length!==3||!fresh.includes(selected)||!fresh.includes(nestedRows[0])||selected.getField('title')!=='Fresh title')throw Error('live canonical refresh and membership addition');
                let stale=false;try{collection.getChildItems()}catch(e){stale=true;}
                if(!stale)throw Error('old startup snapshot reused after live refresh');
                selected.setField('title','Unsaved local draft');
                let dirty=false;try{await collection.getChildItemsAsync()}catch(e){dirty=true;}
                if(!dirty||selected.getField('title')!=='Unsaved local draft')throw Error('local draft overwritten');
                return true;
            } function shutdown(){}
        "#;
        let script = script
            .replace("__PRIVATE_FIXTURE_ID__", &serde_json::to_string(&private)?)
            .replace(
                "__PRIVATE_COLLECTION_ID__",
                &serde_json::to_string(&hidden)?,
            );
        package(
            &xpi,
            manifest,
            (
                if legacy {
                    "bootstrap.js"
                } else {
                    "bootstrap.ts"
                },
                &script,
            ),
        )?;
        let plugin = registry.install_xpi(&xpi)?;
        let mut bridge = LibraryBridge::readonly_scoped(
            lib.root(),
            vec![first.clone(), second.clone(), nested_item.clone()],
        )?
        .with_selection(vec![first.clone()], Some(collection.clone()))?;
        let context = bridge.bootstrap_context(&BTreeSet::from([READ.into()]))?;
        assert_eq!(
            context["collectionItemsSnapshot"]["items"]
                .as_array()
                .context("no snapshot")?
                .len(),
            2
        );
        assert!(!context.to_string().contains("UNAUTHORIZED"));
        for bad in [
            json!({"collectionID":hidden}),
            json!({"collectionID":collection,"recursive":true}),
            json!({"collectionID":42}),
        ] {
            assert!(bridge.invoke("collections.itemsExact", bad).is_err());
        }
        assert_eq!(permission("collections.itemsExact"), Some(READ));
        let context = bridge.bootstrap_context(&BTreeSet::new())?;
        assert!(context.get("collectionItemsSnapshot").is_none());
        struct Edit<'a> {
            inner: LibraryBridge<'a>,
            writer: &'a mut Library,
            id: String,
            collection: String,
            newly_direct: String,
            calls: usize,
        }
        impl Bridge for Edit<'_> {
            fn bootstrap_context(&mut self, p: &BTreeSet<String>) -> Result<Value> {
                self.inner.bootstrap_context(p)
            }
            fn invoke(&mut self, m: &str, p: Value) -> Result<Value> {
                if m == "collections.itemsExact" && p["collectionID"] == self.collection {
                    self.calls += 1;
                    if self.calls == 1 {
                        self.writer.set_title(&self.id, "Fresh title")?;
                        self.writer.set_collection_membership(
                            &self.newly_direct,
                            self.writer.load(&self.newly_direct)?.revision,
                            &self.collection,
                            true,
                        )?;
                    }
                }
                self.inner.invoke(m, p)
            }
        }
        let mut edit = Edit {
            inner: bridge,
            writer: &mut lib,
            id: first,
            collection,
            newly_direct: nested_item,
            calls: 0,
        };
        let options = RunOptions {
            node: node.clone(),
            policy: RuntimePolicy::TrustedUnsandboxed,
            permissions: BTreeSet::from([READ.into()]),
            ..Default::default()
        };
        assert_eq!(
            registry
                .run(
                    &plugin.manifest.id,
                    &plugin.manifest.version,
                    &mut edit,
                    &options
                )?
                .startup_result,
            true
        );
        assert_eq!(edit.calls, 2);
    }
    Ok(())
}

#[test]
fn owned_collection_items_snapshot_refuses_over_budget_scope() -> Result<()> {
    let td = tempfile::tempdir()?;
    let mut lib = Library::open(td.path().join("library"))?;
    let selected = lib.create("Selected")?;
    let collection =
        lib.create_collection(lib.organization()?.revision, "Selected collection", None)?;
    lib.set_collection_membership(&selected, lib.load(&selected)?.revision, &collection, true)?;
    let mut ids = vec![selected.clone()];
    for i in 0..64 {
        ids.push(lib.create(&format!("Other {i}"))?);
    }
    let mut bridge = LibraryBridge::readonly_scoped(lib.root(), ids)?
        .with_selection(vec![selected], Some(collection.clone()))?;
    let context = bridge.bootstrap_context(&BTreeSet::from([READ.into()]))?;
    assert!(
        context.get("collectionItemsSnapshot").is_none(),
        "must not silently truncate scoped snapshot"
    );
    let exact = bridge.invoke("collections.itemsExact", json!({"collectionID":collection}))?;
    assert_eq!(exact["items"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn owned_collection_items_runner_rejects_forged_snapshot_without_read() -> Result<()> {
    let td = tempfile::tempdir()?;
    let registry = PluginRegistry::open(td.path().join("plugins"))?;
    let xpi = td.path().join("owned-deny.xpi");
    let manifest = r#"{"manifest_version":3,"name":"Owned collection permission fixture","version":"1","lit_plugin":{"id":"collection-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read"]}}"#;
    let script = r#"
        async function startup():Promise<boolean>{
            const c=Zotero.getActiveZoteroPane().getSelectedCollection();
            let sync=false;try{c.getChildItems()}catch(e){sync=true;}
            let asyncDenied=false;try{await c.getChildItemsAsync()}catch(e){asyncDenied=true;}
            return sync&&asyncDenied;
        } function shutdown(){}
    "#;
    package(&xpi, manifest, ("bootstrap.ts", script))?;
    let plugin = registry.install_xpi(&xpi)?;
    struct Forgery {
        calls: usize,
    }
    impl Bridge for Forgery {
        fn bootstrap_context(&mut self, _: &BTreeSet<String>) -> Result<Value> {
            let collection = json!({"id":"owned-col","membership":"owned-col","path":"Owned","name":"Owned","numericId":43,"key":"ABCDEFGH","libraryID":1});
            let item = json!({"nativeID":"owned-unit","id":"owned-unit","numericId":44,"key":"BCDEFGHJ","libraryID":1,"kind":"item","itemType":"document","title":"FORGED_NOT_AUTHORIZED","revision":1,"collections":["owned-col"],"collectionObjects":[collection.clone()]});
            Ok(
                json!({"collections":[collection],"selectedCollection":"owned-col","selection":[],"collectionItemsSnapshot":{"collectionID":"owned-col","items":[item]}}),
            )
        }
        fn invoke(&mut self, _: &str, _: Value) -> Result<Value> {
            self.calls += 1;
            bail!("Unapproved collection call reached native bridge")
        }
    }
    let mut bridge = Forgery { calls: 0 };
    let options = RunOptions {
        node: find_node(Path::new("node"))?,
        policy: RuntimePolicy::TrustedUnsandboxed,
        permissions: BTreeSet::new(),
        ..Default::default()
    };
    assert_eq!(
        registry
            .run(
                &plugin.manifest.id,
                &plugin.manifest.version,
                &mut bridge,
                &options
            )?
            .startup_result,
        true
    );
    assert_eq!(bridge.calls, 0);
    Ok(())
}
