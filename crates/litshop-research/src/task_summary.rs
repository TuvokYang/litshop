//! Temporary task-specific summary scheduling. The UI/host owns timers and
//! a reviewed one-shot provider. This module does not launch a commercial
//! model, grant tools, perform I/O, or silently select a profile.
use crate::study_scheduler::{SummaryDispatchRecord, SummaryDispatchStatus, TaskStatus, TodoStatus};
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
pub struct TaskSummarySettings {
    pub profile: TaskSummaryProfile,
    pub interval_seconds: u64,
}
impl TaskSummarySettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.profile.valid() && (180..=300).contains(&self.interval_seconds),
            "invalid task summary settings"
        );
        Ok(())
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
    /// On the first accepted new-format summary this title is fixed for the
    /// logical task, not its individual execution attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permanent_title: Option<String>,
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
    /// New provider output follows the same Unicode limits and plain-text
    /// contract as the existing scheduled-attempt descriptor. Keep validate()
    /// compatible with previously committed larger byte-bounded summaries.
    pub(crate) fn validate_new(&self) -> Result<()> {
        self.validate()?;
        litshop_plugins::lifecycle_wire::TaskDescriptor {
            title: self.title.clone(), summary: self.overview.clone(),
        }.validate()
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
/// the port never receives a tool handler or filesystem path. A production
/// implementation must own, cancel and reap every underlying provider worker
/// before returning, including on failure; returning only an HTTP/ACP result
/// while a detached process stays live is not an eligible port.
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
        summary.validate_new()?;
        ensure!(work.input.permanent_title.as_ref().is_none_or(|title|title==&summary.title),
            "Permanent task title differs");
        Ok(Some(SummaryCandidate(summary)))
    }
}

/// This adapter processes background replies from an explicitly supplied
/// trusted, independently isolated one-shot port on the existing task tick.
/// Stock ACP processes have OS authority and are NOT certified such a port.
/// Passing None is an honest disabled state and never starts a subprocess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryAvailability {
    NotConfigured,
    ProfileUnavailable,
    ProviderUnavailable,
    Ready,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummaryTick {
    pub availability: SummaryAvailability,
    pub pending: usize,
    pub committed: usize,
    pub failed: usize,
}
struct WorkerJob {
    work: SummaryWork,
    dispatch: SummaryDispatchRecord,
    handle: std::thread::JoinHandle<()>,
    rx: std::sync::mpsc::Receiver<Result<Vec<u8>>>,
}
#[derive(Default)]
pub struct SummaryWorker {
    scheduler: SummaryScheduler,
    jobs: BTreeMap<uuid::Uuid, WorkerJob>,
    project_id: Option<String>,
    next_scan: Option<Instant>,
    scan_cursor: usize,
}
impl SummaryWorker {
    pub fn cancel_all(&mut self) {
        self.scheduler.cancel_all();
    }
    pub(crate) fn owned_worker_count(&self)->usize{self.jobs.len()}
    /// Sole runner shutdown/fault reaper: request cancellation, join only
    /// workers that have returned, and (if the writer still healthy) retire
    /// their exact receipts as uncertain. Do not publish any response here.
    /// A blocked worker remains owned and keeps the scheduler lease alive.
    pub(crate) fn reap_cancelled_owned(&mut self,store:&mut crate::study_scheduler::StudyStore,settle:bool)->Result<bool>{
        self.cancel_all();
        let returned=self.jobs.iter().filter(|(_,j)|j.handle.is_finished()).map(|(id,_)|*id).collect::<Vec<_>>();
        let changed=!returned.is_empty();let mut failed=false;
        for id in returned{
            let job=self.jobs.remove(&id).expect("checked returned summary worker");
            let _=job.handle.join();
            if settle&&!failed&&store.retire_joined_summary_dispatch(&job.dispatch).is_err(){failed=true;}
        }
        ensure!(!failed,"Summary shutdown settlement unavailable; exclusive reopen will recover uncertain intents");
        Ok(changed)
    }
    /// Called on the existing authoritative task worker, not from UI render.
    /// Port is injected by the host only after reviewed isolation; it has
    /// model transport but no filesystem, tool, terminal or arbitrary network
    /// API. A normal ACP session is not an acceptable substitute.
    ///
    /// The grant guard must verify the still-live owner scope and exact
    /// profile (including a current profile registry fence) at the journal
    /// publication boundary, without reacquiring the locked project store.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        store: &mut crate::study_scheduler::StudyStore,
        project: &crate::study_project::StudyProject,
        snapshot: &crate::study_project::StudySnapshot,
        registry: &AgentRegistry,
        port: Option<Arc<dyn TaskSummaryPort>>,
        now: Instant,
        guard: impl Fn(&TaskSummaryProfile, &SummarySource) -> bool,
    ) -> Result<SummaryTick> {
        if self.project_id.as_deref() != Some(snapshot.id.as_str()) {
            self.scheduler.cancel_all();
            self.project_id = Some(snapshot.id.clone());
            self.scan_cursor = 0;
            self.next_scan = None;
        }
        let settings = snapshot.summary_settings.as_ref();
        let availability = match settings {
            None => SummaryAvailability::NotConfigured,
            Some(s) if !s.profile.available(registry) => SummaryAvailability::ProfileUnavailable,
            Some(_) if port.is_none() => SummaryAvailability::ProviderUnavailable,
            Some(_) => SummaryAvailability::Ready,
        };
        if let Some(s) = settings {
            s.validate()?;
        }
        let selected = settings.filter(|_| availability == SummaryAvailability::Ready);
        self.scheduler.configure(
            Duration::from_secs(settings.map_or(180, |s| s.interval_seconds)),
            selected.map(|s| s.profile.clone()),
        )?;
        let mut tick = SummaryTick {
            availability,
            pending: 0,
            committed: 0,
            failed: 0,
        };
        for nonce in self.jobs.keys().cloned().collect::<Vec<_>>() {
            let Some(job) = self.jobs.get(&nonce) else {
                continue;
            };
            let source = &job.work.input.source;
            let current = if source.project_id == snapshot.id {
                store
                    .summary_input(project, snapshot, &source.task_id)?
                    .map(|i| i.source)
            } else {
                None
            };
            if now >= job.work.deadline
                || current.as_ref() != Some(source)
                || !guard(&job.work.profile, source)
            {
                job.work.cancelled.store(true, Ordering::Release);
            }
            // Receipt alone is not ownership termination: only join a
            // returned worker before consuming its response/candidate.
            if !job.handle.is_finished(){continue;}
            let job = self.jobs.remove(&nonce).expect("checked worker");
            let joined=job.handle.join().is_ok();
            let response=if joined{job.rx.try_recv().unwrap_or_else(|_|Err(anyhow::anyhow!("summary worker unavailable")))}
                else{Err(anyhow::anyhow!("summary worker failed"))};
            let original = job.work.input.source.clone();
            let profile = job.work.profile.clone();
            let source = current.as_ref().unwrap_or(&original);
            let result =
                self.scheduler
                    .finish(job.work, response, source, registry, now, |p, s| {
                        guard(p, s) && current.is_some()
                    });
            let committed=match result {
                Ok(Some(candidate)) => {
                    // Success consumes this exact durable dispatch in the
                    // same summary event. A stale source/profile cannot publish.
                    match store.commit_dispatched_task_summary(project, snapshot, candidate, &job.dispatch, &|| {
                        guard(&profile, source)
                    }) {
                        Ok(()) => {tick.committed += 1;true},
                        Err(_) => {tick.failed += 1;false},
                    }
                }
                Ok(None) => false,
                Err(_) => {tick.failed += 1;false},
            };
            if !committed&&job.dispatch.source.project_id==snapshot.id {
                // Contact may have happened even when the port failed,
                // cancellation raced, or the valid output became stale.
                // A failed commit/settlement leaves the intent unresolved
                // for exclusive owner recovery, never causes another send.
                store.settle_summary_dispatch(project,snapshot,&job.dispatch,SummaryDispatchStatus::Uncertain)?;
            }
        }
        if let Some((port, _)) = port.zip(selected) {
            // Bounded background threads, per-task single flight. No new
            // worker if the previous port has not acknowledged cancellation.
            let scan_due = self.next_scan.is_none_or(|at| now >= at);
            if !scan_due {
                tick.pending = self.jobs.len();
                return Ok(tick);
            }
            self.next_scan = now.checked_add(Duration::from_secs(2));
            let tasks = store.snapshot()?.tasks;
            let count = tasks.len();
            let mut scanned = 0usize;
            while scanned < count.min(16) {
                let index = (self.scan_cursor + scanned) % count;
                let task = &tasks[index];
                scanned += 1;
                if !eligible(task.status) {
                    continue;
                }
                if self.jobs.len() >= MAX_PENDING {
                    break;
                }
                let Some(input) = store.summary_input(project, snapshot, &task.id)? else {
                    continue;
                };
                let previous = store.task_summary(&task.id)?;
                let Some(work) = self.scheduler.prepare(
                    input,
                    previous.as_ref(),
                    registry,
                    now,
                    Duration::from_secs(90),
                    &guard,
                )?
                else {
                    continue;
                };
                // Journal an inert dispatch intent BEFORE the only worker
                // launch. Reopen/other profile selection cannot replay the
                // same consumed source, even if nothing was committed.
                let dispatch=match store.reserve_summary_dispatch(project,snapshot,&work.nonce.to_string(),work.input(),work.profile(),
                    &||guard(work.profile(),&work.input().source)) {
                    Ok(Some(dispatch))=>dispatch,
                    result=>{
                        let current=work.input.source.clone();
                        let _=self.scheduler.finish(work,Err(anyhow::anyhow!("summary dispatch not reserved")),&current,registry,now,&guard);
                        if result.is_err(){tick.failed+=1;store.snapshot()?;}
                        continue;
                    }
                };
                let worker = work.clone();
                let port = port.clone();
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                match std::thread::Builder::new()
                    .name("task-summary".into())
                    .spawn(move || {
                        let result = worker.run(port.as_ref());
                        let _ = tx.send(result);
                    })
                {
                    Err(_)=>{
                    let current = work.input.source.clone();
                    let _ = self.scheduler.finish(
                        work,
                        Err(anyhow::anyhow!("summary worker launch failed")),
                        &current,
                        registry,
                        now,
                        &guard,
                    );
                    store.settle_summary_dispatch(project,snapshot,&dispatch,SummaryDispatchStatus::NotStarted)?;
                    tick.failed += 1;
                    }
                    Ok(handle)=>{self.jobs.insert(work.nonce, WorkerJob { work, dispatch, handle, rx });}
                }
            }
            if count > 0 {
                self.scan_cursor = (self.scan_cursor + scanned) % count;
            }
        }
        tick.pending = self.jobs.len();
        Ok(tick)
    }
}
impl Drop for SummaryWorker {
    fn drop(&mut self) {
        self.cancel_all();
        // RunnerState retains the exclusive journal and normally drains these
        // on its background reaper. A standalone test/host must never detach
        // an actual provider worker simply by dropping this owner.
        for (_,job) in std::mem::take(&mut self.jobs){let _=job.handle.join();}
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
            permanent_title: None,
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
    fn prospective_summary_unicode_limits_and_fixed_title() -> Result<()> {
        let (p, registry) = profile();
        let title="研".repeat(15)+"🧪";
        let overview="证".repeat(127)+"🧪";
        for (candidate_title,candidate_overview,permanent,accepted) in [
            (title.clone(),overview.clone(),None,true),
            (title.clone(),overview.clone(),Some(title.clone()),true),
            (title.clone()+"研",overview.clone(),None,false),
            (title.clone(),overview.clone()+"证",None,false),
            ("新标题".into(),overview.clone(),Some(title.clone()),false),
        ] {
            let mut scheduler=SummaryScheduler::default();
            scheduler.configure(Duration::from_secs(180),Some(p.clone()))?;
            let mut input=input();input.permanent_title=permanent;
            let now=Instant::now();
            let work=scheduler.prepare(input.clone(),None,&registry,now,Duration::from_secs(20),|_,_|true)?.unwrap();
            let bytes=serde_json::to_vec(&serde_json::json!({"title":candidate_title,"overview":candidate_overview,"sourceRevision":input.source.source_revision}))?;
            let result=scheduler.finish(work,Ok(bytes),&input.source,&registry,now,|_,_|true);
            if accepted {assert!(result?.is_some());}else{assert!(result.is_err());}
        }
        Ok(())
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
            prompt_config:None, title: "Evidence".into(),
            prompt: "PRIVATE prompt".into(),
            dependencies: vec![],
            parent_id: None,
        })?;
        let other = store.add_task(TaskSpec {
            prompt_config:None, title: "PRIVATE other task".into(),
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
        assert_eq!(store.summary_input(&project,&ps,&task)?.unwrap().permanent_title.as_deref(),Some(saved.title.as_str()));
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
            prompt_config:None, title: "Evidence".into(),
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
    #[test]
    fn sole_runner_drop_holds_scheduler_until_summary_worker_returns()->Result<()>{
        use crate::study_runner::StudyRunner;
        struct SlowRetire { entered:AtomicBool, release:AtomicBool }
        impl TaskSummaryPort for SlowRetire {
            fn summarize(&self,_:&SummaryInput,_:&TaskSummaryProfile,cancelled:&AtomicBool)->Result<Vec<u8>>{
                self.entered.store(true,Ordering::Release);
                // Deliberately delay cancellation acknowledgement. The
                // scheduler must retain the exclusive lock, not detach us.
                let deadline=Instant::now()+Duration::from_secs(5);
                while !self.release.load(Ordering::Acquire)&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(5));}
                ensure!(cancelled.load(Ordering::Acquire),"Controlled shutdown did not revoke summary work");
                anyhow::bail!("Controlled worker returned after cancellation")
            }
        }
        let temp=tempfile::tempdir()?;let library=litshop_core::Library::open(temp.path().join("library"))?;
        let base=temp.path().join("projects");fs::create_dir(&base)?;let project=StudyProject::create(&base,library.root(),"Study","Goal")?;
        let (profile,registry)=profile();let ps=project.save_summary_settings(project.snapshot()?.generation,Some(TaskSummarySettings{profile,interval_seconds:180}))?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Study","Goal")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Evidence".into(),prompt:"Authored".into(),dependencies:vec![],parent_id:None})?;
        let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),store.snapshot()?.tasks[0].revision)]))?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Observed milestone")?;
        let mut runner=StudyRunner::new(store,1)?;
        let peer=Arc::new(SlowRetire{entered:AtomicBool::new(false),release:AtomicBool::new(false)});
        assert_eq!(runner.poll_task_summaries(&project,&ps,&registry,Some(peer.clone()),Instant::now(),|_,_|true)?.pending,1);
        let deadline=Instant::now()+Duration::from_secs(2);
        while !peer.entered.load(Ordering::Acquire){ensure!(Instant::now()<deadline,"Summary worker did not enter controlled provider");std::thread::sleep(Duration::from_millis(5));}
        drop(runner); // nonblocking close hands actual worker+Store to reaper
        assert!(StudyStore::open(&control).is_err(),"Writer lease released before summary worker returned");
        peer.release.store(true,Ordering::Release);
        let deadline=Instant::now()+Duration::from_secs(5);
        let store=loop{match StudyStore::open(&control){Ok(s)=>break s,Err(_)=>{ensure!(Instant::now()<deadline,"Summary worker did not release writer after return");std::thread::sleep(Duration::from_millis(10));}}};
        let receipts=store.summary_dispatch_history(&project,&ps,&task,0,10)?;assert_eq!(receipts.len(),1);
        assert_eq!(receipts[0].status,SummaryDispatchStatus::Uncertain);assert!(store.task_summary(&task)?.is_none());
        Ok(())
    }
    #[test]
    fn orphaned_summary_intent_is_terminal_uncertain_and_never_replayed_after_reopen()->Result<()>{
        let temp=tempfile::tempdir()?;
        let library=litshop_core::Library::open(temp.path().join("library"))?;
        let base=temp.path().join("projects");fs::create_dir(&base)?;
        let project=StudyProject::create(&base,library.root(),"Study","Goal")?;
        let (profile,registry)=profile();
        let ps=project.save_summary_settings(project.snapshot()?.generation,Some(TaskSummarySettings{profile:profile.clone(),interval_seconds:180}))?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Study","Goal")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Evidence".into(),prompt:"Exact authored task".into(),dependencies:vec![],parent_id:None})?;
        let revision=store.snapshot()?.tasks[0].revision;
        let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),revision)]))?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Observed milestone")?;
        let input=store.summary_input(&project,&ps,&task)?.unwrap();
        assert!(store.reserve_summary_dispatch(&project,&ps,&id(),&input,&profile,&||false).is_err());
        let dispatch=store.reserve_summary_dispatch(&project,&ps,&id(),&input,&profile,&||true)?.unwrap();
        assert_eq!(dispatch.status,SummaryDispatchStatus::Intent);assert_eq!(dispatch.input_sha256.len(),64);
        assert!(store.reserve_summary_dispatch(&project,&ps,&id(),&input,&profile,&||true)?.is_none());
        // A candidate obtained outside the managed worker cannot consume a
        // reserved source; no successful summary exists at crash time.
        let now=Instant::now();let mut scheduler=SummaryScheduler::default();scheduler.configure(Duration::from_secs(180),Some(profile.clone()))?;
        let work=scheduler.prepare(input.clone(),None,&registry,now,Duration::from_secs(20),|_,_|true)?.unwrap();
        let raw=work.run(&Peer(AtomicUsize::new(0)));
        let candidate=scheduler.finish(work,raw,&input.source,&registry,now,|_,_|true)?.unwrap();
        assert!(store.commit_task_summary(&project,&ps,candidate,&||true).is_err());
        drop(store);
        // An archive copy/inspection retains the original unresolved intent
        // and must not synthesize a recovery event by reading.
        let archive=StudyStore::archive_quiescent(&control)?;
        assert_eq!(archive.summary_dispatch_history(&project,&ps,&task,0,10)?,vec![dispatch.clone()]);drop(archive);
        let mut store=StudyStore::open(&control)?;
        let terminal=store.summary_dispatch_history(&project,&ps,&task,0,10)?.remove(0);
        assert_eq!(terminal.status,SummaryDispatchStatus::Uncertain);assert_eq!(terminal.id,dispatch.id);
        assert!(terminal.updated_sequence>dispatch.updated_sequence);
        assert!(store.settle_summary_dispatch(&project,&ps,&dispatch,SummaryDispatchStatus::NotStarted).is_err());
        assert!(store.reserve_summary_dispatch(&project,&ps,&id(),&input,&profile,&||true)?.is_none());
        let peer=Arc::new(Peer(AtomicUsize::new(0)));let mut worker=SummaryWorker::default();
        let before=store.snapshot()?.revision;
        let tick=worker.tick(&mut store,&project,&ps,&registry,Some(peer.clone()),now,|_,_|true)?;
        assert_eq!(tick.pending,0);assert_eq!(peer.0.load(Ordering::Acquire),0);assert_eq!(store.snapshot()?.revision,before);
        assert!(store.task_summary(&task)?.is_none());
        // No second recovery settlement on the next reopen. Explicit profile
        // reconfiguration does not make this same source safe to replay.
        drop(store);let mut store=StudyStore::open(&control)?;
        assert_eq!(store.summary_dispatch_history(&project,&ps,&task,0,10)?,vec![terminal.clone()]);
        let (second_profile,second_registry)=self::profile();
        let ps2=project.save_summary_settings(ps.generation,Some(TaskSummarySettings{profile:second_profile.clone(),interval_seconds:180}))?;
        let source2=store.summary_input(&project,&ps2,&task)?.unwrap();
        assert_eq!(source2.source.source_revision,input.source.source_revision);
        assert!(store.reserve_summary_dispatch(&project,&ps2,&id(),&source2,&second_profile,&||true)?.is_none());
        // A genuinely new attempt yields a different source. Actual port
        // failure settles the new intent as uncertain, not as a fake result.
        struct FailPeer(AtomicUsize);
        impl TaskSummaryPort for FailPeer {
            fn summarize(&self,_:&SummaryInput,_:&TaskSummaryProfile,_:&AtomicBool)->Result<Vec<u8>>{
                self.0.fetch_add(1,Ordering::AcqRel);anyhow::bail!("Controlled provider failure")
            }
        }
        store.retry(&task,store.snapshot()?.tasks[0].revision,"Explicit retry")?;
        let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),store.snapshot()?.tasks[0].revision)]))?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"New observed milestone")?;
        let fail=Arc::new(FailPeer(AtomicUsize::new(0)));let mut worker=SummaryWorker::default();
        assert_eq!(worker.tick(&mut store,&project,&ps2,&second_registry,Some(fail.clone()),Instant::now(),|_,_|true)?.pending,1);
        let mut settled=false;
        for _ in 0..200 {
            let tick=worker.tick(&mut store,&project,&ps2,&second_registry,Some(fail.clone()),Instant::now(),|_,_|true)?;
            if tick.failed==1 {settled=true;break;}
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(settled);assert_eq!(fail.0.load(Ordering::Acquire),1);
        let history=store.summary_dispatch_history(&project,&ps2,&task,0,10)?;
        assert_eq!(history.len(),2);assert_eq!(history[0],terminal);assert_eq!(history[1].status,SummaryDispatchStatus::Uncertain);
        assert!(history[1].source.source_revision>history[0].source.source_revision);assert!(store.task_summary(&task)?.is_none());
        Ok(())
    }
    #[test]
    fn existing_tick_with_reviewed_worker_commits_and_persists_settings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let library = litshop_core::Library::open(temp.path().join("library"))?;
        let base = temp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Study", "Goal")?;
        let initial = project.snapshot()?;
        assert!(initial.summary_settings.is_none());
        let (profile, registry) = profile();
        assert!(project
            .save_summary_settings(
                initial.generation,
                Some(TaskSummarySettings {
                    profile: profile.clone(),
                    interval_seconds: 1
                })
            )
            .is_err());
        let ps = project.save_summary_settings(
            initial.generation,
            Some(TaskSummarySettings {
                profile: profile.clone(),
                interval_seconds: 180,
            }),
        )?;
        assert_eq!(project.snapshot()?.summary_settings, ps.summary_settings);
        assert!(project
            .save_summary_settings(initial.generation, None)
            .is_err());
        let control = project.root().join("schedule");
        fs::create_dir(&control)?;
        let mut store = StudyStore::create(&control, "Study", "Goal")?;
        let task = store.add_task(TaskSpec {
            prompt_config:None, title: "Evidence".into(),
            prompt: "PRIVATE prompt".into(),
            dependencies: vec![],
            parent_id: None,
        })?;
        let revision = store.snapshot()?.tasks[0].revision;
        let claimed = store
            .claim_ready(1, &BTreeMap::from([(task.clone(), revision)]))?
            .remove(0);
        store.mark_running(&task, &claimed.run_id)?;
        store.finish(&task, &claimed.run_id, TaskStatus::Succeeded, "Milestone")?;
        let mut worker = SummaryWorker::default();
        let now = Instant::now();
        let report = worker.tick(&mut store, &project, &ps, &registry, None, now, |_, _| true)?;
        assert_eq!(
            report.availability,
            SummaryAvailability::ProviderUnavailable
        );
        assert_eq!(report.pending, 0);
        assert!(store.summary_dispatch_history(&project,&ps,&task,0,10)?.is_empty());
        assert!(store.task_summary(&task)?.is_none());
        let peer = Arc::new(Peer(AtomicUsize::new(0)));
        let selected =
            |p: &TaskSummaryProfile, s: &SummarySource| p == &profile && s.task_id == task;
        assert_eq!(
            worker
                .tick(
                    &mut store,
                    &project,
                    &ps,
                    &registry,
                    Some(peer.clone()),
                    now,
                    selected
                )?
                .pending,
            1
        );
        let mut complete = false;
        for _ in 0..200 {
            let tick = worker.tick(
                &mut store,
                &project,
                &ps,
                &registry,
                Some(peer.clone()),
                Instant::now(),
                selected,
            )?;
            if tick.committed == 1 {
                complete = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            complete,
            "summary worker must publish via the live task writer"
        );
        assert_eq!(peer.0.load(Ordering::Acquire), 1);
        let result = store.task_summary(&task)?.unwrap();
        assert_eq!(result.title, "Literature check");
        assert_eq!(result.overview, "Reviewed task milestones");
        let dispatches=store.summary_dispatch_history(&project,&ps,&task,0,10)?;
        assert_eq!(dispatches.len(),1);assert_eq!(dispatches[0].status,SummaryDispatchStatus::Committed);
        assert_eq!(dispatches[0].source,result.source);assert_eq!(dispatches[0].profile,result.profile);
        assert!(dispatches[0].updated_sequence>dispatches[0].intent_sequence);
        worker.tick(
            &mut store,
            &project,
            &ps,
            &registry,
            Some(peer.clone()),
            now + Duration::from_secs(181),
            selected,
        )?;
        assert_eq!(peer.0.load(Ordering::Acquire), 1);
        let cleared = project.save_summary_settings(ps.generation, None)?;
        assert_eq!(
            worker
                .tick(
                    &mut store,
                    &project,
                    &cleared,
                    &registry,
                    Some(peer),
                    Instant::now(),
                    selected
                )?
                .availability,
            SummaryAvailability::NotConfigured
        );
        assert_eq!(store.task_summary(&task)?.unwrap(), result);
        Ok(())
    }
}
