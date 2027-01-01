//! Explicit development-only fixture from real Core, StudyProject,
//! StudyStore, lifecycle lease and daemon RPC. No model session, fake
//! Coordinator, provider tool, A2A message or direct journal insertion.
use anyhow::{Context,Result,ensure};
use litshop_research::{
    lifecycle_tools::{LifecycleBinding,LifecycleLease},
    study_project::{LiteratureSnapshot,StudyProject},
    study_scheduler::{StudyStore,TaskSpec,TaskStatus,TodoStatus},
};
use litshop_rpc::{client::{Client,SpawnOptions},*};
use serde_json::json;
use std::{collections::{BTreeMap,BTreeSet},fs,path::{Path,PathBuf},thread,time::{Duration,Instant}};

fn task(store:&mut StudyStore,title:&str,dependencies:Vec<String>)->Result<String>{
    store.add_task(TaskSpec{prompt_config:None, title:title.into(),prompt:"Synthetic local scheduler fixture; no model request.".into(),dependencies,parent_id:None})
}
fn rev(store:&StudyStore,id:&str)->Result<u64>{
    Ok(store.snapshot()?.tasks.into_iter().find(|t|t.id==id).context("Actual fixture task")?.revision)
}
fn todo(store:&mut StudyStore,id:&str,title:&str)->Result<String>{
    let schedule=store.snapshot()?.revision;let revision=rev(store,id)?;
    store.add_todo(schedule,id,revision,None,title,&||true)
}
fn transition(store:&mut StudyStore,id:&str,run:&str,item:&str,status:TodoStatus)->Result<()>{
    let snap=store.dashboard()?;
    let item_rev=snap.todos.iter().find(|t|t.id==item).context("Actual checklist row")?.revision;
    let task_rev=rev(store,id)?;
    store.set_todo_status(snap.schedule.revision,id,task_rev,Some(run.into()),item,item_rev,status,"Controlled local fixture checkpoint",&||true)
}
fn begin(store:&mut StudyStore,project:&str,id:&str)->Result<(String,LifecycleLease)>{
    let revision=rev(store,id)?;
    let run=store.claim_ready(1,&BTreeMap::from([(id.to_owned(),revision)]))?.pop().context("Actual released task")?.run_id;
    // This is a local controlled scheduler attempt, not an ACP process.
    // No fake AttemptAgentReceipt or arbitrary role is asserted.
    store.mark_running(id,&run)?;
    let lease=LifecycleLease::new(LifecycleBinding{project:Some(project.into()),task:Some(id.into()),conversation:run.clone(),attempt:run.clone()},
        &BTreeSet::from(["phase_report".into(),"complete".into()]),|_,_|Ok(None))?;
    lease.call("phase_report",&json!({"phase":"fixture check","report":"Actual local lifecycle checkpoint, no model."}),&||true)?;
    store.record_lifecycle(id,&run,&lease.snapshot()?)?;
    Ok((run,lease))
}
fn complete(store:&mut StudyStore,id:&str,run:&str,lease:&LifecycleLease,item:&str,deps:&[String])->Result<()>{
    transition(store,id,run,item,TodoStatus::Done)?;
    store.validate_completion_claim(id,run,&[(item.to_owned(),true)],&deps.iter().map(|d|(d.clone(),true)).collect::<Vec<_>>())?;
    lease.call("complete",&json!({"outcome":"completed","report":"Controlled local fixture completed.","checklist":[{"item":item,"done":true}],
        "dependencies":deps.iter().map(|id|json!({"id":id,"resolved":true})).collect::<Vec<_>>()}),&||true)?;
    store.record_lifecycle(id,run,&lease.snapshot()?)?;
    store.finish(id,run,TaskStatus::Succeeded,"Actual local fixture result")
}
fn marker(path:&Path)->Result<bool>{
    match fs::symlink_metadata(path){
        Ok(m)=>{ensure!(m.is_file()&&!m.file_type().is_symlink(),"Invalid fixture release marker");Ok(true)}
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e.into())
    }
}
#[test]
#[ignore="explicit local developer-only actual research fixture"]
fn provision_actual_research_progress_fixture()->Result<()>{
    let raw=PathBuf::from(std::env::var_os("LITSHOP_RPC_PROGRESS_FIXTURE").context("Set new absolute LITSHOP_RPC_PROGRESS_FIXTURE")?);
    ensure!(raw.is_absolute()&&raw.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.starts_with("litshop-rpc-progress-")),"Use a new explicit synthetic fixture path");
    // Atomically refuse any existing root, symlink, or user library.
    fs::create_dir(&raw)?;let root=raw.canonicalize()?;
    let library=root.join("library");let studies=root.join("studies");fs::create_dir(&studies)?;
    let mut lib=litshop_core::Library::open(&library)?;
    let alpha=lib.create("Alpha visible evidence")?;
    let beta=lib.create("Beta supporting evidence")?;
    lib.add_note(&alpha,"Synthetic local evidence note; no commercial model.")?;
    let project=StudyProject::create(&studies,&library,"Owner study","Actual local scheduler fixture")?;
    let mut p=project.snapshot()?;
    for id in [&alpha,&beta]{p=project.link(p.generation,LiteratureSnapshot::from_manifest(&lib.load(id)?)?)?;}
    drop(lib);
    let control=project.root().join("schedule");fs::create_dir(&control)?;
    let mut store=StudyStore::create(&control,"Local evidence workflow","Actual local scheduler fixture")?;
    let extract=task(&mut store,"提取证据",vec![])?;
    let verify=task(&mut store,"独立校验",vec![extract.clone()])?;
    let review=task(&mut store,"方法审查",vec![extract.clone()])?;
    let report=task(&mut store,"综合报告",vec![verify.clone(),review.clone()])?;
    let extract_todo=todo(&mut store,&extract,"读取两条合成文献")?;
    let verify_todo=todo(&mut store,&verify,"核验独立证据")?;
    let review_todo=todo(&mut store,&review,"核对限制")?;
    let report_todo=todo(&mut store,&report,"综合两个前置结果")?;
    let (run,lease)=begin(&mut store,&p.id,&extract)?;
    transition(&mut store,&extract,&run,&extract_todo,TodoStatus::Running)?;
    complete(&mut store,&extract,&run,&lease,&extract_todo,&[])?;
    let live=std::env::var_os("LITSHOP_RPC_PROGRESS_FIXTURE_LIVE").as_deref()==Some(std::ffi::OsStr::new("1"));
    let active=if live{Some(begin(&mut store,&p.id,&verify)?)}else{None};
    let mut opts=SpawnOptions::new(PathBuf::from(env!("CARGO_BIN_EXE_litshopd")),library.clone(),"actual-research-fixture");
    opts.research_base=Some(studies.clone());
    let mut client=Client::connect(opts)?;
    ensure!(client.capabilities().research_progress_events,"RPC75 absent on this daemon");
    let header=client.open_research_progress(p.id.clone(),p.generation)?;
    let scope=header.scope.context("Actual fixture scope")?;let baseline=scope.schedule_revision.context("Actual journal head")?;
    ensure!(header.total_tasks==4&&header.total_todos==4,"Actual fixture projection differs");
    let mut after=0;let mut actual=vec![];
    loop{
        let page=client.read_research_progress_events(scope.clone(),after,32)?;
        ensure!(!page.history_gap&&page.high_water_sequence==baseline,"Fixture journal gap");
        actual.extend(page.events);
        match page.next_after_sequence{Some(n)=>after=n,None=>break}
    }
    ensure!(actual.iter().any(|r|r.kind==ResearchProgressEventKind::Lifecycle as i32)&&actual.iter().any(|r|r.kind==ResearchProgressEventKind::TodoStatus as i32),"Real fixture journal sources absent");
    client.release_research_progress(scope)?;
    // The browser preview may inspect only this explicitly marked synthetic
    // root, after the real library/project/journal and daemon verification.
    fs::write(root.join("fixture.json"),serde_json::to_vec_pretty(&json!({"syntheticTestOnly":true,"actualSchedulerOnly":true,
        "projectId":p.id,"projectGeneration":p.generation,"scheduleHighWater":baseline,"liveLocalFixture":live,
        "taskIds":[extract,verify,review,report],"todoIds":[extract_todo,verify_todo,review_todo,report_todo],"journalEventCount":actual.len()}))?)?;
    fs::write(root.join(".litshop-preview.json"),br#"{"version":1,"purpose":"litshop-dev-preview"}"#)?;
    println!("ACTUAL DEV RESEARCH FIXTURE BASELINE {}",root.display());
    if let Some((run,lease))=active{
        let outcome=(||->Result<()>{
        let deadline=Instant::now()+Duration::from_secs(300);
        while !marker(&root.join("release-events"))? {ensure!(Instant::now()<deadline,"Fixture release timed out");thread::sleep(Duration::from_millis(100));}
        // Controlled short actual mutation intervals; no fake rows.
        transition(&mut store,&verify,&run,&verify_todo,TodoStatus::Running)?;
        thread::sleep(Duration::from_millis(1200));
        complete(&mut store,&verify,&run,&lease,&verify_todo,&[extract.clone()])?;
        let scope=client.open_research_progress(p.id.clone(),p.generation)?.scope.context("Actual increment scope")?;
        let page=client.read_research_progress_events(scope.clone(),baseline,16)?;
        ensure!(page.next_after_sequence.is_none()&&!page.history_gap&&page.events.len()==4,"Expected four actual local events: TODO start/done, lifecycle completion, terminal");
        ensure!(page.events[0].todo_status==Some(ResearchTodoStatus::Running as i32)&&page.events[1].todo_status==Some(ResearchTodoStatus::Done as i32),"Actual status ordering differs");
        ensure!(page.events[3].task_status==Some(ResearchTaskStatus::Succeeded as i32),"Actual fixture terminal absent");
        fs::write(root.join("released.json"),serde_json::to_vec_pretty(&json!({"syntheticTestOnly":true,"before":baseline,"after":page.high_water_sequence,
            "sequences":page.events.iter().map(|r|r.sequence).collect::<Vec<_>>(),"taskId":verify,"todoId":verify_todo}))?)?;
        client.release_research_progress(scope)?;
        println!("ACTUAL DEV RESEARCH FIXTURE INCREMENT {}",root.display());
        Ok(())
        })();
        if let Err(error)=outcome {
            // This is the only local fixture worker; no remote execution to
            // cancel. A failed live fixture must not leave an invented active
            // task after the process exits.
            if store.snapshot()?.tasks.iter().any(|t|t.id==verify&&t.active_run.as_deref()==Some(run.as_str())&&t.status.is_active()){
                store.finish(&verify,&run,TaskStatus::Interrupted,"Controlled local fixture interrupted")?;
            }
            return Err(error)
        }
    }
    Ok(())
}
