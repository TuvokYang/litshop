//! Test-only actual local Native/XML-profile ACP one-shot proof. Not a
//! production port; no OS confinement or provider network claim.
use super::*;
use crate::{study_project::StudyProject,study_runner::StudyRunner,study_scheduler::{StudyStore,TaskSpec,TaskStatus,SummaryDispatchStatus},
    task_summary::{TaskSummaryPort,TaskSummaryProfile,SummaryAvailability}};
use anyhow::{Context,ensure,Result};
use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::{SessionManager,SessionPhase},agent_profiles::{AgentLaunchReview,ConfigValue,ProfileUseLease,ResearchTransport}};
use std::{collections::BTreeMap,fs,os::unix::fs::PermissionsExt,path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};

struct FixtureAcpSummaryPort {
    registry:PathBuf,launch:AgentLaunchReview,guard:ResultGuard,
    observed_input:Mutex<Option<String>>,
}
impl TaskSummaryPort for FixtureAcpSummaryPort {
    fn summarize(&self,input:&SummaryInput,profile:&TaskSummaryProfile,cancelled:&AtomicBool)->Result<Vec<u8>>{
        // This constructor and backend exist only in test builds, with
        // controlled local synthetic executables. No user-selected provider.
        ensure!(!cancelled.load(Ordering::Acquire)&&self.launch.profile().id==profile.profile_id
            &&self.launch.profile().revision==profile.profile_revision,"Fixture summary review changed");
        let prompt=DedicatedSummaryPrompt::prepare(input,&self.guard)?;
        let _lease=ProfileUseLease::shared_at(&self.registry,&profile.profile_id)?;
        let id=uuid::Uuid::new_v4().to_string();let mut manager=SessionManager::new();manager.set_result_guard(self.guard.clone())?;
        let live=Arc::new(AtomicBool::new(true));let gate=live.clone();
        let expected=self.launch.profile().clone();let registry=self.registry.clone();
        let setup=AcpSessionSetup::new(None,None)?.with_session_authority_guard(move||{
            gate.load(Ordering::Acquire)&&AgentRegistry::with_reviewed_profiles(&registry,std::slice::from_ref(&expected),||Ok(())).is_ok()
        });
        let choice=self.launch.profile().config_choices.iter().map(|c|c.acp()).collect();
        let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<Vec<u8>>{
            AgentRegistry::with_reviewed_profiles(&self.registry,std::slice::from_ref(self.launch.profile()),||{
                manager.open_new_with_setup(id.clone(),self.launch.clone(),choice,setup,true,|_|None)
            })?;
            let epoch=manager.status(&id).context("Fixture actor unavailable")?.session_epoch;
            let deadline=Instant::now()+Duration::from_secs(12);
            let status=loop{
                ensure!(!cancelled.load(Ordering::Acquire)&&Instant::now()<deadline,"Fixture summary startup cancelled/expired");
                let s=manager.status(&id).context("Fixture actor unavailable")?;
                ensure!(s.session_epoch==epoch&&!matches!(s.phase,SessionPhase::Closed|SessionPhase::Failed),"Fixture summary startup failed");
                if s.phase==SessionPhase::Ready{break s}thread::sleep(Duration::from_millis(10));
            };
            // The negotiated capability projection intentionally clears a
            // duplicate legacy current_model when its real model selector
            // is retained as an option. Require the one unambiguous actual
            // selection (or an explicitly reported standalone model), not
            // an invented default and never a guessed profile identity.
            let model=status.negotiated.as_ref().and_then(|c|{
                let mut choices=c.options.iter().filter(|o|o.category.as_deref()==Some("model"));
                match (choices.next(),choices.next()){
                    (Some(o),None)=>match &o.current{
                        ConfigValue::Select(id) if o.values.iter().any(|(v,_)|v==&o.current)&&c.current_model.as_deref().is_none_or(|legacy|legacy==id)=>Some(id.as_str()),
                        _=>None,
                    },
                    (None,None)=>c.current_model.as_deref(),
                    _=>None,
                }
            });
            ensure!(status.binding.profile_id==profile.profile_id&&status.binding.profile_revision==profile.profile_revision
                &&status.binding.executable_sha256==self.launch.sha256()&&status.binding.cwd_fingerprint.is_none()
                &&status.negotiated.as_ref().is_some_and(|c|c.prompt_capabilities.text)&&model==Some("fixture-model"),"Fixture actual provider binding changed");
            ensure!(!cancelled.load(Ordering::Acquire),"Fixture summary cancelled");
            self.guard.check_bytes(prompt.wire().as_bytes())?;
            let turn=manager.send_visible(&id,prompt.wire().to_owned(),"Dedicated task progress summary".into(),true)?;
            ensure!(turn==1,"Fixture not one-shot");
            let deadline=Instant::now()+Duration::from_secs(12);
            let saved=loop{
                ensure!(!cancelled.load(Ordering::Acquire)&&Instant::now()<deadline,"Fixture summary turn cancelled/expired");
                let s=manager.status(&id).context("Fixture actor unavailable")?;
                ensure!(s.session_epoch==epoch&&s.config_revision==status.config_revision&&!matches!(s.phase,SessionPhase::Closed|SessionPhase::Failed),"Fixture summary actor changed");
                if s.completed_turn==Some(turn)&&s.active_turn.is_none(){
                    ensure!(s.started_turn_count==Some(1)&&!s.transcript_persist_failed,"Fixture one-shot transcript receipt unavailable");
                    break manager.last_turn(&id).filter(|v|v.turn==turn).context("Fixture terminal unavailable")?;
                }thread::sleep(Duration::from_millis(10));
            };
            ensure!(saved.result.stop_reason=="end_turn"&&saved.result.text.len()<=4096,"Fixture summary not bounded normal terminal");
            self.guard.check_bytes(saved.result.text.as_bytes())?;
            *self.observed_input.lock().map_err(|_|anyhow::anyhow!("Fixture receipt unavailable"))?=Some(prompt.input_sha256().into());
            Ok(saved.result.text.into_bytes())
        })).unwrap_or_else(|_|Err(anyhow::anyhow!("Fixture summary actor unavailable")));
        // Never return a candidate while the actual direct ACP worker is
        // retained. The fixture peer has a bounded timeout; no OS sandbox is
        // implied. On panic/unavailable status the caller fails closed.
        live.store(false,Ordering::Release);manager.request_owned_workers_close();
        while manager.owned_worker_count()!=0{
            manager.request_owned_workers_close();manager.reap_returned_owned_workers();
            if manager.owned_worker_count()!=0{thread::sleep(Duration::from_millis(10));}
        }
        result
    }
}
#[test]
#[ignore="requires isolated XDG_CONFIG_HOME/TMPDIR and controlled local Python ACP peer; protocol/reap only"]
fn actual_dedicated_summary_native_xml_profile_one_shot_protocol_and_reap()->Result<()>{
    let temp=tempfile::tempdir()?;let library=litshop_core::Library::open(temp.path().join("library"))?;
    for (mode,transport) in [("native",ResearchTransport::Native),("xml",ResearchTransport::Xml)]{
        let root=temp.path().join(mode);fs::create_dir(&root)?;let root=root.canonicalize()?;
        let exe=root.join("peer");fs::write(&exe,include_str!("../tests/fixtures/dedicated_summary_peer.py"))?;fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=AgentProfile::new("Controlled summary fixture".into(),exe)?;profile.research_transport=transport;profile.args=vec![mode.into()];profile.timeout_seconds=10;
        let choice=TaskSummaryProfile{profile_id:profile.id.clone(),profile_revision:profile.revision};
        let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=root.join("registry.json");registry.save(&registry_path)?;
        let settings=TaskSummarySettings{profile:choice.clone(),interval_seconds:180};
        assert_eq!(dedicated_summary_acp_status(Some(&settings),&registry)?,DedicatedSummaryAcpStatus::StrictIsolationUnavailable);
        assert!(!root.join("spawned").exists()); // production status did not run anything
        let base=root.join("projects");fs::create_dir(&base)?;let project=StudyProject::create(&base,library.root(),"Fixture","Local only")?;
        let ps=project.save_summary_settings(project.snapshot()?.generation,Some(settings))?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Fixture","Local")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Fixture task".into(),prompt:"NOT_SENT_ORIGINAL_PROMPT".into(),dependencies:vec![],parent_id:None})?;
        let revision=store.snapshot()?.tasks[0].revision;let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),revision)]))?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Observed task milestone")?;
        let launch=profile.review()?;assert!(launch.cwd().is_none());assert!(launch.profile().environment_refs.is_empty());
        let port=Arc::new(FixtureAcpSummaryPort{registry:registry_path,launch,guard:ResultGuard::default(),observed_input:Mutex::new(None)});
        let mut runner=StudyRunner::new(store,1)?;
        let authority=|p:&TaskSummaryProfile,s:&crate::task_summary::SummarySource|p==&choice&&s.task_id==task&&s.project_id==ps.id&&s.project_generation==ps.generation;
        let now=Instant::now();let tick=runner.poll_task_summaries(&project,&ps,&registry,None,now,authority)?;
        assert_eq!(tick.availability,SummaryAvailability::ProviderUnavailable);assert!(!root.join("spawned").exists());
        let tick=runner.poll_task_summaries(&project,&ps,&registry,Some(port.clone()),now,authority)?;assert_eq!(tick.pending,1);
        let deadline=Instant::now()+Duration::from_secs(25);
        loop{
            let tick=runner.poll_task_summaries(&project,&ps,&registry,Some(port.clone()),Instant::now(),authority)?;
            ensure!(tick.failed==0&&Instant::now()<deadline,"Controlled summary ACP one-shot failed");
            if tick.committed==1{break}thread::sleep(Duration::from_millis(10));
        }
        let dashboard=runner.dashboard()?;let summary=&dashboard.task_summaries[&task];
        assert_eq!(&summary.title,"Fixture summary");assert_eq!(&summary.overview,"Observed task progress");
        assert_eq!(dashboard.permanent_task_titles[&task],summary.title);
        assert_eq!(fs::read_to_string(root.join("spawned"))?,format!("{mode}\n"));
        assert_eq!(fs::read_to_string(root.join("prompted"))?,format!("{mode}\n"));
        let tick=runner.poll_task_summaries(&project,&ps,&registry,Some(port.clone()),now+Duration::from_secs(181),authority)?;assert_eq!(tick.pending,0);
        drop(runner);let store=StudyStore::open(&control)?;
        let receipts=store.summary_dispatch_history(&project,&ps,&task,0,10)?;assert_eq!(receipts.len(),1);assert_eq!(receipts[0].status,SummaryDispatchStatus::Committed);
        assert_eq!(port.observed_input.lock().unwrap().as_deref(),Some(receipts[0].input_sha256.as_str()));
        assert_eq!(fs::read_to_string(root.join("spawned"))?,format!("{mode}\n"));
    }
    Ok(())
}
