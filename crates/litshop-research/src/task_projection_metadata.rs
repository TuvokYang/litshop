//! Owner-facing metadata from the exact verified scheduler and project view.
//! An assignment is not a launch receipt; a retained historical summary is
//! not necessarily current. Neither projection grants tools or execution.
use crate::{
    study_project::{StudyAgentRole, StudySnapshot},
    study_scheduler::{StudyTask, TaskTimeline},
    task_summary::{self, SummarySource, TaskSummary, TaskSummaryProfile},
};
use serde::Serialize;

/// Role of the current exact project binding selected by the owner. The
/// profile revision below comes from the stored assignment, not a fresh
/// device registry or provider check. Never use this as actual-Agent evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssignedRole {
    pub project_id: String,
    pub project_generation: u64,
    pub binding_id: String,
    pub binding_revision: u64,
    pub profile_id: String,
    pub profile_revision: u64,
    pub role: StudyAgentRole,
    pub name: String,
}

pub(crate) fn assigned_role(project: &StudySnapshot, task: &StudyTask) -> Option<AssignedRole> {
    let assignment = task.assigned_agent.as_ref()?;
    let (binding_id, binding_revision) = assignment.binding.as_ref()?;
    let binding = project.agent_bindings.iter().find(|b| {
        !b.retired
            && &b.id == binding_id
            && &b.revision == binding_revision
            && b.profile_id == assignment.profile_id
    })?;
    Some(AssignedRole {
        project_id: project.id.clone(),
        project_generation: project.generation,
        binding_id: binding.id.clone(),
        binding_revision: binding.revision,
        profile_id: assignment.profile_id.clone(),
        profile_revision: assignment.profile_revision,
        role: binding.role,
        name: binding.name.clone(),
    })
}

/// Exact stored summary of the current task/attempt from the existing
/// summary writer. The summary profile may differ from the executing Agent.
/// Its title is the label of this exact overview receipt. Legacy labels may
/// not be permanent; use the separately replayed permanent-title projection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CommittedTaskSummary {
    pub source: SummarySource,
    pub profile: TaskSummaryProfile,
    pub title: String,
    pub overview: String,
    pub committed_at_ms: u64,
}

pub(crate) fn committed_summary(
    project: &StudySnapshot,
    task: &StudyTask,
    timeline: &TaskTimeline,
    source_revision: Option<u64>,
    summary: Option<&TaskSummary>,
) -> Option<CommittedTaskSummary> {
    let summary = summary?;
    let source = &summary.source;
    // Some TODO/checkpoint actions update summary_source_revision without
    // changing task.revision. Check both against the same canonical replay.
    // A stale or prior-run summary remains in the journal, but cannot be
    // presented as the current task's actual progress.
    if !task_summary::eligible(task.status)
        || summary.committed_at_ms == 0
        || summary.validate().is_err()
        || source.project_id != project.id
        || source.project_generation != project.generation
        || source.task_id != task.id
        || source.task_revision != task.revision
        || Some(source.source_revision) != source_revision
        || source.attempt_id.is_none()
        || source.attempt_id != timeline.last_run
    {
        return None;
    }
    Some(CommittedTaskSummary {
        source: source.clone(),
        profile: summary.profile.clone(),
        title: summary.title.clone(),
        overview: summary.overview.clone(),
        committed_at_ms: summary.committed_at_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        research_progress_service::{ProgressPageKind, ProgressPageRequest, ProgressRows, ResearchProgressView, TaskProjection},
        study_project::StudyProject,
        study_scheduler::{AttemptAgentReceipt, AttemptRoleReceipt, StudyStore, TaskAgentChoice, TaskSpec, TaskStatus},
        task_summary::{SummaryInput, SummaryScheduler, TaskSummaryPort},
    };
    use anyhow::{ensure, Context, Result};
    use litshop_plugins::agent_profiles::{AgentProfile, AgentRegistry};
    use std::{
        collections::BTreeMap,
        fs,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };

    struct SyntheticSummaryPort;
    impl TaskSummaryPort for SyntheticSummaryPort {
        fn summarize(&self, input: &SummaryInput, _: &TaskSummaryProfile, cancelled: &AtomicBool) -> Result<Vec<u8>> {
            ensure!(!cancelled.load(Ordering::Acquire), "cancelled");
            Ok(serde_json::to_vec(&serde_json::json!({
                "sourceRevision": input.source.source_revision,
                "title": "Evidence review",
                "overview": "Synthetic summary of verified fixture work"
            }))?)
        }
    }

    fn projected(p: &StudyProject, id: &str) -> Result<TaskProjection> {
        let snap = p.snapshot()?;
        let view = ResearchProgressView::open_reviewed_archive(p, &snap.id, snap.generation, None, &|| true)?;
        let request = ProgressPageRequest {
            scope: view.header(&|| true)?.scope,
            kind: ProgressPageKind::Tasks,
            cursor: None,
            limit: 32,
        };
        let ProgressRows::Tasks(tasks) = view.page(request, &|| true)?.rows else {
            anyhow::bail!("Task projection not returned");
        };
        tasks.into_iter().find(|t| t.id == id).context("Fixture task missing")
    }

    fn commit_summary(
        store: &mut StudyStore, p: &StudyProject, snap: &StudySnapshot, id: &str,
        profile: &TaskSummaryProfile, registry: &AgentRegistry,
    ) -> Result<TaskSummary> {
        let input = store.summary_input(p, snap, id)?.context("Actual summary source unavailable")?;
        let mut scheduler = SummaryScheduler::default();
        scheduler.configure(Duration::from_secs(180), Some(profile.clone()))?;
        let now = Instant::now();
        let work = scheduler.prepare(input.clone(), None, registry, now, Duration::from_secs(20), |_, _| true)?
            .context("Summary work not prepared")?;
        let reply = work.run(&SyntheticSummaryPort);
        let candidate = scheduler.finish(work, reply, &input.source, registry, now, |_, _| true)?
            .context("Summary result not accepted")?;
        store.commit_task_summary(p, snap, candidate, &|| true)?;
        store.task_summary(id)?.context("Committed summary missing")
    }

    #[test]
    fn actual_owner_assignment_and_summary_require_current_role_source_and_attempt() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let library = litshop_core::Library::open(temp.path().join("library"))?;
        let base = temp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Fixture study", "Fixture goal")?;
        let agent = AgentProfile::new("Reviewed executor".into(), temp.path().join("fixture-agent"))?;
        let summary_agent = AgentProfile::new("Independent summary fixture".into(), temp.path().join("summary-agent"))?;
        let summary_profile = TaskSummaryProfile { profile_id: summary_agent.id.clone(), profile_revision: summary_agent.revision };
        let mut registry = AgentRegistry::default();
        registry.profiles.push(summary_agent);
        let snapshot = project.declare_agent(project.snapshot()?.generation, StudyAgentRole::Executor, "Executor binding", &agent.id, &agent.name)?;
        let binding = snapshot.agent_bindings[0].clone();
        let control = project.root().join("schedule");
        fs::create_dir(&control)?;
        let mut store = StudyStore::create(&control, "Fixture plan", "Fixture goal")?;
        let id = store.add_task(TaskSpec { prompt_config:None, title: "Evidence".into(), prompt: "PRIVATE_FIXTURE_PROMPT".into(), dependencies: vec![], parent_id: None })?;
        let task_revision = |s: &StudyStore| -> Result<u64> {
            s.snapshot()?.tasks.into_iter().find(|row| row.id == id).map(|row| row.revision).context("Fixture revision missing")
        };
        store.assign_agent(&id, task_revision(&store)?, TaskAgentChoice {
            profile_id: agent.id.clone(), profile_revision: agent.revision,
            binding: Some((binding.id.clone(), binding.revision)),
        })?;
        let pending = projected(&project, &id)?;
        let role = pending.assigned_role.context("Exact assignment role missing")?;
        assert_eq!(role.role, StudyAgentRole::Executor);
        assert_eq!(role.binding_id, binding.id);
        assert_eq!(role.profile_id, agent.id);
        assert!(pending.actual_attempt_agent.is_none());
        assert!(pending.committed_summary.is_none());assert!(pending.permanent_title.is_none());
        let different = store.add_task(TaskSpec { prompt_config:None, title: "Invalid binding pairing".into(), prompt: "Fixture".into(), dependencies: vec![], parent_id: None })?;
        let different_revision = store.snapshot()?.tasks.into_iter()
            .find(|row| row.id == different).context("Other task missing")?.revision;
        store.assign_agent(&different, different_revision, TaskAgentChoice {
            profile_id: summary_profile.profile_id.clone(), profile_revision: summary_profile.profile_revision,
            binding: Some((binding.id.clone(), binding.revision)),
        })?;
        let unrelated = projected(&project, &different)?;
        assert!(unrelated.assigned_agent.is_some());
        assert!(unrelated.assigned_role.is_none() && unrelated.actual_attempt_agent.is_none());

        let run = store.claim_ready(1, &BTreeMap::from([(id.clone(), task_revision(&store)?)]))?
            .remove(0).run_id;
        // Real journal transitions with an explicitly constructed synthetic
        // attempt receipt; no commercial Agent is represented as having run.
        let receipt = AttemptAgentReceipt {
            prompt_graph:None, profile_id: agent.id.clone(), profile_revision: agent.revision, profile_name: agent.name.clone(),
            executable_sha256: "a".repeat(64), prompt_sha256: "b".repeat(64),
            role: Some(AttemptRoleReceipt {
                project_id: snapshot.id.clone(), project_generation: snapshot.generation,
                binding_id: binding.id.clone(), binding_revision: binding.revision,
                role: StudyAgentRole::Executor, name: binding.name.clone(),
            }),
        };
        store.mark_running_with_agent(&id, &run, Some(receipt))?;
        let saved = commit_summary(&mut store, &project, &snapshot, &id, &summary_profile, &registry)?;
        let live = projected(&project, &id)?;
        assert_eq!(live.title,"Evidence");assert_eq!(live.permanent_title.as_deref(),Some(saved.title.as_str()));
        let summary = live.committed_summary.as_ref().context("Current committed summary missing")?;
        assert_eq!(summary.source, saved.source);
        assert_eq!(summary.profile, summary_profile);
        assert_eq!(summary.committed_at_ms, saved.committed_at_ms);
        assert_eq!(summary.overview, saved.overview);
        assert_ne!(summary.profile.profile_id, live.actual_attempt_agent.as_ref().unwrap().profile_id);
        assert!(!serde_json::to_string(&live)?.contains("PRIVATE_FIXTURE_PROMPT"));

        // A TODO change advances the actual summary source watermark, not
        // the task revision. Old durable summary remains stored but isn't
        // presented as current, even with the same task/attempt/project IDs.
        let before = task_revision(&store)?;
        let todo_id = store.add_todo(store.snapshot()?.revision, &id, before, Some(run.clone()), "Next evidence", &|| true)?;
        assert_eq!(task_revision(&store)?, before);
        assert_eq!(store.task_summary(&id)?.as_ref(), Some(&saved));
        let stale_summary=projected(&project,&id)?;assert!(stale_summary.committed_summary.is_none());
        assert_eq!(stale_summary.permanent_title.as_deref(),Some(saved.title.as_str()));
        let dashboard = store.dashboard()?;assert!(!dashboard.task_summaries.contains_key(&id));
        let authored=dashboard.schedule.tasks.iter().find(|t|t.id==id).unwrap();
        assert_eq!(authored.title,"Evidence");assert_eq!(dashboard.display_task_title(authored),saved.title);
        let todo_revision = dashboard.todos.iter().find(|todo| todo.id == todo_id).context("Fixture TODO missing")?.revision;
        store.set_todo_status(dashboard.schedule.revision, &id, before, Some(run.clone()),
            &todo_id, todo_revision, crate::study_scheduler::TodoStatus::Done, "Fixture evidence checked", &|| true)?;

        store.finish(&id, &run, TaskStatus::Succeeded, "Fixture terminal evidence")?;
        let terminal = commit_summary(&mut store, &project, &snapshot, &id, &summary_profile, &registry)?;
        assert_eq!(projected(&project, &id)?.committed_summary.unwrap().source, terminal.source);
        drop(store);
        let mut store = StudyStore::open(&control)?;
        assert_eq!(projected(&project, &id)?.committed_summary.unwrap().source, terminal.source);
        let before_retry = store.dashboard()?;
        let task = before_retry.schedule.tasks.iter().find(|row| row.id == id).context("Terminal task missing")?;
        let timeline = before_retry.timelines.get(&id).context("Terminal attempt missing")?;
        let mut changed = snapshot.clone();
        changed.generation += 1;
        assert!(committed_summary(&changed, task, timeline, Some(terminal.source.source_revision), Some(&terminal)).is_none());
        changed = snapshot.clone();
        changed.id = uuid::Uuid::new_v4().to_string();
        assert!(committed_summary(&changed, task, timeline, Some(terminal.source.source_revision), Some(&terminal)).is_none());
        store.retry(&id, task_revision(&store)?, "Explicit fixture retry")?;
        let retried=projected(&project,&id)?;assert!(retried.committed_summary.is_none());
        assert_eq!(retried.permanent_title.as_deref(),Some(saved.title.as_str()));

        // Editing a project binding never relabels the previous assignment
        // under a different revision. Actual historical receipts stay exact.
        let edited = project.edit_agent(snapshot.generation, &binding.id, StudyAgentRole::Reviewer, "Changed binding", &agent.id, &agent.name)?;
        assert!(edited.generation > snapshot.generation);
        let stale = projected(&project, &id)?;
        assert!(stale.assigned_agent.is_some());
        assert!(stale.assigned_role.is_none());
        assert!(stale.committed_summary.is_none());
        let view = ResearchProgressView::open_reviewed_archive(&project, &edited.id, edited.generation, None, &|| true)?;
        let ProgressRows::Attempts(attempts) = view.page(ProgressPageRequest {
            scope: view.header(&|| true)?.scope,
            kind: ProgressPageKind::Attempts { task_id: id },
            cursor: None, limit: 32,
        }, &|| true)?.rows else { anyhow::bail!("Attempt history not returned"); };
        let historical = attempts.iter().find(|a| a.attempt_id == run).context("Retained attempt missing")?;
        let historical_role = historical.actual_agent.as_ref().and_then(|a| a.role.as_ref()).context("Retained role missing")?;
        assert_eq!(historical_role.role, StudyAgentRole::Executor);
        assert_eq!(historical_role.project_generation, snapshot.generation);
        Ok(())
    }
}
