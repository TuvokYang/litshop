//! Internal only: derive historical attempt and delegation receipts in the
//! same verified SQLite read transaction as the canonical scheduler dashboard.
//! No second replay, no raw Action payload crosses the application boundary.
use super::*;

#[derive(Clone)]
pub(crate) struct RecordedDelegation {
    pub event_revision:u64,
    pub parent_task_id:String,
    pub parent_attempt_id:String,
}
#[derive(Clone)]
pub(crate) struct ProgressAttempt {
    pub task_id:String,
    pub attempt_id:String,
    pub claim_revision:u64,
    pub claimed_ms:u64,
    pub started_ms:Option<u64>,
    pub ended_ms:Option<u64>,
    pub status:TaskStatus,
    pub agent:Option<AttemptAgentReceipt>,
}
pub(crate) struct ProgressCapture {
    pub dashboard:StudyDashboard,
    pub stamp:(u64,String),
    pub attempts:Vec<ProgressAttempt>,
    pub delegations:BTreeMap<String,RecordedDelegation>,
    pub events:Vec<ProgressEvent>,
    pub events_discarded_through:u64,
    /// Actual current source revision for each task with a stored summary.
    pub summary_source_revisions:BTreeMap<String,u64>,
    pub coordinator:Option<CoordinatorProgress>,
    pub coordinator_actors:Vec<CoordinatorActor>,
}
impl StudyScheduleBinding {
    pub(super) fn read_only_connection(&self)->Result<Connection>{
        self.current()?;
        let connection=Connection::open_with_flags(self.root.join(DB),
            OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(Duration::from_millis(500))?;
        connection.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;")?;
        let mode:String=connection.query_row("PRAGMA journal_mode",[],|r|r.get(0))?;
        ensure!(mode.eq_ignore_ascii_case("delete"),"Unsupported scheduler journal mode");
        Ok(connection)
    }
    pub(crate) fn capture_progress(&self)->Result<ProgressCapture>{
        let mut connection=self.read_only_connection()?;
        let tx=connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut attempts=BTreeMap::<String,ProgressAttempt>::new();
        let mut delegations=BTreeMap::new();
        let mut events=progress_events::EventCapture::default();
        let mut coordinator_actors=Vec::new();
        let (projection,head)=load_projection_observing(&tx,|action,seq,time|{
            // All events have already passed the same canonical transition
            // validation and hash-chain checks. Capture only bounded metadata,
            // not prompts, output, owner inbox, or arbitrary event payloads.
            events.observe(action,seq,time)?;
            match action{
                Action::Coordinator{operation:coordinator::CoordinatorEvent::Activate{actor,..}}=>{
                    if coordinator_actors.len()<=1024{coordinator_actors.push(actor.clone());}
                }
                Action::Delegate{id,spec,parent_run,..}=>{
                    let parent=spec.parent_id.clone().context("Delegation parent unavailable")?;
                    ensure!(delegations.insert(id.clone(),RecordedDelegation{
                        event_revision:seq,parent_task_id:parent,parent_attempt_id:parent_run.clone(),
                    }).is_none(),"Duplicate delegation provenance");
                }
                Action::Claim{id,run,..}=>{
                    ensure!(attempts.insert(run.clone(),ProgressAttempt{task_id:id.clone(),attempt_id:run.clone(),
                        claim_revision:seq,claimed_ms:time,started_ms:None,ended_ms:None,status:TaskStatus::Claimed,agent:None
                    }).is_none(),"Duplicate attempt provenance");
                }
                Action::Running{id,run,agent,..}=>{
                    let attempt=attempts.get_mut(run).context("Attempt claim unavailable")?;
                    ensure!(&attempt.task_id==id&&attempt.status==TaskStatus::Claimed,"Attempt start differs from claim");
                    attempt.started_ms=Some(time);attempt.status=TaskStatus::Running;attempt.agent=agent.clone();
                }
                Action::Finish{id,run,..}|Action::Recover{id,run}=>{
                    let attempt=attempts.get_mut(run).context("Attempt claim unavailable")?;
                    ensure!(&attempt.task_id==id&&attempt.status.is_active(),"Attempt terminal differs from claim");
                    attempt.ended_ms=Some(time);
                    attempt.status=match action{Action::Finish{status,..}=>*status,_=>TaskStatus::Interrupted};
                }
                _=>{}
            }
            Ok(())
        })?;
        tx.commit()?;
        self.current()?;
        let mut attempts=attempts.into_values().collect::<Vec<_>>();
        attempts.sort_unstable_by_key(|a|std::cmp::Reverse(a.claim_revision));
        let (events,events_discarded_through)=events.finish();
        let summary_source_revisions=projection.tasks.iter().filter_map(|(id,record)|
            record.summary.as_ref().map(|_|(id.clone(),record.summary_source_revision))).collect();
        Ok(ProgressCapture{dashboard:projection.dashboard(),stamp:(head.seq,head.digest),attempts,delegations,events,events_discarded_through,summary_source_revisions,coordinator:projection.coordinator.main.clone(),coordinator_actors})
    }
    /// Lightweight publication fence against a newer committed journal head.
    /// The actual frozen rows were verified by capture_progress. A changed
    /// root, lock, DB or head requires a new view, never a stale page rebind.
    pub(crate) fn progress_head_matches(&self,expected:&(u64,String))->Result<bool>{
        let mut connection=self.read_only_connection()?;
        let tx=connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let head=read_head(&tx)?;
        tx.commit()?;
        self.current()?;
        Ok(head.seq==expected.0&&head.digest==expected.1)
    }
}
