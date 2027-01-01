// Packaging only: copy the exact approved build into this crate's OUT_DIR.
// No arbitrary path lookup in the resulting WebView process.
use std::{env,fs,path::{Path,PathBuf},fmt::Write};
use sha2::{Digest,Sha256};
fn main() {
    println!("cargo:rerun-if-env-changed=LITSHOP_APPROVED_WEBVIEW_DIST");
    if env::var_os("CARGO_FEATURE_WINDOWS_HOST").is_none()
        || env::var("CARGO_CFG_TARGET_OS").ok().as_deref() != Some("windows") { return; }
    let root = PathBuf::from(env::var_os("LITSHOP_APPROVED_WEBVIEW_DIST").expect("explicit approved WebView dist required"));
    assert!(root.is_absolute());
    let root = root.canonicalize().expect("approved dist missing");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let assets = out.join("approved-assets");
    fs::create_dir_all(&assets).unwrap();
    let mut names = vec!["browser.html".to_string()];
    // These names are the existing approved build surface; never accept other
    // HTML entry points (synthetic agent/demo, developer preview) or map paths.
    let css = ["gallery.css","research.css","rich-content.css","api-statistics.css",
        "library.css","browser.css","projected-conveyor.css","agent-settings.css"];
    names.extend(css.iter().map(|s| s.to_string()));
    // The exact compiled source entries are supplied by reviewed build.mjs.
    // No source map, declaration, folder, extra HTML or user asset is copied.
    let js = ["agent-settings-contract","agent-settings-index","agent-settings-view","api-statistics",
        "artifact-document","artifact-tab-panel","browser-host","browser-notifications","browser",
        "chat-history-assembly","contracts","coordinator-history-presentation","coordinator-presentation",
        "evidence-client","handoff-card","handoff-client","handoff-presentation","independent-agent-contract",
        "independent-agent-preview","independent-chat-view","index","library-contracts","library-index",
        "library-preview","library-view","native-independent-contract","native-independent-index",
        "native-research-contract","native-research-index","preview","projected-conveyor","projected-scrollbar",
        "quick-assistant-contract","quick-assistant-controller","quick-assistant-history-contract",
        "quick-assistant-history-index","quick-assistant-view","research-board-events","research-board-graph",
        "research-board-shell","research-evidence-dialog","research-evidence-presentation","research-graph-records",
        "research-task-history","research-view","rich-content","synthetic-agent-contract","synthetic-agent-preview",
        "task-card-client","task-card-details","task-card-hover","topology-layout","two-phase-conveyor"];
    names.extend(js.iter().map(|s| format!("{s}.js")));
    let icons = ["app-mark","mic","chain","send","code-file","shield","grid","info","folder","lit-unit","chart","agent-researcher","document","clock","more","at-sign","agent","add","agent-reviewer","bell","library","agent-verifier","agent-writer","quick-assistant","agent-coordinator","attachment","trash","search","agent-executor","compose","region","research","stop","list","close","highlight","model-add","check","chevron-right","refresh","copy","settings","chat","bell-off","chevron-down","note","pdf"];
    names.extend(icons.iter().map(|s| format!("icons/{s}.svg")));
    names.sort();
    let mut css_hash = Sha256::new();
    let mut js_hash = Sha256::new();
    let mut total = 0usize;
    let mut code = String::from("static ASSETS: &[(&str,&str,&[u8])] = &[\n");
    for (i,name) in names.iter().enumerate() {
        let path = root.join(name);
        println!("cargo:rerun-if-changed={}",path.display());
        assert!(plain_file(&root,&path), "asset not a plain member: {name}");
        let bytes = fs::read(&path).expect("approved asset missing");
        assert!(bytes.len() <= 8*1024*1024);
        total = total.checked_add(bytes.len()).unwrap();
        assert!(total <= 32*1024*1024);
        let hash = if name.ends_with(".css") { &mut css_hash } else { &mut js_hash };
        hash.update((name.len() as u64).to_be_bytes()); hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes()); hash.update(&bytes);
        fs::write(assets.join(i.to_string()),bytes).unwrap();
        let mime = if name.ends_with(".js") {"text/javascript; charset=utf-8"} else if name.ends_with(".css") {"text/css; charset=utf-8"}
            else if name.ends_with(".svg") {"image/svg+xml"} else {"text/html; charset=utf-8"};
        writeln!(code,"({name:?},{mime:?},include_bytes!(concat!(env!(\"OUT_DIR\"),\"/approved-assets/{i}\"))),").unwrap();
    }
    code.push_str("];\n");
    let version = format!("{{\"version\":1,\"cssRevision\":\"{:x}\",\"jsRevision\":\"{:x}\"}}",css_hash.finalize(),js_hash.finalize());
    writeln!(code,"const ASSET_VERSION: &str = {version:?};").unwrap();
    fs::write(out.join("approved_assets.rs"),code).unwrap();
}
fn plain_file(root:&Path,path:&Path)->bool {
    // Build input is an explicitly selected trusted build output. No runtime
    // authority is derived from this check; symlinked members are not packaged.
    fs::symlink_metadata(path).map(|m|m.is_file()&&!m.file_type().is_symlink()).unwrap_or(false)
        && path.canonicalize().ok().as_deref()==Some(path)
        && path.starts_with(root)
}
