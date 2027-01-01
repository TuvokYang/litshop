// Real private stdio daemon, backing library and on-disk .research round trip.
use litshop_rpc::{client::{Client,SpawnOptions},ResearchArchiveOperation as Op,ResearchArchiveState as State,StartResearchArchive,ResearchArchiveStatus};
use litshop_research::study_project::StudyProject;
use std::{path::{Path,PathBuf},time::{Duration,Instant}};
fn client(library:&Path,studies:&Path,archive:&Path,history:&Path)->anyhow::Result<Client>{
    let mut options=SpawnOptions::new(PathBuf::from(env!("CARGO_BIN_EXE_litshopd")),library.to_owned(),"archive fixture");
    options.research_base=Some(studies.to_owned());
    Client::connect_with_research_archive(options,archive.to_owned(),history.to_owned())
}
fn operation(op:Op,filename:&str,project:&str,digest:&str)->StartResearchArchive{
    StartResearchArchive{operation:op as i32,filename:filename.into(),project_id:project.into(),reviewed_sha256:digest.into(),..Default::default()}
}
fn finish(c:&mut Client,mut s:ResearchArchiveStatus)->anyhow::Result<ResearchArchiveStatus>{
    let until=Instant::now()+Duration::from_secs(30);
    while s.state==State::Running as i32{
        anyhow::ensure!(Instant::now()<until,"archive worker did not finish");
        std::thread::sleep(Duration::from_millis(20));s=c.poll_research_archive(s.job_id,false)?;
    }
    Ok(s)
}
#[test]
fn actual_archive_owner_round_trip_and_conflict() -> anyhow::Result<()> {
    let td=tempfile::tempdir_in(std::env::current_dir()?)?;
    let lib=td.path().join("library");
    let studies=td.path().join("studies");
    let archives=td.path().join("archives");
    let source_history=td.path().join("source-device");let target_history=td.path().join("target-device");
    std::fs::create_dir(&source_history)?;std::fs::create_dir(&target_history)?;
    std::fs::create_dir(&studies)?;std::fs::create_dir(&archives)?;
    drop(litshop_core::Library::open(&lib)?);
    let project=StudyProject::create(&studies,&lib,"Fixture study","preserved evidence")?;
    let id=project.snapshot()?.id.to_string();
    std::fs::write(project.root().join("workspace").join("result.txt"),b"exact archive data")?;
    use litshop_research::agent_chat_catalog::{ChatCatalog,ChatProject,ChatBody};
    let snapshot=project.snapshot()?;
    let chat_id=ChatCatalog::new_id();
    let source_root=project.root().to_owned();
    {
        let mut catalog=ChatCatalog::open(&source_history.join("research-chats.sqlite3"))?;
        catalog.insert(&chat_id,&ChatProject{id:id.clone(),root:source_root,generation:snapshot.generation},&ChatBody{
            title:"Bound history".into(),messages:vec![(true,"Reviewed source evidence".into()),(false,"Exact archived answer".into())],..Default::default()
        })?;
    }
    drop(project);
    assert!(client(&lib,&studies,&archives,&lib).is_err(),"history root must be separate from library");
    let mut c=client(&lib,&studies,&archives,&source_history)?;
    assert!(c.capabilities().research_archive_owner);
    assert!(c.start_research_archive(operation(Op::Export,"../bad.research",&id,"")).is_err());
    assert!(c.start_research_archive(operation(Op::Restore,"good.research","","bad")).is_err());
    let s=c.start_research_archive(operation(Op::Export,"good.research",&id,""))?;
    let s=finish(&mut c,s)?;
    assert_eq!(s.state,State::Succeeded as i32,"{}",s.error);
    assert!(archives.join("good.research").is_file());
    let digest=s.review.unwrap().sha256;
    let s=c.start_research_archive(operation(Op::Review,"good.research","",""))?;
    let s=finish(&mut c,s)?;
    assert_eq!(s.state,State::Succeeded as i32,"{}",s.error);
    assert_eq!(s.review.unwrap().sha256,digest);
    let s=c.start_research_archive(operation(Op::Restore,"good.research","",&digest))?;
    let s=finish(&mut c,s)?;
    assert_eq!(s.state,State::Failed as i32,"existing project must not be overwritten");
    assert_eq!(std::fs::read(studies.join(&id).join("workspace/result.txt"))?,b"exact archive data");
    drop(c);
    let other_lib=td.path().join("other-library");
    let other_studies=td.path().join("other-studies");std::fs::create_dir(&other_studies)?;
    drop(litshop_core::Library::open(&other_lib)?);
    let mut c=client(&other_lib,&other_studies,&archives,&target_history)?;
    assert!(c.start_research_archive(operation(Op::Restore,"good.research","",&digest)).is_err(),"restore needs exact prior review");
    let s=c.start_research_archive(operation(Op::Review,"good.research","",""))?;
    let s=finish(&mut c,s)?;assert_eq!(s.state,State::Succeeded as i32,"{}",s.error);
    let s=c.start_research_archive(operation(Op::Restore,"good.research","",&digest))?;
    let s=finish(&mut c,s)?;assert_eq!(s.state,State::Succeeded as i32,"{}",s.error);
    assert_eq!(s.restored_project_id,id);
    assert_eq!(std::fs::read(other_studies.join(&id).join("workspace/result.txt"))?,b"exact archive data");
    let catalog=ChatCatalog::open(&target_history.join("research-chats.sqlite3"))?;
    let chat=catalog.get(&chat_id)?.expect("archived chat restored into explicit target device");
    assert!(chat.readonly);
    assert_eq!(chat.project.as_ref().unwrap().root,other_studies.join(&id));
    assert_eq!(chat.body.messages[1].1,"Exact archived answer");
    Ok(())
}
