//! Actual local daemon, real native Core units. No provider, credentials,
//! network, agent or writable RPC capability.
use anyhow::Result;
use litshop_core::{Library,LibraryReader,Metadata};
use litshop_rpc::{native_read::{DesktopReadSource,NativeApplicationReadPort,NativeDesktopReadBridge},client::{Client,SpawnOptions},*};
use std::path::PathBuf;
fn daemon()->PathBuf{env!("CARGO_BIN_EXE_litshopd").into()}

#[test]
fn native_desktop_batch_preserves_exact_metadata_order_and_rejects_stale_scope()->Result<()>{
    let fixture=tempfile::tempdir()?;
    let root=fixture.path().join("library");
    let mut writer=Library::open(&root)?;
    let mut expected=Vec::new();
    // 100 real indexed units; long metadata also forces the explicit
    // representation-size subdivision without truncating the actual cells.
    for i in 0..100{
        let id=writer.create(&format!("Desktop cell {i:03}"))?;
        writer.set_metadata(&id,Metadata{
            creators:vec![format!("作者 {i}"),"Other creator".into()],date:Some("2026-12".into()),
            publication:Some(format!("{} {i}","P".repeat(5600))),item_type:Some("article-journal".into()),
            abstract_text:Some("PRIVATE_ABSTRACT_MARKER".into()),..Default::default()
        })?;
        if i==0{
            let attachment=fixture.path().join("sample.txt");
            std::fs::write(&attachment,b"PRIVATE_ATTACHMENT_CONTENT")?;
            writer.add_attachment(&id,&attachment)?;
            writer.add_note(&id,"PRIVATE_NOTE_BODY")?;
        }
        expected.push((id.clone(),writer.load(&id)?.revision));
    }
    expected.reverse();
    let native=LibraryReader::open(&root)?.load_many_exact(&expected,None,None)?;
    // Keep the real Library writer open just like GPUI. The daemon may
    // independently read; it must never acquire metadata mutation authority.
    let bridge=NativeDesktopReadBridge::reviewed(daemon(),root.clone())?;
    let first=bridge.read_cells(expected.clone())?;
    assert_eq!(first.source,DesktopReadSource::ApplicationRpc);
    assert_eq!(first.rows.len(),100);
    for (row,m) in first.rows.iter().zip(&native){
        let identity=row.identity.as_ref().unwrap();
        assert_eq!((&identity.id,identity.revision),(&m.id,m.revision));
        assert_eq!(row.creator,m.metadata.creators[0]);
        assert_eq!(row.year,"2026");
        assert_eq!(row.publication,m.metadata.publication.as_ref().unwrap().as_str());
        assert_eq!(row.item_type,m.metadata.item_type.as_ref().unwrap().as_str());
        assert_eq!(row.attachments as usize,m.attachments.len());
        assert_eq!(row.notes as usize,m.notes.len());
    }
    let printed=format!("{:?}",first.rows);
    assert!(!printed.contains("PRIVATE_")&&!printed.contains("sample.txt"));
    assert_eq!(bridge.read_cells(expected[..5].to_vec())?.rows,first.rows[..5]);
    assert!(bridge.read_cells(vec![])?.rows.is_empty());
    assert!(bridge.read_cells(vec![expected[0].clone(),expected[0].clone()]).is_err());
    let old=expected[0].clone();
    let mut changed=writer.load(&old.0)?.metadata;
    changed.creators=vec!["Current creator".into()];
    writer.set_metadata(&old.0,changed)?;
    assert!(bridge.read_cells(vec![old.clone()]).is_err());
    let new=(old.0.clone(),writer.load(&old.0)?.revision);
    let current=bridge.read_cells(vec![new.clone()])?;
    assert_eq!(current.source,DesktopReadSource::ApplicationRpc);
    assert_eq!(current.rows[0].creator,"Current creator");
    let other_root=fixture.path().join("other-library");
    let mut outside=Library::open(other_root)?;
    let other=outside.create("Unrelated")?;
    assert!(bridge.read_cells(vec![(other.clone(),outside.load(&other)?.revision)]).is_err());
    // Invalid scope/revision never goes through a direct fallback.
    writer.delete(&new.0)?;
    assert!(bridge.read_cells(vec![(new.0.clone(),writer.load(&new.0)?.revision)]).is_err());
    Ok(())
}
#[test]
fn typed_native_facade_and_server_admission_have_no_write_or_cross_root_grants()->Result<()>{
    let t=tempfile::tempdir()?;
    let root=t.path().join("library");
    let mut writer=Library::open(&root)?;
    let a=writer.create("Alpha read evidence")?;
    let b=writer.create("Beta read evidence")?;
    let revision=writer.load(&a)?.revision;
    let mut port=NativeApplicationReadPort::connect(daemon(),root.clone())?;
    assert!(port.supports_desktop_cells());
    let first=port.list(ListItems{after:None,limit:1})?;
    assert_eq!(first.items[0].id,a);
    assert_eq!(port.list(ListItems{after:first.next,limit:1})?.items[0].id,b);
    assert_eq!(port.search_metadata(SearchItems{query:"Beta".into(),after:None,limit:4})?.items[0].id,b);
    let detail=port.detail(GetItem{id:a.clone()})?;
    assert!(detail.editable.is_none()&&detail.manifest_sha256.is_empty());
    let mut raw=Client::connect_with_host(SpawnOptions::new(daemon(),root,"native-read-test"),Box::new(NoHost))?;
    assert_eq!(raw.capabilities().desktop_cell_max_batch,100);
    assert!(!raw.capabilities().mutation&&!raw.capabilities().agent_runtime_bridge&&!raw.capabilities().workspace_bridge);
    assert!(raw.read_desktop_cells(&[("../invalid".into(),1)]).is_err());
    assert!(raw.read_desktop_cells(&[(a.clone(),revision),(a.clone(),revision)]).is_err());
    assert!(raw.read_desktop_cells(&[(a.clone(),revision+1)]).is_err());
    let rows=raw.read_desktop_cells(&[(a,revision)])?;
    assert_eq!(rows.len(),1);
    Ok(())
}
