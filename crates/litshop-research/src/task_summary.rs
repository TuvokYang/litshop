//! Temporary task-specific summary scheduling. The UI/host owns timers and
//! a reviewed one-shot provider. This module does not launch a commercial
//! model, grant tools, perform I/O, or silently select a profile.
use crate::study_scheduler::{TaskStatus, TodoStatus};
use anyhow::{ensure, Result};
use litshop_plugins::agent_profiles::AgentRegistry;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const MIN_INTERVAL: Duration = Duration::from_secs(30);
const MAX_INTERVAL: Duration = Duration::from_secs(3600);
const MAX_PENDING: usize = 32;
const MAX_TRACKED: usize = 2048;
const MAX_INPUT_BYTES: usize = 24 * 1024;
const MAX_REPLY_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummarySource {
    pub project_id: String,
    pub project_generation: u64,
    pub task_id: String,
    pub task_revision: u64,
    pub source_revision: u64,
    pub attempt_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSummaryProfile {
    pub profile_id: String,
    pub profile_revision: u64,
}
impl TaskSummaryProfile {
    pub fn available(&self, registry: &AgentRegistry) -> bool {
        self.valid()
            && registry.profiles.iter().any(|p| {
                p.enabled && p.id == self.profile_id && p.revision == self.profile_revision
            })
    }
    pub(crate) fn valid(&self) -> bool {
        self.profile_revision > 0
            && !self.profile_id.is_empty()
            && self.profile_id.len() <= 64
            && self
                .profile_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryTodo {
    pub title: String,
    pub status: TodoStatus,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryStats {
    pub todos_total: usize,
    pub todos_done: usize,
    pub checkpoint_count: u64,
    pub attempt_count: u64,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryInput {
    pub source: SummarySource,
    pub authored_title: String,
    pub status: TaskStatus,
    pub recent_reports: Vec<String>,
    pub todos: Vec<SummaryTodo>,
    pub stats: SummaryStats,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSummary {
    pub source: SummarySource,
    pub profile: TaskSummaryProfile,
    pub title: String,
    pub overview: String,
    pub committed_at_ms: u64,
}
impl TaskSummary {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.profile.valid()
                && self.source.project_generation > 0
                && self.source.task_revision > 0
                && self.source.source_revision >= self.source.task_revision
                && valid_id(&self.source.project_id)
                && valid_id(&self.source.task_id)
                && self.source.attempt_id.as_deref().is_none_or(valid_id),
            "invalid summary source"
        );
        ensure!(
            valid_text(&self.title, 128, false) && valid_text(&self.overview, 2048, true),
            "invalid summary text"
        );
        Ok(())
    }
}
fn valid_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id)
}
fn valid_text(s: &str, max: usize, multi: bool) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && s.chars().all(|c| !c.is_control() || (multi && c == '\n'))
}
pub(crate) fn eligible(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Running | TaskStatus::Succeeded | TaskStatus::Failed
    )
}

/// Explicitly selected and consented summary profile and exact source only.
/// Host transport should launch an independent one-shot, with no data tools;
/// the port never receives a tool handler or filesystem path.
pub trait TaskSummaryPort: Send + Sync + 'static {
    fn summarize(
        &self,
        input: &SummaryInput,
        profile: &TaskSummaryProfile,
        cancelled: &AtomicBool,
    ) -> Result<Vec<u8>>;
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SummaryResponse {
    title: String,
    overview: String,
    source_revision: u64,
}
#[derive(Debug, Clone)]
pub struct SummaryWork {
    nonce: uuid::Uuid,
    input: SummaryInput,
    profile: TaskSummaryProfile,
    cancelled: Arc<AtomicBool>,
    started: Arc<AtomicBool>,
    deadline: Instant,
}
impl SummaryWork {
    pub fn input(&self) -> &SummaryInput {
        &self.input
    }
    pub fn profile(&self) -> &TaskSummaryProfile {
        &self.profile
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    /// Called by the trusted host's background worker, never a UI render.
    /// The real provider must be killed/revoked separately if it hangs.
    pub fn run(&self, port: &dyn TaskSummaryPort) -> Result<Vec<u8>> {
        ensure!(
            !self.cancelled() && Instant::now() < self.deadline,
            "summary work cancelled or expired"
        );
        ensure!(
            !self.started.swap(true, Ordering::AcqRel),
            "summary work already started"
        );
        port.summarize(&self.input, &self.profile, &self.cancelled)
    }
}
#[derive(Debug)]
pub struct SummaryCandidate(TaskSummary);
impl SummaryCandidate {
    pub(crate) fn into_summary(self) -> TaskSummary {
        self.0
    }
}
type Key = (String, String);
struct Slot {
    last_source: SummarySource,
    last_at: Instant,
    nonce: uuid::Uuid,
    work: Option<SummaryWork>,
}
pub struct SummaryScheduler {
    interval: Duration,
    selected: Option<TaskSummaryProfile>,
    slots: BTreeMap<Key, Slot>,
}
impl Default for SummaryScheduler {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(180),
            selected: None,
            slots: BTreeMap::new(),
        }
    }
}
impl Drop for SummaryScheduler {
    fn drop(&mut self) {
        self.cancel_all();
    }
}
impl SummaryScheduler {
    pub fn configure(
        &mut self,
        interval: Duration,
        explicit_selection: Option<TaskSummaryProfile>,
    ) -> Result<()> {
        ensure!(
            (MIN_INTERVAL..=MAX_INTERVAL).contains(&interval),
            "invalid summary interval"
        );
        ensure!(
            explicit_selection
                .as_ref()
                .is_none_or(TaskSummaryProfile::valid),
            "invalid summary profile"
        );
        if self.selected != explicit_selection {
            self.cancel_all()
        }
        self.interval = interval;
        self.selected = explicit_selection;
        Ok(())
    }
    pub fn cancel_all(&mut self) {
        for slot in self.slots.values_mut() {
            if let Some(work) = &slot.work {
                work.cancelled.store(true, Ordering::Release)
            }
        }
    }
    pub fn cancel_task(&mut self, project: &str, task: &str) {
        if let Some(w) = self
            .slots
            .get_mut(&(project.into(), task.into()))
            .and_then(|s| s.work.as_ref())
        {
            w.cancelled.store(true, Ordering::Release)
        }
    }
    /// Host invokes only with a new immutable snapshot from the live writer.
    /// No new event => no retry after failure, no double charge on timer.
    /// Each task has max one in-flight request; abandoned work must be
    /// acknowledged by finish before another can run.
    pub fn prepare(
        &mut self,
        input: SummaryInput,
        latest: Option<&TaskSummary>,
        registry: &AgentRegistry,
        now: Instant,
        work_timeout: Duration,
        guard: impl Fn(&TaskSummaryProfile, &SummarySource) -> bool,
    ) -> Result<Option<SummaryWork>> {
        let Some(profile) = self.selected.clone() else {
            return Ok(None);
        };
        if !profile.available(registry)
            || !eligible(input.status)
            || !guard(&profile, &input.source)
        {
            return Ok(None);
        }
        ensure!(
            input.source.source_revision >= input.source.task_revision
                && input.source.task_revision > 0
                && input.source.project_generation > 0
                && valid_id(&input.source.project_id)
                && valid_id(&input.source.task_id)
                && input.source.attempt_id.as_deref().is_some_and(valid_id),
            "invalid summary work source"
        );
        ensure!(
            serde_json::to_vec(&input)?.len() <= MAX_INPUT_BYTES,
            "summary input budget exceeded"
        );
        if latest.is_some_and(|s| {
            s.source.task_id == input.source.task_id
                && s.source.project_id == input.source.project_id
                && s.source.attempt_id == input.source.attempt_id
                && s.source.source_revision >= input.source.source_revision
        }) {
            return Ok(None);
        }
        let key = (
            input.source.project_id.clone(),
            input.source.task_id.clone(),
        );
        if let Some(slot) = self.slots.get_mut(&key) {
            if let Some(work) = &slot.work {
                if now >= work.deadline || work.input.source != input.source {
                    work.cancelled.store(true, Ordering::Release)
                }
                return Ok(None);
            }
            if now.saturating_duration_since(slot.last_at) < self.interval
                || input.source.source_revision <= slot.last_source.source_revision
            {
                return Ok(None);
            }
        }
        if self.slots.values().filter(|s| s.work.is_some()).count() >= MAX_PENDING
            || (!self.slots.contains_key(&key) && self.slots.len() >= MAX_TRACKED)
        {
            return Ok(None);
        }
        ensure!(
            !work_timeout.is_zero() && work_timeout <= Duration::from_secs(300),
            "invalid summary work timeout"
        );
        let deadline = now
            .checked_add(work_timeout)
            .ok_or_else(|| anyhow::anyhow!("invalid summary deadline"))?;
        let nonce = uuid::Uuid::new_v4();
        let work = SummaryWork {
            nonce,
            input,
            profile,
            cancelled: Arc::new(AtomicBool::new(false)),
            started: Arc::new(AtomicBool::new(false)),
            deadline,
        };
        self.slots.insert(
            key,
            Slot {
                last_source: work.input.source.clone(),
                last_at: now,
                nonce,
                work: Some(work.clone()),
            },
        );
        Ok(Some(work))
    }
    /// Consumes a response at most once. Raw model input has no commit
    /// authority; caller must publish through the existing guarded writer.
    pub fn finish(
        &mut self,
        work: SummaryWork,
        response: Result<Vec<u8>>,
        current: &SummarySource,
        registry: &AgentRegistry,
        now: Instant,
        guard: impl Fn(&TaskSummaryProfile, &SummarySource) -> bool,
    ) -> Result<Option<SummaryCandidate>> {
        let key = (
            work.input.source.project_id.clone(),
            work.input.source.task_id.clone(),
        );
        let Some(slot) = self.slots.get_mut(&key) else {
            return Ok(None);
        };
        if slot.nonce != work.nonce || slot.work.is_none() {
            return Ok(None);
        }
        slot.work = None;
        if work.cancelled()
            || now >= work.deadline
            || work.input.source != *current
            || self.selected.as_ref() != Some(&work.profile)
            || !work.profile.available(registry)
            || !guard(&work.profile, current)
        {
            return Ok(None);
        }
        let bytes = response?;
        ensure!(
            bytes.len() <= MAX_REPLY_BYTES,
            "summary reply budget exceeded"
        );
        let r: SummaryResponse = serde_json::from_slice(&bytes)?;
        ensure!(
            r.source_revision == current.source_revision,
            "summary result revision mismatch"
        );
        let summary = TaskSummary {
            source: current.clone(),
            profile: work.profile,
            title: r.title,
            overview: r.overview,
            committed_at_ms: 0,
        };
        summary.validate()?;
        Ok(Some(SummaryCandidate(summary)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        study_project::StudyProject,
        study_scheduler::{StudyStore, TaskSpec},
    };
    use litshop_plugins::agent_profiles::AgentProfile;
    use std::{fs, path::PathBuf, sync::atomic::AtomicUsize};
    fn profile() -> (TaskSummaryProfile, AgentRegistry) {
        let p = AgentProfile::new("Summary".into(), PathBuf::from("/bin/false")).unwrap();
        let choice = TaskSummaryProfile {
            profile_id: p.id.clone(),
            profile_revision: p.revision,
        };
        let mut r = AgentRegistry::default();
        r.profiles.push(p);
        (choice, r)
    }
    fn id() -> String {
        uuid::Uuid::new_v4().to_string()
    }
    fn input() -> SummaryInput {
        SummaryInput {
            source: SummarySource {
                project_id: id(),
                project_generation: 1,
                task_id: id(),
                task_revision: 1,
                source_revision: 2,
                attempt_id: Some(id()),
            },
            authored_title: "Evidence".into(),
            status: TaskStatus::Running,
            recent_reports: vec!["milestone".into()],
            todos: vec![],
            stats: SummaryStats {
                todos_total: 0,
                todos_done: 0,
                checkpoint_count: 1,
                attempt_count: 1,
                started_ms: None,
                ended_ms: None,
            },
        }
    }
    struct Peer(AtomicUsize);
    impl TaskSummaryPort for Peer {
        fn summarize(
            &self,
            input: &SummaryInput,
            _: &TaskSummaryProfile,
            cancelled: &AtomicBool,
        ) -> Result<Vec<u8>> {
            ensure!(!cancelled.load(Ordering::Acquire), "cancelled");
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(serde_json::to_vec(
                &serde_json::json!({"title":"Literature check","overview":"Reviewed task milestones","sourceRevision":input.source.source_revision}),
            )?)
        }
    }
    #[test]
    fn default_disabled_and_once_per_source_even_after_failure() {
        let mut s = SummaryScheduler::default();
        let (p, registry) = profile();
        let i = input();
        let n = Instant::now();
        let t = Duration::from_secs(20);
        assert!(s
            .prepare(i.clone(), None, &registry, n, t, |_, _| true)
            .unwrap()
            .is_none());
        s.configure(Duration::from_secs(180), Some(p)).unwrap();
        let w = s
            .prepare(i.clone(), None, &registry, n, t, |_, _| true)
            .unwrap()
            .unwrap();
        assert!(s
            .prepare(i.clone(), None, &registry, n, t, |_, _| true)
            .unwrap()
            .is_none());
        let port = Peer(AtomicUsize::new(0));
        assert!(w.run(&port).is_ok());
        assert!(w.clone().run(&port).is_err());
        assert_eq!(port.0.load(Ordering::Relaxed), 1);
        assert!(s
            .finish(
                w,
                Err(anyhow::anyhow!("timeout")),
                &i.source,
                &registry,
                n,
                |_, _| true
            )
            .is_err());
        assert!(s
            .prepare(
                i.clone(),
                None,
                &registry,
                n + Duration::from_secs(181),
                t,
                |_, _| true
            )
            .unwrap()
            .is_none());
        let mut changed = i;
        changed.source.source_revision += 1;
        assert!(s
            .prepare(
                changed,
                None,
                &registry,
                n + Duration::from_secs(181),
                t,
                |_, _| true
            )
            .unwrap()
            .is_some());
    }
    #[test]
    fn stale_cancel_expire_schema_and_profile_changes_do_not_return_candidate() {
        for case in 0..5 {
            let mut s = SummaryScheduler::default();
            let (p, mut registry) = profile();
            let i = input();
            let n = Instant::now();
            let t = Duration::from_secs(20);
            s.configure(Duration::from_secs(180), Some(p)).unwrap();
            let w = s
                .prepare(i.clone(), None, &registry, n, t, |_, _| true)
                .unwrap()
                .unwrap();
            let mut current = i.source.clone();
            let mut now = n;
            match case {
                0 => current.source_revision += 1,
                1 => s.cancel_task(&current.project_id, &current.task_id),
                2 => now = n + t,
                3 => registry.profiles[0].revision += 1,
                _ => {}
            }
            let mut raw = w.run(&Peer(AtomicUsize::new(0)));
            if case == 4 {
                raw = Ok(
                    br#"{"title":"fake","overview":"fake","sourceRevision":2,"sourceRevision":2}"#
                        .to_vec(),
                )
            }
            let result = s.finish(w, raw, &current, &registry, now, |_, _| true);
            if case == 4 {
                assert!(result.is_err())
            } else {
                assert!(result.unwrap().is_none())
            }
        }
    }
    #[test]
    fn sqlite_writer_retains_summary_across_reopen_and_does_not_trigger_new_work() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let library = litshop_core::Library::open(temp.path().join("library"))?;
        let base = temp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Study", "Goal")?;
        let ps = project.snapshot()?;
        let control = project.root().join("schedule");
        fs::create_dir(&control)?;
        let mut store = StudyStore::create(&control, "Study", "Goal")?;
        let task = store.add_task(TaskSpec {
            title: "Evidence".into(),
            prompt: "PRIVATE prompt".into(),
            dependencies: vec![],
            parent_id: None,
        })?;
        let other = store.add_task(TaskSpec {
            title: "PRIVATE other task".into(),
            prompt: "PRIVATE other prompt".into(),
            dependencies: vec![],
            parent_id: None,
        })?;
        let revision = store
            .snapshot()?
            .tasks
            .iter()
            .find(|t| t.id == task)
            .unwrap()
            .revision;
        let claim = store
            .claim_ready(1, &BTreeMap::from([(task.clone(), revision)]))?
            .remove(0);
        assert_eq!(claim.task.id, task);
        store.mark_running(&task, &claim.run_id)?;
        // Terminal status remains committed, so reopen doesn't abandon the run.
        store.finish(
            &task,
            &claim.run_id,
            TaskStatus::Succeeded,
            "Observed evidence",
        )?;
        let input = store.summary_input(&project, &ps, &task)?.unwrap();
        assert!(store.summary_input(&project, &ps, &other)?.is_none());
        assert!(!serde_json::to_string(&input)?.contains("PRIVATE"));
        let now = Instant::now();
        let (p, reg) = profile();
        let mut scheduler = SummaryScheduler::default();
        scheduler.configure(Duration::from_secs(180), Some(p))?;
        let work = scheduler
            .prepare(
                input.clone(),
                None,
                &reg,
                now,
                Duration::from_secs(20),
                |_, _| true,
            )?
            .unwrap();
        let raw = work.run(&Peer(AtomicUsize::new(0)));
        let candidate = scheduler
            .finish(work, raw, &input.source, &reg, now, |_, _| true)?
            .unwrap();
        store.commit_task_summary(&project, &ps, candidate, &|| true)?;
        let saved = store.task_summary(&task)?.unwrap();
        assert!(saved.committed_at_ms > 0);
        assert_eq!(saved.source, input.source);
        assert_eq!(
            store.summary_input(&project, &ps, &task)?.unwrap().source,
            input.source
        );
        assert_eq!(store.dashboard()?.task_summaries.len(), 1);
        drop(store);
        let store = StudyStore::open(&control)?;
        assert_eq!(store.task_summary(&task)?.unwrap(), saved);
        assert_eq!(
            store.summary_input(&project, &ps, &task)?.unwrap().source,
            input.source
        );
        let fresh = store.summary_input(&project, &ps, &task)?.unwrap();
        assert!(scheduler
            .prepare(
                fresh,
                Some(&saved),
                &reg,
                now + Duration::from_secs(200),
                Duration::from_secs(20),
                |_, _| true
            )?
            .is_none());
        Ok(())
    }
    #[test]
    fn sqlite_guard_rejects_candidate_after_new_commit_and_never_overwrites() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let library = litshop_core::Library::open(temp.path().join("library"))?;
        let base = temp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Study", "Goal")?;
        let ps = project.snapshot()?;
        let control = project.root().join("schedule");
        fs::create_dir(&control)?;
        let mut store = StudyStore::create(&control, "Study", "Goal")?;
        let task = store.add_task(TaskSpec {
            title: "Evidence".into(),
            prompt: "task".into(),
            dependencies: vec![],
            parent_id: None,
        })?;
        let revision = store.snapshot()?.tasks[0].revision;
        let claim = store
            .claim_ready(1, &BTreeMap::from([(task.clone(), revision)]))?
            .remove(0);
        store.mark_running(&task, &claim.run_id)?;
        let input = store.summary_input(&project, &ps, &task)?.unwrap();
        let (p, reg) = profile();
        let mut scheduler = SummaryScheduler::default();
        scheduler.configure(Duration::from_secs(180), Some(p))?;
        let now = Instant::now();
        let w = scheduler
            .prepare(
                input.clone(),
                None,
                &reg,
                now,
                Duration::from_secs(20),
                |_, _| true,
            )?
            .unwrap();
        let raw = w.run(&Peer(AtomicUsize::new(0)));
        let candidate = scheduler
            .finish(w, raw, &input.source, &reg, now, |_, _| true)?
            .unwrap();
        store.finish(
            &task,
            &claim.run_id,
            TaskStatus::Succeeded,
            "New committed evidence",
        )?;
        assert!(store
            .commit_task_summary(&project, &ps, candidate, &|| true)
            .is_err());
        assert!(store.task_summary(&task)?.is_none());
        let fresh = store.summary_input(&project, &ps, &task)?.unwrap();
        assert!(fresh.source.source_revision > input.source.source_revision);
        let now = now + Duration::from_secs(181);
        let w = scheduler
            .prepare(
                fresh.clone(),
                None,
                &reg,
                now,
                Duration::from_secs(20),
                |_, _| true,
            )?
            .unwrap();
        let raw = w.run(&Peer(AtomicUsize::new(0)));
        let candidate = scheduler
            .finish(w, raw, &fresh.source, &reg, now, |_, _| true)?
            .unwrap();
        assert!(store
            .commit_task_summary(&project, &ps, candidate, &|| false)
            .is_err());
        assert!(store.task_summary(&task)?.is_none());
        Ok(())
    }
}
