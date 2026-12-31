//! Actual previously executed controlled ACP Coordinator fixture, not
//! reconstructed model text. Explicit paths point to isolated test data only.
use anyhow::{ensure,Context,Result};
use litshop_rpc::{client::{Client,SpawnOptions},*};
use std::{fs,path::PathBuf};

#[test]
#[ignore="requires the actual controlled native Coordinator fixture and its isolated device archive"]
fn actual_coordinator_history_exact_visible_turns_read_only()->Result<()>{
    let root=PathBuf::from(std::env::var_os("LITSHOP_TEST_COORDINATOR_FIXTURE").context("Explicit synthetic fixture required")?);
    let archive=PathBuf::from(std::env::var_os("LITSHOP_TEST_COORDINATOR_ARCHIVE").context("Explicit reviewed synthetic archive required")?);
    ensure!(root.is_absolute()&&root.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.starts_with("litshop-coordinator-fixture-"))
        &&archive.is_absolute(),"Test fixture paths required");
    let marker:serde_json::Value=serde_json::from_slice(&fs::read(root.join(".litshop-preview.json"))?)?;
    ensure!(marker["purpose"]=="litshop-dev-preview","Synthetic preview marker required");
    let fixture:serde_json::Value=serde_json::from_slice(&fs::read(root.join("fixture.json"))?)?;
    ensure!(fixture["syntheticTestOnly"]==true&&fixture["actualLocalAcp"]==true,"Actual controlled ACP receipt required");
    let project=fixture["projectId"].as_str().context("Project receipt")?.to_owned();
    let generation=fixture["projectGeneration"].as_u64().context("Generation receipt")?;
    let conversation=fixture["mainConversationId"].as_str().context("Conversation receipt")?.to_owned();
    let options=||{let mut opts=SpawnOptions::new(PathBuf::from(env!("CARGO_BIN_EXE_litshopd")),root.join("library"),"actual-main-history-fixture");
        opts.research_base=Some(root.join("studies"));opts};
    // Ordinary root authorization alone is not transcript authority.
    let ordinary=Client::connect(options())?;
    assert!(!ordinary.capabilities().research_coordinator_history);
    drop(ordinary);
    let mut c=Client::connect_with_progress_archive(options(),archive)?;
    assert!(c.capabilities().research_coordinator_history);
    let scope=c.open_research_progress(project,generation)?.scope.context("Progress view")?;
    let m=c.read_coordinator_progress(scope.clone(),CoordinatorPageKind::Checklist,0,32)?.main.context("Canonical Coordinator")?;
    assert_eq!(m.conversation_id,conversation);
    assert!(c.read_coordinator_history(scope.clone(),uuid::Uuid::new_v4().to_string(),m.revision,None,1).is_err());
    // Single-row page forces all four messages across the actual RPC cursor.
    let mut cursor=None;let mut chunks=vec![];
    loop{
        let page=c.read_coordinator_history(scope.clone(),conversation.clone(),m.revision,cursor.take(),1)?;
        assert_eq!(page.availability,ResearchArchiveAvailability::Available as i32);
        assert_eq!(page.total_turns,2);assert_eq!(page.chunks.len(),1);
        chunks.extend(page.chunks);
        cursor=page.next;
        if cursor.is_none(){break;}
        ensure!(chunks.len()<6,"Unexpected continuation cycle");
    }
    assert_eq!(chunks.iter().map(|c|c.text.as_str()).collect::<Vec<_>>(),vec!["Direct question","Direct answer without child","Organize research","Child pending independent review"]);
    assert_eq!(chunks.iter().map(|c|c.origin).collect::<Vec<_>>(),vec![1,2,1,2]);
    assert_eq!(chunks.iter().map(|c|c.turn_index).collect::<Vec<_>>(),vec![0,0,1,1]);
    assert!(chunks.iter().all(|c|c.project_generation==generation&&c.message_complete&&c.byte_offset==0&&!c.source_truncated));
    assert!(chunks[0].telemetry.is_none()&&chunks[2].telemetry.is_none());
    assert!(chunks[1].telemetry.as_ref().is_some_and(|t|t.statistics.is_some())&&chunks[3].telemetry.as_ref().is_some_and(|t|t.statistics.is_some()));
    assert_ne!(chunks[1].telemetry.as_ref().unwrap().receipt_id,chunks[3].telemetry.as_ref().unwrap().receipt_id);
    // Old issued cursor cannot skip the active cursor or cross views.
    assert!(c.read_coordinator_history(scope.clone(),conversation.clone(),m.revision,Some(CoordinatorHistoryCursor{turn_index:1,origin:1,byte_offset:0}),1).is_err());
    c.release_research_progress(scope.clone())?;
    assert!(c.read_coordinator_history(scope,conversation,m.revision,None,1).is_err());
    Ok(())
}
