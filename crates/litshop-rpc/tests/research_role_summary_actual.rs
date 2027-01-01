//! Actual daemon over local protobuf frames and a real scheduler journal.
//! Profile choices and provider text are synthetic, no model/login/network.
use anyhow::{ensure, Context, Result};
use litshop_plugins::agent_profiles::{AgentProfile, AgentRegistry};
use litshop_research::{
    study_project::{StudyAgentRole, StudyProject, StudySnapshot},
    study_scheduler::{AttemptAgentReceipt, AttemptRoleReceipt, StudyStore, TaskAgentChoice, TaskSpec, TaskStatus, TodoStatus},
    task_summary::{SummaryInput, SummaryScheduler, TaskSummary, TaskSummaryPort, TaskSummaryProfile},
};
use litshop_rpc::{client::{Client, SpawnOptions}, research_progress_page::Rows, research_progress_selection::Kind, *};
use prost::Message;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

struct SummaryFixture;
impl TaskSummaryPort for SummaryFixture {
    fn summarize(&self, input: &SummaryInput, _: &TaskSummaryProfile, cancelled: &AtomicBool) -> Result<Vec<u8>> {
        ensure!(!cancelled.load(Ordering::Acquire), "Fixture summary cancelled");
        Ok(serde_json::to_vec(&serde_json::json!({
            "title": "Fixture progress",
            "overview": "Synthetic reviewed evidence update",
            "sourceRevision": input.source.source_revision
        }))?)
    }
}

fn commit_summary(
    store: &mut StudyStore, project: &StudyProject, snapshot: &StudySnapshot, task: &str,
    profile: &TaskSummaryProfile, registry: &AgentRegistry,
) -> Result<TaskSummary> {
    let input = store.summary_input(project, snapshot, task)?.context("Actual summary input unavailable")?;
    let mut scheduler = SummaryScheduler::default();
    scheduler.configure(Duration::from_secs(180), Some(profile.clone()))?;
    let now = Instant::now();
    let work = scheduler.prepare(input.clone(), None, registry, now, Duration::from_secs(20), |_, _| true)?
        .context("Summary fixture preparation")?;
    let reply = work.run(&SummaryFixture);
    let candidate = scheduler.finish(work, reply, &input.source, registry, now, |_, _| true)?
        .context("Summary fixture commit candidate")?;
    store.commit_task_summary(project, snapshot, candidate, &|| true)?;
    store.task_summary(task)?.context("Actual committed fixture summary")
}

fn revision(store: &StudyStore, id: &str) -> Result<u64> {
    store.snapshot()?.tasks.into_iter().find(|row| row.id == id).map(|row| row.revision).context("Task revision")
}

fn tasks(c: &mut Client, snapshot: &StudySnapshot) -> Result<(ResearchProgressScope, Vec<ResearchTaskProjection>)> {
    let scope = c.open_research_progress(snapshot.id.clone(), snapshot.generation)?.scope.context("Progress scope")?;
    let page = c.read_research_progress_page(scope.clone(),
        ResearchProgressSelection { kind: Some(Kind::Tasks(Empty {})) }, None, 32)?;
    ensure!(page.next.is_none(), "Synthetic fixture fits one page");
    let Some(Rows::Tasks(rows)) = page.rows else { anyhow::bail!("Missing task rows"); };
    Ok((scope, rows.rows))
}

/// Run the compiled actual TS client against the same fixture still held by
/// this test. The selected task's authored title and overview freshness are
/// independent assertions; no model or process may fabricate those facts.
fn actual_title_ts(library:&std::path::Path,studies:&std::path::Path,archive:&std::path::Path,snapshot:&StudySnapshot,
    task:&str,authored:&str,expected:&str,fresh:bool)->Result<()>{
    if let Some(entry)=std::env::var_os("LITSHOP_TEST_VSCODE_PERMANENT_TITLE_ENTRY"){
        let entry=PathBuf::from(entry).canonicalize()?;
        let status=std::process::Command::new("node").arg("--test").arg("--test-name-pattern=actual permanent task title").arg(entry)
            .env("LITSHOP_TEST_PERMANENT_TITLE_DAEMON",env!("CARGO_BIN_EXE_litshopd"))
            .env("LITSHOP_TEST_PERMANENT_TITLE_LIBRARY",library).env("LITSHOP_TEST_PERMANENT_TITLE_BASE",studies).env("LITSHOP_TEST_PERMANENT_TITLE_ARCHIVE",archive)
            .env("LITSHOP_TEST_PERMANENT_TITLE_PROJECT",&snapshot.id).env("LITSHOP_TEST_PERMANENT_TITLE_GENERATION",snapshot.generation.to_string())
            .env("LITSHOP_TEST_PERMANENT_TITLE_TASK",task).env("LITSHOP_TEST_PERMANENT_TITLE_AUTHORED",authored).env("LITSHOP_TEST_PERMANENT_TITLE_EXPECTED",expected)
            .env("LITSHOP_TEST_PERMANENT_TITLE_FRESH",if fresh{"1"}else{"0"}).status()?;
        ensure!(status.success(),"Actual permanent title TypeScript projection failed");
    }Ok(())
}

#[test]
fn actual_daemon_projects_assigned_roles_and_current_summary_without_fabricating_actor() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let library = root.join("library");
    let studies = root.join("studies");
    let archive = root.join("private-archive");
    fs::create_dir(&archive)?;
    drop(litshop_core::Library::open(&library)?);
    let project = StudyProject::create(&studies, &library, "Research fixture", "PRIVATE_GOAL")?;
    let mut snapshot = project.snapshot()?;
    let mut choices = Vec::new();
    // All six actual persisted roles, including two independent researchers. The coordinator
    // role does not create a synthetic main task or an actual launch.
    for (domain, wire, name) in [
        (StudyAgentRole::Coordinator, ResearchRole::Coordinator, "Coordinator"),
        (StudyAgentRole::Executor, ResearchRole::Executor, "Executor"),
        (StudyAgentRole::Reviewer, ResearchRole::Reviewer, "Reviewer"),
        (StudyAgentRole::Verifier, ResearchRole::Verifier, "Verifier"),
        (StudyAgentRole::Writer, ResearchRole::Writer, "Writer"),
        (StudyAgentRole::Researcher, ResearchRole::Researcher, "Researcher A"),
        (StudyAgentRole::Researcher, ResearchRole::Researcher, "Researcher B"),
    ] {
        let profile = AgentProfile::new(name.into(), root.join(format!("fixture-{name}")))?;
        snapshot = project.declare_agent(snapshot.generation, domain, name, &profile.id, &profile.name)?;
        choices.push((domain, wire, profile));
    }
    let control = project.root().join("schedule");
    fs::create_dir(&control)?;
    let mut store = StudyStore::create(&control, "Fixture plan", "PRIVATE_SCHEDULE_GOAL")?;
    let mut task_choices = Vec::new();
    for (role, wire, profile) in choices.into_iter().filter(|(role, _, _)| *role != StudyAgentRole::Coordinator) {
        let binding = snapshot.agent_bindings.iter().find(|b| b.role == role && b.profile_id == profile.id)
            .context("Actual role binding missing")?.clone();
        let id = store.add_task(TaskSpec {
            prompt_config:None, title: format!("Authored {}", profile.name), prompt: "PRIVATE_TASK_PROMPT".into(),
            dependencies: vec![], parent_id: None,
        })?;
        store.assign_agent(&id, revision(&store, &id)?, TaskAgentChoice {
            profile_id: profile.id.clone(), profile_revision: profile.revision,
            binding: Some((binding.id.clone(), binding.revision))
        })?;
        task_choices.push((id, role, wire, profile, binding));
    }
    let mut opts = SpawnOptions::new(PathBuf::from(env!("CARGO_BIN_EXE_litshopd")), library.clone(), "role-summary-fixture");
    opts.research_base = Some(studies.clone());
    let mut c = Client::connect_with_progress_archive(opts, archive.clone())?;
    let before = store.dashboard()?;
    let (scope, rows) = tasks(&mut c, &snapshot)?;
    assert_eq!(rows.len(), 6);
    for (id, _, wire, profile, binding) in &task_choices {
        let row = rows.iter().find(|row| &row.id == id).context("Scoped task missing")?;
        let assigned = row.assigned_role.as_ref().context("Exact assigned role missing")?;
        assert_eq!(assigned.role, *wire as i32);
        assert_eq!(assigned.binding_id, binding.id);
        assert_eq!(assigned.binding_revision, binding.revision);
        assert_eq!(assigned.project_generation, snapshot.generation);
        assert_eq!(assigned.profile_id, profile.id);
        assert_eq!(assigned.profile_revision, profile.revision);
        assert!(row.actual_attempt_agent.is_none() && row.committed_summary.is_none());
    }
    assert_eq!(store.dashboard()?, before, "Daemon progress read may not mutate");
    c.release_research_progress(scope)?;

    // Two exact researcher bindings remain independent, concurrently active
    // in the real scheduler journal. This fixture records reviewed attempt
    // identities; it does not fabricate a provider reply or invoke a model.
    let researchers=task_choices.iter().filter(|(_,role,_,_,_)|*role==StudyAgentRole::Researcher).collect::<Vec<_>>();
    assert_eq!(researchers.len(),2);
    let approved=researchers.iter().map(|(id,_,_,_,_)|Ok((id.clone(),revision(&store,id)?))).collect::<Result<BTreeMap<_,_>>>()?;
    let claims=store.claim_ready(2,&approved)?;
    assert_eq!(claims.len(),2);assert_ne!(claims[0].run_id,claims[1].run_id);
    for claim in &claims {
        let (_,_,_,profile,binding)=researchers.iter().find(|(id,_,_,_,_)|id==&claim.task.id).context("Researcher binding missing")?;
        store.mark_running_with_agent(&claim.task.id,&claim.run_id,Some(AttemptAgentReceipt{
            prompt_graph:None, profile_id:profile.id.clone(),profile_revision:profile.revision,profile_name:profile.name.clone(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,
                binding_id:binding.id.clone(),binding_revision:binding.revision,role:StudyAgentRole::Researcher,name:binding.name.clone()}),
        }))?;
    }
    let (scope,rows)=tasks(&mut c,&snapshot)?;
    for claim in &claims{
        let row=rows.iter().find(|r|r.id==claim.task.id).context("Researcher projection missing")?;
        assert_eq!(row.status,litshop_rpc::ResearchTaskStatus::Running as i32);
        assert_eq!(row.actual_attempt_agent.as_ref().and_then(|a|a.role.as_ref()).unwrap().role,ResearchRole::Researcher as i32);
        assert_eq!(row.assigned_role.as_ref().unwrap().role,ResearchRole::Researcher as i32);
        assert_eq!(row.active_run.as_deref(),Some(claim.run_id.as_str()));
    }
    c.release_research_progress(scope)?;
    for claim in &claims{store.finish(&claim.task.id,&claim.run_id,TaskStatus::Succeeded,"Synthetic evidence result")?;}

    let (task, role, wire_role, agent, binding) = &task_choices[0];
    let run = store.claim_ready(1, &BTreeMap::from([(task.clone(), revision(&store, task)?)]))?.remove(0).run_id;
    store.mark_running_with_agent(task, &run, Some(AttemptAgentReceipt {
        prompt_graph:None, profile_id: agent.id.clone(), profile_revision: agent.revision, profile_name: agent.name.clone(),
        executable_sha256: "a".repeat(64), prompt_sha256: "b".repeat(64),
        role: Some(AttemptRoleReceipt {
            project_id: snapshot.id.clone(), project_generation: snapshot.generation,
            binding_id: binding.id.clone(), binding_revision: binding.revision,
            role: *role, name: binding.name.clone(),
        }),
    }))?;
    let digest_profile = AgentProfile::new("Summary fixture".into(), root.join("fixture-summary"))?;
    let summary_profile = TaskSummaryProfile { profile_id: digest_profile.id.clone(), profile_revision: digest_profile.revision };
    let mut registry = AgentRegistry::default();
    registry.profiles.push(digest_profile);
    let saved = commit_summary(&mut store, &project, &snapshot, task, &summary_profile, &registry)?;
    let (scope, rows) = tasks(&mut c, &snapshot)?;
    let row = rows.iter().find(|row| &row.id == task).context("Running task missing")?;
    let actual = row.actual_attempt_agent.as_ref().context("Actual attempt role missing")?;
    assert_eq!(actual.role.as_ref().unwrap().role, *wire_role as i32);
    let summary = row.committed_summary.as_ref().context("Current committed summary missing")?;
    let source = summary.source.as_ref().context("Summary provenance missing")?;
    assert_eq!(source.attempt_id.as_deref(), Some(run.as_str()));
    assert_eq!(source.task_id, *task);
    assert_eq!(source.task_revision, saved.source.task_revision);
    assert_eq!(source.source_revision, saved.source.source_revision);
    assert_eq!(source.project_id, snapshot.id);
    assert_eq!(source.project_generation, snapshot.generation);
    assert_eq!(summary.title, saved.title);
    assert_eq!(row.permanent_title.as_deref(),Some(saved.title.as_str()));
    assert_eq!(summary.overview, saved.overview);
    assert_eq!(summary.committed_at_ms, saved.committed_at_ms);
    assert_eq!(summary.profile.as_ref().unwrap().profile_id, summary_profile.profile_id);
    assert_ne!(summary.profile.as_ref().unwrap().profile_id, actual.profile_id);
    assert_eq!(row.title, format!("Authored {}", agent.name)); // not rewritten by summary
    let bytes = row.encode_to_vec();
    let wire = String::from_utf8_lossy(&bytes);
    assert!(!wire.contains(root.to_str().unwrap()) && !wire.contains("PRIVATE_TASK_PROMPT") && !wire.contains("PRIVATE_GOAL"));

    c.release_research_progress(scope)?;
    actual_title_ts(&library,&studies,&archive,&snapshot,task,&format!("Authored {}",agent.name),&saved.title,true)?;
    // Open a held scope anew to prove the later committed progress invalidates it.
    let (scope,_)=tasks(&mut c,&snapshot)?;
    let before = revision(&store, task)?;
    let todo = store.add_todo(store.snapshot()?.revision, task, before, Some(run.clone()), "Next check", &|| true)?;
    assert_eq!(revision(&store, task)?, before);
    assert!(c.read_research_progress_page(scope.clone(),
        ResearchProgressSelection { kind: Some(Kind::Tasks(Empty {})) }, None, 32).is_err());
    c.release_research_progress(scope)?;
    let (scope, rows) = tasks(&mut c, &snapshot)?;
    assert!(rows.iter().find(|row| &row.id == task).unwrap().committed_summary.is_none());
    assert_eq!(rows.iter().find(|row| &row.id == task).unwrap().permanent_title.as_deref(),Some(saved.title.as_str()));
    assert_eq!(store.task_summary(task)?.as_ref(), Some(&saved), "Historical summary still retained");
    c.release_research_progress(scope)?;
    actual_title_ts(&library,&studies,&archive,&snapshot,task,&format!("Authored {}",agent.name),&saved.title,false)?;
    let dash = store.dashboard()?;
    let todo_revision = dash.todos.iter().find(|row| row.id == todo).unwrap().revision;
    store.set_todo_status(dash.schedule.revision, task, before, Some(run.clone()), &todo,
        todo_revision, TodoStatus::Done, "Checked", &|| true)?;
    store.finish(task, &run, TaskStatus::Succeeded, "Synthetic result")?;
    let terminal = commit_summary(&mut store, &project, &snapshot, task, &summary_profile, &registry)?;
    let (scope, rows) = tasks(&mut c, &snapshot)?;
    assert_eq!(rows.iter().find(|row| &row.id == task).unwrap().committed_summary.as_ref().unwrap().source.as_ref().unwrap().source_revision, terminal.source.source_revision);
    c.release_research_progress(scope)?;

    // A new project binding revision may never silently relabel a prior
    // assignment or the historical actual role, nor make an old summary current.
    let changed = project.edit_agent(snapshot.generation, &binding.id, StudyAgentRole::Reviewer,
        "Changed binding", &agent.id, &agent.name)?;
    let (scope, rows) = tasks(&mut c, &changed)?;
    let row = rows.iter().find(|row| &row.id == task).unwrap();
    assert!(row.assigned_agent.is_some() && row.assigned_role.is_none());
    assert!(row.committed_summary.is_none());
    assert_eq!(row.permanent_title.as_deref(),Some(saved.title.as_str()));
    let actual = row.actual_attempt_agent.as_ref().unwrap().role.as_ref().unwrap();
    assert_eq!(actual.role, *wire_role as i32);
    assert_eq!(actual.project_generation, snapshot.generation);
    c.release_research_progress(scope)?;
    let retry_revision=revision(&store,task)?;store.retry(task,retry_revision,"Explicit retry preserves permanent title")?;
    let (scope,rows)=tasks(&mut c,&changed)?;
    let retried=rows.iter().find(|r|&r.id==task).context("Retried task missing")?;
    assert_eq!(retried.status,ResearchTaskStatus::Pending as i32);assert_eq!(retried.permanent_title.as_deref(),Some(saved.title.as_str()));
    assert_eq!(retried.title,format!("Authored {}",agent.name));assert!(retried.committed_summary.is_none());
    c.release_research_progress(scope)?;
    actual_title_ts(&library,&studies,&archive,&changed,task,&format!("Authored {}",agent.name),&saved.title,false)?;
    c.stop();
    Ok(())
}
