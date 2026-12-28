//! Bounded synchronous coalescing of already-queued read-only audit records.
//! A record is NEVER acknowledged before its FULL SQLite transaction commits.
//! OAuth state and mutation audits remain separately atomic on Store.
use super::*;
use anyhow::ensure;
use rusqlite::{Connection, TransactionBehavior};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

const MAX_BATCH: usize = 16;
const QUEUE_BOUND: usize = 32; // active HTTP requests <=16
const ACK_TIMEOUT: Duration = Duration::from_secs(15);

/// Serialize the two in-process SQLite writer connections, with priority for
/// pending primary (OAuth/revoke/native mutation) transactions. Group workers
/// never acquire the authorization mutex, so primary auth->gate ordering is
/// acyclic. No gate is held across receipt delivery.
#[derive(Default)]
pub(crate) struct WriteGate {
    state: Mutex<GateState>,
    ready: std::sync::Condvar,
}
#[derive(Default)]
struct GateState {
    active: bool,
    primary_waiters: usize,
}
pub(crate) struct WriteLease<'a>(&'a WriteGate);
impl WriteGate {
    pub(crate) fn enter(&self, primary: bool) -> Result<WriteLease<'_>> {
        let mut s = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("audit writer gate unavailable"))?;
        if primary {
            s.primary_waiters += 1;
        }
        while s.active || (!primary && s.primary_waiters > 0) {
            s = self
                .ready
                .wait(s)
                .map_err(|_| anyhow::anyhow!("audit writer gate unavailable"))?;
        }
        if primary {
            s.primary_waiters -= 1;
        }
        s.active = true;
        Ok(WriteLease(self))
    }
}
impl Drop for WriteLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.state.lock() {
            s.active = false;
            self.0.ready.notify_all();
        }
    }
}

struct Job {
    client: String,
    event: String,
    outcome: String,
    scope: String,
    ack: SyncSender<bool>,
}
#[derive(Clone)]
pub(crate) struct GroupAudit {
    sender: Arc<Mutex<Option<SyncSender<Job>>>>,
    faulted: Arc<AtomicBool>,
    #[cfg(test)]
    stats: Arc<GroupStats>,
}
#[cfg(test)]
#[derive(Default)]
pub(crate) struct GroupStats {
    pub commits: AtomicUsize,
    pub records: AtomicUsize,
    pub max_batch: AtomicUsize,
}
impl GroupAudit {
    pub(crate) fn start(
        conn: Connection,
        faulted: Arc<AtomicBool>,
        gate: Arc<WriteGate>,
    ) -> Result<Self> {
        #[cfg(test)]
        {
            Self::start_inner(conn, faulted, gate, None)
        }
        #[cfg(not(test))]
        {
            Self::start_inner(conn, faulted, gate)
        }
    }
    fn start_inner(
        mut conn: Connection,
        faulted: Arc<AtomicBool>,
        gate: Arc<WriteGate>,
        #[cfg(test)] before_drain: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_BOUND);
        let thread_fault = faulted.clone();
        #[cfg(test)]
        let stats = Arc::new(GroupStats::default());
        #[cfg(test)]
        let thread_stats = stats.clone();
        thread::Builder::new()
            .name("lit-mcp-durable-audit".into())
            .spawn(move || {
                // A panic or unexpected worker exit must not turn into
                // successful unaudited access.
                struct FailOnDrop(Arc<AtomicBool>);
                impl Drop for FailOnDrop {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::Release);
                    }
                }
                let _fail_on_exit = FailOnDrop(thread_fault.clone());
                while let Ok(first) = receiver.recv() {
                    let mut jobs = Vec::with_capacity(MAX_BATCH);
                    jobs.push(first);
                    #[cfg(test)]
                    if let Some(hook) = &before_drain {
                        hook();
                    }
                    // No batch timer: a singleton proceeds immediately.
                    // Requests already waiting while the prior transaction
                    // commits can share the next FULL commit.
                    while jobs.len() < MAX_BATCH {
                        match receiver.try_recv() {
                            Ok(job) => jobs.push(job),
                            Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                        }
                    }
                    let result = if thread_fault.load(Ordering::Acquire) {
                        Err(anyhow::anyhow!("audit writer unavailable"))
                    } else {
                        gate.enter(false).and_then(|_lease| {
                            ensure!(
                                !thread_fault.load(Ordering::Acquire),
                                "read audit unavailable"
                            );
                            commit_batch(&mut conn, &jobs)
                        })
                    };
                    if result.is_err() {
                        thread_fault.store(true, Ordering::Release);
                    }
                    #[cfg(test)]
                    if result.is_ok() {
                        thread_stats.commits.fetch_add(1, Ordering::Relaxed);
                        thread_stats
                            .records
                            .fetch_add(jobs.len(), Ordering::Relaxed);
                        thread_stats
                            .max_batch
                            .fetch_max(jobs.len(), Ordering::Relaxed);
                    }
                    // On a transaction failure every affected request is
                    // denied. Never report a partially committed batch.
                    let committed = result.is_ok();
                    for job in jobs {
                        let _ = job.ack.send(committed);
                    }
                }
            })?;
        Ok(Self {
            sender: Arc::new(Mutex::new(Some(sender))),
            faulted,
            #[cfg(test)]
            stats,
        })
    }
    fn enqueue(
        &self,
        client: &str,
        event: &str,
        outcome: &str,
        scope: &str,
    ) -> Result<Receiver<bool>> {
        ensure!(
            !self.faulted.load(Ordering::Acquire),
            "read audit unavailable"
        );
        ensure!(
            client.len() <= 128 && event.len() <= 64 && outcome.len() <= 64 && scope.len() <= 16384,
            "read audit record exceeds budget"
        );
        let (ack, receiver) = mpsc::sync_channel(1);
        let job = Job {
            client: client.to_owned(),
            event: event.to_owned(),
            outcome: outcome.to_owned(),
            scope: scope.to_owned(),
            ack,
        };
        let queued = self
            .sender
            .lock()
            .map_err(|_| {
                self.faulted.store(true, Ordering::Release);
                anyhow::anyhow!("read audit queue lock unavailable")
            })?
            .as_ref()
            .is_some_and(|sender| sender.try_send(job).is_ok());
        if !queued {
            // This should not occur with the 16-request admission limit.
            // Fail closed rather than discard a required audit intention.
            self.faulted.store(true, Ordering::Release);
            bail!("read audit queue unavailable");
        }
        Ok(receiver)
    }
    pub(crate) fn append(
        &self,
        client: &str,
        event: &str,
        outcome: &str,
        scope: &str,
    ) -> Result<()> {
        let queued = phase!(
            "audit_group_enqueue",
            self.enqueue(client, event, outcome, scope)
        )?;
        match phase!("audit_group_wait", queued.recv_timeout(ACK_TIMEOUT)) {
            Ok(true) if !self.faulted.load(Ordering::Acquire) => Ok(()),
            _ => {
                self.faulted.store(true, Ordering::Release);
                bail!("read audit durable acknowledgement unavailable")
            }
        }
    }
    pub(crate) fn is_faulted(&self) -> bool {
        self.faulted.load(Ordering::Acquire)
    }
    pub(crate) fn close(&self) {
        if let Ok(mut sender) = self.sender.lock() {
            sender.take();
        }
    }
    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize, usize) {
        (
            self.stats.commits.load(Ordering::Relaxed),
            self.stats.records.load(Ordering::Relaxed),
            self.stats.max_batch.load(Ordering::Relaxed),
        )
    }
}
fn commit_batch(conn: &mut Connection, jobs: &[Job]) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // SQLite serializes this transaction with OAuth state+audit transactions
    // on the primary connection. The same append/trim policy applies per row.
    for j in jobs {
        Store::append_audit(&tx, &j.client, &j.event, &j.outcome, &j.scope)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const ISSUER: &str = "http://127.0.0.1:38451";
    fn store(td: &Path) -> (PathBuf, PathBuf, Store) {
        let root = td.join("library");
        fs::create_dir_all(&root).unwrap();
        let base = td.join("auth");
        let s = Store::open(&base, &root, ISSUER).unwrap();
        (root, base, s)
    }
    fn gated(s: &Store) -> (GroupAudit, mpsc::Receiver<()>, mpsc::SyncSender<()>) {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (go_tx, go_rx) = mpsc::sync_channel(1);
        let once = AtomicBool::new(false);
        let go_rx = Mutex::new(go_rx);
        let gate = Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                ready_tx.send(()).unwrap();
                go_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
        });
        let g = GroupAudit::start_inner(
            s.group_connection().unwrap(),
            s.read_fault_handle(),
            s.write_gate_handle(),
            Some(gate),
        )
        .unwrap();
        (g, ready_rx, go_tx)
    }
    #[test]
    fn primary_waiter_gets_next_writer_lease_before_read_group() {
        let gate = Arc::new(WriteGate::default());
        let current = gate.enter(false).unwrap();
        let (primary_tx, primary_rx) = mpsc::sync_channel(1);
        let (primary_release_tx, primary_release_rx) = mpsc::sync_channel(1);
        let p = gate.clone();
        let primary = thread::spawn(move || {
            let _lease = p.enter(true).unwrap();
            primary_tx.send(()).unwrap();
            primary_release_rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        });
        let until = Instant::now() + Duration::from_secs(10);
        while gate.state.lock().unwrap().primary_waiters == 0 {
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        let (group_tx, group_rx) = mpsc::sync_channel(1);
        let g = gate.clone();
        let group = thread::spawn(move || {
            let _lease = g.enter(false).unwrap();
            group_tx.send(()).unwrap();
        });
        drop(current);
        primary_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(
            group_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        primary_release_tx.send(()).unwrap();
        group_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        primary.join().unwrap();
        group.join().unwrap();
    }
    #[test]
    fn queued_reads_share_full_commit_and_preserve_trim_and_order() {
        let td = tempfile::tempdir().unwrap();
        let (_, _, s) = store(td.path());
        s.seed_full_audit_for_profile().unwrap();
        let (g, ready, go) = gated(&s);
        let mut acks = vec![g
            .enqueue("c1", "search_library", "request", READ_SCOPE)
            .unwrap()];
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        for client in ["c2", "c3", "c4"] {
            acks.push(
                g.enqueue(client, "search_library", "request", READ_SCOPE)
                    .unwrap(),
            );
        }
        assert!(matches!(acks[0].try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(
            s.profile_event_count("search_library", "request").unwrap(),
            0
        );
        go.send(()).unwrap();
        for ack in acks {
            assert!(ack.recv_timeout(Duration::from_secs(10)).unwrap());
        }
        assert_eq!(g.stats(), (1, 4, 4));
        assert_eq!(s.profile_audit_count().unwrap(), 10000);
        let rows = s.audits(4).unwrap();
        assert_eq!(
            rows.iter()
                .map(|a| a.client_id.as_str())
                .collect::<Vec<_>>(),
            vec!["c4", "c3", "c2", "c1"]
        );
        assert_eq!(s.profile_integrity().unwrap(), "ok");
        g.close();
    }
    #[test]
    fn batch_failure_rolls_back_every_record_and_faults_service() {
        let td = tempfile::tempdir().unwrap();
        let (_, _, s) = store(td.path());
        let conn = s.group_connection().unwrap();
        conn.execute_batch("CREATE TRIGGER deny_second BEFORE INSERT ON audit WHEN NEW.client_id='deny' BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();
        drop(conn);
        let (g, ready, go) = gated(&s);
        let first = g
            .enqueue("first", "search_library", "request", READ_SCOPE)
            .unwrap();
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = g
            .enqueue("deny", "search_library", "request", READ_SCOPE)
            .unwrap();
        let third = g
            .enqueue("third", "search_library", "request", READ_SCOPE)
            .unwrap();
        go.send(()).unwrap();
        for ack in [first, second, third] {
            assert!(!ack.recv_timeout(Duration::from_secs(10)).unwrap());
        }
        assert!(s.read_faulted());
        assert_eq!(g.stats(), (0, 0, 0));
        assert_eq!(s.profile_audit_count().unwrap(), 0);
        assert!(g
            .append("later", "search_library", "request", READ_SCOPE)
            .is_err());
        assert_eq!(s.profile_integrity().unwrap(), "ok");
        g.close();
    }
    #[test]
    fn group_abrupt_exit_child() {
        let Some(td) = std::env::var_os("LIT_MCP_GROUP_CRASH_TEST_DIR") else {
            return;
        };
        let (_, _, s) = store(Path::new(&td));
        let (g, ready, go) = gated(&s);
        let a = g
            .enqueue("first", "search_library", "request", READ_SCOPE)
            .unwrap();
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let b = g
            .enqueue("second", "get_item", "request", READ_SCOPE)
            .unwrap();
        go.send(()).unwrap();
        assert!(a.recv_timeout(Duration::from_secs(10)).unwrap());
        assert!(b.recv_timeout(Duration::from_secs(10)).unwrap());
        assert_eq!(g.stats(), (1, 2, 2));
        // Deliberately bypass both SQLite connection drops and checkpoints.
        std::process::exit(0);
    }
    #[test]
    fn acknowledged_group_survives_abrupt_process_exit() {
        let td = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audit_group::tests::group_abrupt_exit_child",
                "--nocapture",
            ])
            .env("LIT_MCP_GROUP_CRASH_TEST_DIR", td.path())
            .status()
            .unwrap();
        assert!(status.success());
        let (_, _, s) = store(td.path());
        assert_eq!(
            s.profile_event_count("search_library", "request").unwrap(),
            1
        );
        assert_eq!(s.profile_event_count("get_item", "request").unwrap(), 1);
        assert_eq!(s.profile_integrity().unwrap(), "ok");
    }
}
