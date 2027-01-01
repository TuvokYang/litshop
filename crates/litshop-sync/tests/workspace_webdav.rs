//! Actual loopback HTTP WebDAV fixture, no external service or credentials.
use litshop_sync::workspace_webdav::*;
use litshop_sync::{DavClient, MIN_CHUNK_SIZE};
use std::collections::BTreeMap;
use std::fs;
use uuid::Uuid;
#[path = "support/webdav.rs"]
mod fixture;
use fixture::Server;

fn prepare(id: Uuid, files: &[(&str, Vec<u8>)], chunk_size: usize) -> PreparedWorkspaceSnapshot {
    let selected: BTreeMap<_, _> = files.iter().map(|(p, b)| (*p, b.clone())).collect();
    PreparedWorkspaceSnapshot::prepare(
        id,
        selected.keys().map(|p| p.to_string()).collect(),
        vec!["empty".into()],
        chunk_size,
        |p| Ok(selected[p].clone()),
    )
    .unwrap()
}
fn verify_restored(client: &DavClient, pin: &WorkspaceSnapshotRef, files: &[(&str, Vec<u8>)]) {
    let r = client.stage_workspace_restore(pin, true).unwrap();
    assert_eq!(r.snapshot(), pin);
    let path = r.retain(true).unwrap();
    assert!(path.join("empty").is_dir());
    assert!(path.join("tmp").is_dir());
    assert!(fs::read_dir(path.join("tmp")).unwrap().next().is_none());
    for (p, b) in files {
        assert_eq!(&fs::read(path.join(p)).unwrap(), b);
    }
    fs::remove_dir_all(path).unwrap(); // only this test's private staged copy
}
#[test]
fn exact_snapshot_incremental_restart_and_old_revision_recovery() {
    let server = Server::start();
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let id = Uuid::new_v4();
    assert_eq!(DEFAULT_WORKSPACE_CHUNK_SIZE, 64 * 1024 * 1024);
    let mut big = vec![42; MIN_CHUNK_SIZE];
    big.extend_from_slice(b"old");
    let first = vec![
        ("code/程序.rs", big.clone()),
        ("notes.txt", b"old result".to_vec()),
        ("zero", vec![]),
    ];
    let snapshot = prepare(id, &first, MIN_CHUNK_SIZE);
    assert!(c
        .publish_workspace_snapshot(&snapshot, None, false)
        .is_err());
    assert!(server.state.lock().unwrap().files.is_empty());
    assert_eq!(c.workspace_snapshot_head(id).unwrap(), None);
    let a = c.publish_workspace_snapshot(&snapshot, None, true).unwrap();
    assert_eq!(a.new_chunks, 3);
    assert_eq!(a.reused_chunks, 0);
    assert_eq!(
        c.workspace_snapshot_head(id).unwrap(),
        Some(a.snapshot.clone())
    );
    let initial_manifest = c.workspace_snapshot_manifest(&a.snapshot).unwrap();
    assert_eq!(initial_manifest.directories, vec!["code", "empty"]);
    let mut revised = big;
    *revised.last_mut().unwrap() = b'!';
    let second = vec![
        ("code/程序.rs", revised),
        ("notes.txt", b"new result".to_vec()),
    ];
    let snapshot_b = prepare(id, &second, MIN_CHUNK_SIZE);
    let b = c
        .publish_workspace_snapshot(&snapshot_b, Some(&a.snapshot), true)
        .unwrap();
    assert_eq!(b.new_chunks, 2);
    assert_eq!(b.reused_chunks, 1);
    let latest = c.workspace_snapshot_manifest(&b.snapshot).unwrap();
    assert_eq!(latest.parent, Some(a.snapshot.clone()));
    assert_eq!(
        latest.files[0].chunks[0].revision_id,
        a.snapshot.revision_id
    );
    assert_eq!(
        latest.files[0].chunks[1].revision_id,
        b.snapshot.revision_id
    );
    let committed = c
        .publish_workspace_snapshot(&snapshot_b, Some(&a.snapshot), true)
        .unwrap();
    assert!(committed.already_published);
    assert_eq!(committed.snapshot, b.snapshot);
    let stale = prepare(id, &first, MIN_CHUNK_SIZE);
    assert!(c
        .publish_workspace_snapshot(&stale, Some(&a.snapshot), true)
        .is_err());
    assert!(c.publish_workspace_snapshot(&stale, None, true).is_err());
    drop(c);
    let new_device = DavClient::new(&server.addr, None, None).unwrap();
    assert_eq!(
        new_device.workspace_snapshot_head(id).unwrap(),
        Some(b.snapshot.clone())
    );
    assert!(new_device
        .stage_workspace_restore(&b.snapshot, false)
        .is_err());
    verify_restored(&new_device, &b.snapshot, &second);
    verify_restored(&new_device, &a.snapshot, &first);
    let state = server.state.lock().unwrap();
    assert_eq!(state.successful_conditional_commits, 2);
    assert!(state
        .files
        .keys()
        .all(|p| p.starts_with("/litshop-workspaces-v1/")));
    assert!(state.locks.is_empty());
    assert!(state
        .delete_paths
        .iter()
        .all(|p| p.starts_with("/lit-sync-capability-probes/")));
}

#[test]
fn interrupted_head_retry_retains_previous_and_lost_ack_is_confirmed() {
    let server = Server::start();
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let id = Uuid::new_v4();
    let first = prepare(id, &[("main.rs", b"old".to_vec())], MIN_CHUNK_SIZE);
    let a = c.publish_workspace_snapshot(&first, None, true).unwrap();
    let second = prepare(id, &[("main.rs", b"new".to_vec())], MIN_CHUNK_SIZE);
    server
        .state
        .lock()
        .unwrap()
        .drop_workspace_head_before_commit = true;
    assert!(c
        .publish_workspace_snapshot(&second, Some(&a.snapshot), true)
        .is_err());
    assert_eq!(
        c.workspace_snapshot_head(id).unwrap(),
        Some(a.snapshot.clone())
    );
    let candidate = second.review().revision_id;
    {
        let mut s = server.state.lock().unwrap();
        assert!(s
            .files
            .keys()
            .any(|p| p.contains(&candidate.to_string()) && p.ends_with("/manifest.json")));
        s.drop_workspace_head_before_commit = false;
        s.drop_workspace_head_after_commit = true;
    }
    let b = c
        .publish_workspace_snapshot(&second, Some(&a.snapshot), true)
        .unwrap();
    assert_eq!(b.snapshot.revision_id, candidate);
    assert_eq!(
        c.workspace_snapshot_head(id).unwrap(),
        Some(b.snapshot.clone())
    );
    verify_restored(&c, &a.snapshot, &[("main.rs", b"old".to_vec())]);
    verify_restored(&c, &b.snapshot, &[("main.rs", b"new".to_vec())]);
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        2
    );
}
#[test]
fn conditional_head_race_preserves_candidate_and_rejects_stale_validator() {
    let server = Server::start();
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let id = Uuid::new_v4();
    let first = prepare(id, &[("data.csv", b"a".to_vec())], MIN_CHUNK_SIZE);
    let a = c.publish_workspace_snapshot(&first, None, true).unwrap();
    let second = prepare(id, &[("data.csv", b"b".to_vec())], MIN_CHUNK_SIZE);
    let head_path = format!("/litshop-workspaces-v1/{id}/HEAD.json");
    let chunk = &second.review().files[0].chunks[0];
    let trigger = format!(
        "/litshop-workspaces-v1/{id}/revisions/{}/chunks/{}",
        second.review().revision_id,
        chunk.sha256
    );
    {
        let mut s = server.state.lock().unwrap();
        let current = s.files.get(&head_path).unwrap().0.clone();
        // HEAD changes during candidate readback, even though payload matches
        // the old revision. Strong validator change must fence publication.
        s.replace_head_on_get = Some((
            trigger,
            head_path.clone(),
            (current, "\"other-validator\"".into()),
        ));
    }
    let error = c
        .publish_workspace_snapshot(&second, Some(&a.snapshot), true)
        .unwrap_err();
    assert!(error.to_string().contains("conflict"), "{error:#}");
    assert_eq!(
        c.workspace_snapshot_head(id).unwrap(),
        Some(a.snapshot.clone())
    );
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        1
    );
    assert!(server.state.lock().unwrap().locks.is_empty());
}
#[test]
fn missing_or_corrupt_parent_and_cross_workspace_reference_are_fenced() {
    let server = Server::start();
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let id = Uuid::new_v4();
    let first = prepare(id, &[("result.txt", b"verified".to_vec())], MIN_CHUNK_SIZE);
    let a = c.publish_workspace_snapshot(&first, None, true).unwrap();
    let foreign = prepare(
        Uuid::new_v4(),
        &[("result.txt", b"verified".to_vec())],
        MIN_CHUNK_SIZE,
    );
    assert!(c
        .publish_workspace_snapshot(&foreign, Some(&a.snapshot), true)
        .is_err());
    let foreign_result = c.publish_workspace_snapshot(&foreign, None, true).unwrap();
    assert_eq!(foreign_result.reused_chunks, 0);
    let chunk = &first.review().files[0].chunks[0];
    let path = format!(
        "/litshop-workspaces-v1/{id}/revisions/{}/chunks/{}",
        chunk.revision_id, chunk.sha256
    );
    server.state.lock().unwrap().files.get_mut(&path).unwrap().0[0] ^= 1;
    assert!(c.stage_workspace_restore(&a.snapshot, true).is_err());
    let next = prepare(id, &[("result.txt", b"new".to_vec())], MIN_CHUNK_SIZE);
    assert!(c
        .publish_workspace_snapshot(&next, Some(&a.snapshot), true)
        .is_err());
    assert_eq!(c.workspace_snapshot_head(id).unwrap(), Some(a.snapshot));
    verify_restored(
        &c,
        &foreign_result.snapshot,
        &[("result.txt", b"verified".to_vec())],
    );
}
#[test]
fn proxy_limit_no_publish_then_explicit_smaller_chunk_and_unsafe_server_fails_closed() {
    let server = Server::start();
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let id = Uuid::new_v4();
    let files = [("data/file.bin", vec![13; 11 * 1024 * 1024])];
    let too_big = prepare(id, &files, DEFAULT_WORKSPACE_CHUNK_SIZE);
    assert!(c.publish_workspace_snapshot(&too_big, None, true).is_err());
    assert!(c.workspace_snapshot_head(id).unwrap().is_none());
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        0
    );
    let smaller = prepare(id, &files, MIN_CHUNK_SIZE);
    let done = c.publish_workspace_snapshot(&smaller, None, true).unwrap();
    assert_eq!(done.new_chunks, 2);
    verify_restored(&c, &done.snapshot, &files);
    let bad_server = Server::start();
    bad_server.state.lock().unwrap().ignore_probe_conditions = true;
    let bad = DavClient::new(&bad_server.addr, None, None).unwrap();
    assert!(bad
        .publish_workspace_snapshot(&smaller, None, true)
        .is_err());
    assert!(bad_server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .all(|p| !p.starts_with("/litshop-workspaces-v1/")));
}
#[test]
fn path_policy_and_collision_reject_before_reading_any_file() {
    for name in [
        "../outside",
        "C:/file",
        "x\\y",
        "CON.txt",
        ".env",
        "cache/page",
        "data/db.sqlite",
        "private.pem",
        "x/.litshop-workspace/lock",
        "NUL",
        "secret/credentials",
        "x/ＣＯＮ",
        "ｘ／ｙ",
    ] {
        assert!(validate_workspace_snapshot_path(name).is_err(), "{name}");
    }
    assert!(validate_workspace_snapshot_path("结果/data.csv").is_ok());
    for names in [
        vec!["data/A".into(), "data/a".into()],
        vec!["data/Å".into(), "data/A\u{030a}".into()],
        vec!["x".into(), "x/y".into()],
        vec!["a".into(), "a".into()],
    ] {
        assert!(PreparedWorkspaceSnapshot::prepare(
            Uuid::new_v4(),
            names,
            vec![],
            MIN_CHUNK_SIZE,
            |_| panic!("invalid selection read")
        )
        .is_err());
    }
}


#[test]
fn legacy_v1_root_tmp_is_verified_not_restored_and_nested_tmp_survives(){
    use sha2::{Digest,Sha256};
    let server=Server::start();
    let client=DavClient::new(&server.addr,None,None).unwrap();
    let id=Uuid::new_v4();
    assert!(validate_workspace_snapshot_path("tmp/cache.bin").is_err());
    assert!(validate_workspace_snapshot_path("TMP/cache.bin").is_err());
    assert!(validate_workspace_snapshot_path("results/tmp/final.txt").is_ok());
    assert!(PreparedWorkspaceSnapshot::prepare(id,vec!["tmp/secret.bin".into()],vec![],MIN_CHUNK_SIZE,
        |_|panic!("temporary file must be excluded before reading")).is_err());
    let prepared=prepare(id,&[("cache.bin",b"old temporary data".to_vec()),
        ("results/tmp/final.txt",b"actual result".to_vec())],MIN_CHUNK_SIZE);
    let published=client.publish_workspace_snapshot(&prepared,None,true).unwrap();
    let mut old=client.workspace_snapshot_manifest(&published.snapshot).unwrap();
    old.files.iter_mut().find(|f|f.relative_path=="cache.bin").unwrap().relative_path="tmp/cache.bin".into();
    old.files.sort_by(|a,b|a.relative_path.cmp(&b.relative_path));
    old.directories.push("tmp".into());old.directories.sort();
    // Fixture only: the old release could publish this valid V1 manifest.
    old.validate().unwrap();
    let bytes=serde_json::to_vec(&old).unwrap();
    let mut pin=published.snapshot;
    pin.manifest_sha256=format!("{:x}",Sha256::digest(&bytes));
    let manifest_path=format!("/litshop-workspaces-v1/{id}/revisions/{}/manifest.json",pin.revision_id);
    server.state.lock().unwrap().files.insert(manifest_path,(bytes,r#""old-v1""#.into()));
    let restored=client.stage_workspace_restore(&pin,true).unwrap().retain(true).unwrap();
    assert!(restored.join("tmp").is_dir());
    assert!(fs::read_dir(restored.join("tmp")).unwrap().next().is_none());
    assert_eq!(fs::read(restored.join("results/tmp/final.txt")).unwrap(),b"actual result");
    fs::remove_dir_all(restored).unwrap(); // only fixture's retained staging
    let chunk=&old.files.iter().find(|f|f.relative_path=="tmp/cache.bin").unwrap().chunks[0];
    let path=format!("/litshop-workspaces-v1/{id}/revisions/{}/chunks/{}",chunk.revision_id,chunk.sha256);
    server.state.lock().unwrap().files.get_mut(&path).unwrap().0[0]^=1;
    assert!(client.stage_workspace_restore(&pin,true).is_err(),"ignored tmp bytes must still pass original digest checks");
}


#[test]
fn formal_dependency_directories_preserve_regular_members_lockfiles_and_empty_dirs(){
    let server=Server::start();
    let c=DavClient::new(&server.addr,None,None).unwrap();
    let id=Uuid::new_v4();
    let contents:BTreeMap<String,Vec<u8>>=BTreeMap::from([
        (".venv/pyvenv.cfg".into(),b"version = 3.13".to_vec()),
        (".venv/lib/python/site-packages/token.py".into(),b"def parse(): pass".to_vec()),
        ("project/node_modules/.bin/tool.cmd".into(),b"command fixture".to_vec()),
        ("project/node_modules/.pnpm/pkg@1/node_modules/pkg/index.js".into(),b"export const f=1".to_vec()),
        ("project/node_modules/.package-lock.json".into(),b"{}".to_vec()),
        ("uv.lock".into(),b"locked".to_vec()),
        ("results/tmp/final.txt".into(),b"keep".to_vec()),
    ]);
    for path in contents.keys(){assert!(validate_workspace_snapshot_path(path).is_ok(),"{path}");}
    for path in ["tmp/file",".venv/.env","project/node_modules/.ssh/key","node_modules/pkg/key.pem",
        ".venv/.litshop-workspace/transaction"]{assert!(validate_workspace_snapshot_path(path).is_err());}
    let snap=PreparedWorkspaceSnapshot::prepare(id,contents.keys().cloned().collect(),
        vec![".venv/empty".into(),"project/node_modules/pkg/empty".into()],MIN_CHUNK_SIZE,
        |p|Ok(contents[p].clone())).unwrap();
    let published=c.publish_workspace_snapshot(&snap,None,true).unwrap();
    let out=c.stage_workspace_restore(&published.snapshot,true).unwrap().retain(true).unwrap();
    for(path,data)in &contents{assert_eq!(&fs::read(out.join(path)).unwrap(),data);}
    assert!(out.join(".venv/empty").is_dir());
    assert!(out.join("project/node_modules/pkg/empty").is_dir());
    assert!(fs::read_dir(out.join("tmp")).unwrap().next().is_none());
    fs::remove_dir_all(out).unwrap();
}


#[test]
fn internal_dependency_link_is_portable_external_and_missing_targets_remain_records(){
    let server=Server::start();
    let client=DavClient::new(&server.addr,None,None).unwrap();
    let id=Uuid::new_v4();
    assert_eq!(internal_dependency_target("node_modules/.bin/tool","../pkg/bin.js").as_deref(),Some("node_modules/pkg/bin.js"));
    for target in ["/home/private/tool","../../../../host","../.ssh/id_rsa","foo/../pkg","C:\\outside"]{
        assert!(internal_dependency_target("node_modules/.bin/tool",target).is_none());
    }
    let links=vec![
        WorkspaceDependencyLink::internal("node_modules/.bin/tool".into(),"node_modules/pkg/bin.js".into()),
        WorkspaceDependencyLink::unresolved(".venv/bin/python".into(),DependencyLinkIssue::OutsideOrUnavailable),
        WorkspaceDependencyLink::internal("node_modules/.bin/another".into(),"unselected/file.js".into()),
    ];
    let prepared=PreparedWorkspaceSnapshot::prepare_with_dependency_links(id,
        vec!["node_modules/pkg/bin.js".into(),".venv/pyvenv.cfg".into()],vec![],links,MIN_CHUNK_SIZE,
        |_|Ok(b"dependency file bytes".to_vec())).unwrap();
    assert_eq!(prepared.review().dependency_links.len(),3);
    assert!(prepared.review().dependency_links.iter().any(|l|l.issue==Some(DependencyLinkIssue::TargetNotIncluded)));
    let publication=client.publish_workspace_snapshot(&prepared,None,true).unwrap();
    let stage=client.stage_workspace_restore(&publication.snapshot,true).unwrap();
    #[cfg(unix)] assert_eq!(stage.unresolved_links().len(),2);
    #[cfg(not(unix))] assert_eq!(stage.unresolved_links().len(),3);
    let out=stage.retain(true).unwrap();
    #[cfg(unix)]{
        assert_eq!(fs::read_link(out.join("node_modules/.bin/tool")).unwrap(),std::path::PathBuf::from("../pkg/bin.js"));
        assert_eq!(fs::read(out.join("node_modules/pkg/bin.js")).unwrap(),b"dependency file bytes");
    }
    assert!(fs::symlink_metadata(out.join(".venv/bin/python")).is_err());
    let report:serde_json::Value=serde_json::from_slice(&fs::read(out.join(".litshop-dependency-links.json")).unwrap()).unwrap();
    assert_eq!(report["links"].as_array().unwrap().len(),3);
    fs::remove_dir_all(out).unwrap();
}
