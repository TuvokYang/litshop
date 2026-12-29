// Independent owned fixtures, not third-party plugin code.
use super::*;

#[test]
fn owned_quick_copy_native_styles_exact_snapshot_and_current_reads() -> Result<()> {
    let node = find_node(Path::new("node"))?;
    for legacy in [false, true] {
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path().join("library"))?;
        let first = lib.create_with_metadata(
            "Owned article <script>alert(1)</script>",
            Metadata {
                item_type: Some("journalArticle".into()),
                date: Some("2025-03-14".into()),
                publication: Some("Owned Journal".into()),
                creators: vec!["Ada Lovelace".into()],
                url: Some("https://example.invalid/paper?access_token=HIDDEN_CAPABILITY".into()),
                ..Default::default()
            },
        )?;
        let second = lib.create_with_metadata(
            "Owned second book",
            Metadata {
                item_type: Some("book".into()),
                date: Some("2024".into()),
                creators: vec!["Grace Hopper".into()],
                extra: std::collections::BTreeMap::from([(
                    "publisher".into(),
                    "Owned Press".into(),
                )]),
                ..Default::default()
            },
        )?;
        let private = lib.create("HIDDEN_PRIVATE")?;
        let rev = lib.load(&first)?.revision;
        let private_rev = lib.load(&private)?.revision;
        let registry = PluginRegistry::open(td.path().join("plugins"))?;
        let xpi = td.path().join("owned.xpi");
        let manifest = if legacy {
            r#"{"manifest_version":2,"name":"Owned Quick Copy","version":"1","applications":{"zotero":{"id":"quickcopy-legacy@lit.local"}}}"#
        } else {
            r#"{"manifest_version":3,"name":"Owned Quick Copy","version":"1","lit_plugin":{"id":"quickcopy-ts@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read","citation:export"]}}"#
        };
        let source = r#"
            async function startup(){
                const items=Zotero.getActiveZoteroPane().getSelectedItems();
                await Zotero.Schema.schemaUpdatePromise;
                const styles=Zotero.Styles.getVisible();
                if(styles.length!==2||styles.some(s=>!s.hasBibliography||!s.title||!s.styleID))throw Error('style catalog');
                for(const style of styles){
                    if(Zotero.Styles.get(style.styleID).title!==style.title)throw Error('style lookup');
                    const format='bibliography='+style.styleID;
                    const sync=Zotero.QuickCopy.getContentFromItems(items,format);
                    const asyncResult=await Zotero.QuickCopy.getContentFromItemsAsync(items,format);
                    if(sync.text!==asyncResult.text||sync.html!==asyncResult.html||
                       !sync.text.includes('Owned article')||!sync.text.includes('Owned second book')||
                       !sync.html.includes('csl-entry')||sync.html.includes('<script>')||
                       sync.text.includes('HIDDEN_')||sync.html.includes('HIDDEN_'))throw Error('native bibliography parity');
                    const cite=Zotero.QuickCopy.getContentFromItems(items,format,null,true);
                    const liveCite=await Zotero.QuickCopy.getContentFromItemsAsync(items,format,true);
                    if(!cite.text||cite.text!==liveCite.text||cite.html!==liveCite.html||cite.text===sync.text)throw Error('native citation parity');
                }
                const format='bibliography='+styles[0].styleID;
                let wrong=false;try{Zotero.QuickCopy.getContentFromItems([items[0]],format)}catch(e){wrong=true;}
                if(!wrong)throw Error('unreviewed synchronous subset');
                const subset=await Zotero.QuickCopy.getContentFromItemsAsync([items[0]],format);
                if(!subset.text.includes('Owned article')||subset.text.includes('Owned second book'))throw Error('async subset');
                let denied=false;try{await Zotero.QuickCopy.getContentFromItemsAsync(items,'bibliography=https://evil.invalid/style')}catch(e){denied=true;}
                if(!denied)throw Error('arbitrary style locator');
                let stale=false;try{await Zotero.QuickCopy.getContentFromItemsAsync(items,format)}catch(e){stale=true;}
                if(!stale)throw Error('stale native revision accepted');
                await Zotero.Items.getAsync(items[0].id);
                let old=false;try{Zotero.QuickCopy.getContentFromItems(items,format)}catch(e){old=true;}
                if(!old)throw Error('old startup snapshot reused after reload');
                const fresh=await Zotero.QuickCopy.getContentFromItemsAsync(items,format);
                if(!fresh.text.includes('Fresh titled article'))throw Error('fresh native render');
                items[0].setField('title','Unsaved local draft');
                let dirtySync=false;try{Zotero.QuickCopy.getContentFromItems(items,format)}catch(e){dirtySync=true;}
                let dirtyAsync=false;try{await Zotero.QuickCopy.getContentFromItemsAsync(items,format)}catch(e){dirtyAsync=true;}
                if(!dirtySync||!dirtyAsync)throw Error('dirty draft citation accepted');
                return true;
            } function shutdown(){}
        "#;
        package(
            &xpi,
            manifest,
            (
                if legacy {
                    "bootstrap.js"
                } else {
                    "bootstrap.ts"
                },
                source,
            ),
        )?;
        let plugin = registry.install_xpi(&xpi)?;
        let mut bridge =
            LibraryBridge::readonly_scoped(lib.root(), vec![first.clone(), second.clone()])?
                .with_selection(vec![first.clone(), second.clone()], None)?;
        let perms = BTreeSet::from([READ.into(), CITATION_EXPORT.into()]);
        let context = bridge.bootstrap_context(&perms)?;
        let style = context["citationStyles"][0]["styleID"]
            .as_str()
            .context("missing actual style")?;
        assert_eq!(permission("citation.quickCopy"), Some(CITATION_EXPORT));
        for bad in [
            json!({"items":[{"id":private,"revision":private_rev}],"styleID":style,"asCitation":false}),
            json!({"items":[{"id":first,"revision":rev-1}],"styleID":style,"asCitation":false}),
            json!({"items":[{"id":first,"revision":rev},{"id":first,"revision":rev}],"styleID":style,"asCitation":false}),
            json!({"items":[{"id":first,"revision":rev}],"styleID":style,"asCitation":false,"xml":"fake"}),
        ] {
            assert!(bridge.invoke("citation.quickCopy", bad).is_err());
        }
        assert!(
            bridge.bootstrap_context(&BTreeSet::from([READ.into()]))?["citationStyles"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        struct Edit<'a> {
            inner: LibraryBridge<'a>,
            writer: &'a mut Library,
            id: String,
            calls: usize,
        }
        impl Bridge for Edit<'_> {
            fn bootstrap_context(&mut self, p: &BTreeSet<String>) -> Result<Value> {
                self.inner.bootstrap_context(p)
            }
            fn invoke(&mut self, m: &str, p: Value) -> Result<Value> {
                if m == "citation.quickCopy" {
                    self.calls += 1;
                    if self.calls == 6 {
                        self.writer.set_title(&self.id, "Fresh titled article")?;
                    }
                }
                self.inner.invoke(m, p)
            }
        }
        let mut wrapped = Edit {
            inner: bridge,
            writer: &mut lib,
            id: first.clone(),
            calls: 0,
        };
        let options = RunOptions {
            node: node.clone(),
            policy: RuntimePolicy::TrustedUnsandboxed,
            permissions: perms,
            ..Default::default()
        };
        assert_eq!(
            registry
                .run(
                    &plugin.manifest.id,
                    &plugin.manifest.version,
                    &mut wrapped,
                    &options
                )?
                .startup_result,
            true
        );
        assert_eq!(wrapped.calls, 7);
    }
    Ok(())
}

#[test]
fn owned_quick_copy_requires_both_permissions_even_if_bootstrap_forged() -> Result<()> {
    let td = tempfile::tempdir()?;
    let registry = PluginRegistry::open(td.path().join("plugins"))?;
    let xpi = td.path().join("owned.xpi");
    let manifest = r#"{"manifest_version":3,"name":"Owned Quick Copy deny","version":"1","lit_plugin":{"id":"quickcopy-deny@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read","citation:export"]}}"#;
    let script = r#"
        async function startup():Promise<boolean>{
            let denied=false;try{Zotero.Styles.getVisible()}catch(e){denied=true;}
            if(!denied)throw Error('style permission bypass');
            let sync=false;try{Zotero.QuickCopy.getContentFromItems(Zotero.getActiveZoteroPane().getSelectedItems(),'bibliography=http://www.zotero.org/styles/apa')}catch(e){sync=true;}
            let asyncDenied=false;try{await Zotero.QuickCopy.getContentFromItemsAsync(Zotero.getActiveZoteroPane().getSelectedItems(),'bibliography=http://www.zotero.org/styles/apa')}catch(e){asyncDenied=true;}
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
            Ok(
                json!({"selection":[{"id":"owned","nativeID":"owned","numericId":42,"kind":"item","itemType":"document","revision":1}],
                "citationStyles":[{"styleID":"http://www.zotero.org/styles/apa","title":"fake","hasBibliography":true}],
                "quickCopySnapshot":[{"styleID":"http://www.zotero.org/styles/apa","items":[{"id":"owned","revision":1}],
                    "output":{"bibliography":{"text":"fake","html":"fake"},"citation":{"text":"fake","html":"fake"}}}]}),
            )
        }
        fn invoke(&mut self, _: &str, _: Value) -> Result<Value> {
            self.calls += 1;
            bail!("Missing permission reached host")
        }
    }
    for permission in [READ, CITATION_EXPORT] {
        let mut bridge = Forgery { calls: 0 };
        let options = RunOptions {
            node: find_node(Path::new("node"))?,
            policy: RuntimePolicy::TrustedUnsandboxed,
            permissions: BTreeSet::from([permission.into()]),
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
    }
    Ok(())
}
