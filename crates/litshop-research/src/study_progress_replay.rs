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
    // Retain only bounded identity/fingerprint in the general dashboard
    // freeze. Never collect every attempt's report body in a progress view.
    completion:Option<CompletionIndex>,
    completion_conflict:bool,
}
#[derive(Clone)]
struct CompletionIndex { sequence:u64,committed_ms:u64,event_index:u32,action_sha256:String }
fn completion_fingerprint(action:&Action)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(action)?)))
}
fn checked_completion(report:&litshop_plugins::lifecycle_wire::CompletionReport)->Result<()>{
    let value=serde_json::to_value(report)?;
    ensure!(serde_json::to_vec(&value)?.len()<=32*1024,"Completion receipt exceeds bound");
    ensure!(matches!(litshop_plugins::lifecycle_wire::parse("complete",&value)?,
        litshop_plugins::lifecycle_wire::LifecycleCall::Complete(r) if r==*report),"Invalid retained lifecycle completion");
    Ok(())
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
    pub handoffs:Vec<HandoffProgressSummary>,
    pub claims:Vec<crate::claim_assessment::ClaimAssessmentRecord>,
    pub graph_pins:BTreeMap<String,SavedTaskGraphPin>,
    pub graph_scope:Option<GraphControlScopeRecord>,
    pub pending_graph_proposals:BTreeMap<(String,u64),Vec<crate::research_progress_service::GraphProposalSummary>>,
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
                        claim_revision:seq,claimed_ms:time,started_ms:None,ended_ms:None,status:TaskStatus::Claimed,agent:None,completion:None,completion_conflict:false
                    }).is_none(),"Duplicate attempt provenance");
                }
                Action::Running{id,run,agent,..}=>{
                    let attempt=attempts.get_mut(run).context("Attempt claim unavailable")?;
                    ensure!(&attempt.task_id==id&&attempt.status==TaskStatus::Claimed,"Attempt start differs from claim");
                    attempt.started_ms=Some(time);attempt.status=TaskStatus::Running;attempt.agent=agent.clone();
                }
                Action::Lifecycle{id,run,index,event:crate::lifecycle_tools::LifecycleEvent::Completion{report}}=>{
                    let attempt=attempts.get_mut(run).context("Completion attempt claim unavailable")?;
                    ensure!(&attempt.task_id==id&&attempt.status==TaskStatus::Running,"Completion source differs from running attempt");
                    // The normal handler records at most one terminal
                    // completion. Do not choose a plausible one from an
                    // ambiguous or malformed historical prefix.
                    if attempt.completion.is_some()||attempt.completion_conflict||checked_completion(report).is_err(){
                        attempt.completion=None;attempt.completion_conflict=true;
                    }else{
                        attempt.completion=Some(CompletionIndex{sequence:seq,committed_ms:time,event_index:*index,action_sha256:completion_fingerprint(action)?});
                    }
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
        let graph_pins=projection.tasks.iter().filter_map(|(id,r)|r.graph_pin.clone().map(|pin|(id.clone(),pin))).collect();
        let graph_scope=projection.graph_control_scope.clone();
        let mut pending_graph_proposals=BTreeMap::new();
        for r in projection.graph_proposals.values().filter(|r|r.state==GraphProposalState::Pending){
            pending_graph_proposals.entry((r.project_id.clone(),r.project_generation)).or_insert_with(Vec::new).push(crate::research_progress_service::GraphProposalSummary{
                sequence:r.sequence,source_turn:r.source_turn,base_revision:r.request.base_revision,
                edit_count:r.request.edits.len(),pin_count:r.pin_requests.len(),
            });
        }
        let mut claims=projection.claims.values().cloned().collect::<Vec<_>>();claims.sort_unstable_by_key(|r|r.created_seq);
        Ok(ProgressCapture{claims,graph_pins,graph_scope,pending_graph_proposals,dashboard:projection.dashboard(),stamp:(head.seq,head.digest),attempts,delegations,events,events_discarded_through,summary_source_revisions,coordinator:projection.coordinator.main.clone(),coordinator_actors,handoffs:projection.handoff_progress_summaries()?})
    }
    /// Read exactly one selected completion event by its verified sequence.
    /// The general progress replay retained only a canonical fingerprint, not
    /// the report or unrelated journal payloads. Read in one query-only
    /// transaction with the same captured head, and compare the exact action
    /// fingerprint and row checksum to the verified immutable witness.
    pub(crate) fn task_completion(&self,attempt:&ProgressAttempt,stamp:&(u64,String))->Result<Option<crate::task_history::TaskCompletionReceipt>>{
        if attempt.completion_conflict||attempt.started_ms.is_none()||attempt.ended_ms.is_none()||
            !matches!(attempt.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted){
            return Ok(None);
        }
        let Some(index)=&attempt.completion else{return Ok(None)};
        ensure!(index.sequence>attempt.claim_revision&&index.sequence<=stamp.0&&index.committed_ms>0,"Completion witness sequence unavailable");
        let mut connection=self.read_only_connection()?;
        let tx=connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let head=read_head(&tx)?;
        ensure!(head.seq==stamp.0&&head.digest==stamp.1,"Completion journal head changed");
        let (time,body,previous,digest):(u64,String,String,String)=tx.query_row(
            "SELECT time,body,previous,digest FROM scheduler_events WHERE seq=?1 AND length(CAST(body AS BLOB))<=?2",
            params![index.sequence,MAX_EVENT as u64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        ensure!(time==index.committed_ms&&body.len()<=MAX_EVENT&&digest==hash(index.sequence,time,&previous,&body),"Completion journal row changed");
        let action:Action=serde_json::from_str(&body)?;
        ensure!(completion_fingerprint(&action)?==index.action_sha256,"Completion action changed since canonical replay");
        let Action::Lifecycle{id,run,index:event_index,event:crate::lifecycle_tools::LifecycleEvent::Completion{report}}=action else{
            anyhow::bail!("Verified completion action no longer available")
        };
        ensure!(id==attempt.task_id&&run==attempt.attempt_id&&event_index==index.event_index,"Completion attempt identity changed");
        checked_completion(&report)?;
        tx.commit()?;self.current()?;
        Ok(Some(crate::task_history::TaskCompletionReceipt{
            tool_name:"complete".into(),task_id:id,attempt_id:run,claim_revision:attempt.claim_revision,
            journal_sequence:index.sequence,committed_ms:time,report,
            duplicate_assistant_epoch:None,duplicate_assistant_turn:None,actual_timing:None,
        }))
    }
    /// Resolve just the immutable original payload, against the same
    /// captured journal head and canonical payload fingerprint.
    pub(crate) fn handoff_payload(&self,row:&HandoffProgressSummary,stamp:&(u64,String))->Result<HandoffSubmission>{
        ensure!(row.sequence>0&&row.sequence<=stamp.0,"Handoff witness outside captured journal");
        let mut connection=self.read_only_connection()?;
        let tx=connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let head=read_head(&tx)?;
        ensure!(head.seq==stamp.0&&head.digest==stamp.1,"Handoff journal head changed");
        let (time,body,previous,digest):(u64,String,String,String)=tx.query_row(
            "SELECT time,body,previous,digest FROM scheduler_events WHERE seq=?1 AND length(CAST(body AS BLOB))<=?2",
            params![row.sequence,MAX_EVENT as u64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        ensure!(time==row.created_ms&&body.len()<=MAX_EVENT&&digest==hash(row.sequence,time,&previous,&body),"Handoff journal row changed");
        let action:Action=serde_json::from_str(&body)?;
        let submission=match action{
            Action::Handoff{operation:handoff::HandoffEvent::Enqueue{id,project_id,project_generation,submission,route}}=>{
                ensure!(row.owner_replacement.is_none()&&id==row.event_id&&project_id==row.project_id&&project_generation==row.project_generation&&row.matches_payload(&submission,&route)?,"Handoff source differs from captured record");
                submission
            },
            Action::TaskReplacement{operation}=>operation.into_verified_handoff(row)?,
            _=>anyhow::bail!("Verified handoff source event unavailable"),
        };
        tx.commit()?;self.current()?;Ok(submission)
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

impl StudyScheduleBinding{
    /// Validate all detached historical manual source bindings in a single
    /// full hash-chain read. Reconstruct only the needed historical prefix;
    /// the source can predate a later retry/invalidated task revision.
    pub(crate) fn verify_manual_sources(&self,project_id:&str,current_generation:u64,
        sources:&[crate::agent_chat_catalog::ManualTaskSource])->Result<Vec<crate::archive_history::ManualEpochFence>>{
        if sources.is_empty(){return Ok(vec![])}
        ensure!(sources.len()<=4096,"Manual source archive count exceeds bound");
        let mut needed=BTreeMap::<u64,Vec<&crate::agent_chat_catalog::ManualTaskSource>>::new();
        for s in sources{
            ensure!(s.project_id==project_id&&s.project_generation>0&&s.project_generation<=current_generation,
                "Manual source project generation differs");
            needed.entry(s.task_revision).or_default().push(s);
        }
        let max=*needed.keys().next_back().unwrap();
        let mut prefix=Projection::default();
        let mut claims=BTreeMap::<(String,String),u64>::new();
        let mut epochs=vec![];
        let mut db=self.read_only_connection()?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let (_,head)=load_projection_observing(&tx,|a,seq,time|{
            if seq>max{return Ok(())}
            prefix.apply(seq,a,false)?;prefix.observe_time(a,time);
            if let Action::Claim{id,run,..}=a{claims.insert((id.clone(),run.clone()),seq);}
            if let Some(rows)=needed.remove(&seq){
                for s in rows{
                    let r=prefix.tasks.get(&s.task_id).context("Archived manual task source missing")?;
                    ensure!(r.task.revision==s.task_revision&&r.task.status==s.status&&r.task.active_run.is_none()
                        &&matches!(s.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Invalidated)
                        &&r.timeline.last_run==s.attempt_id,"Archived manual terminal source differs");
                    let claim=s.attempt_id.as_ref().and_then(|id|claims.get(&(s.task_id.clone(),id.clone())).copied());
                    ensure!(claim==s.attempt_claim_revision,"Archived manual source claim revision differs");
                    if let Some(agent)=&r.timeline.last_agent{
                        if let Some(role)=&agent.role{
                            ensure!(role.project_id==s.project_id&&role.project_generation<=s.project_generation,"Manual source attempt has foreign scope");
                        }
                    }
                    if s.source_epoch.is_some(){
                        let started_ms=r.timeline.started_ms.context("Original manual source has no observed attempt start")?;
                        let ended_ms=r.timeline.ended_ms.context("Original manual source has no observed attempt end")?;
                        ensure!(ended_ms>=started_ms,"Invalid original task attempt window");
                        let role_generation=r.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).map(|r|r.project_generation);
                        epochs.push(crate::archive_history::ManualEpochFence{source:(*s).clone(),started_ms,ended_ms,role_generation});
                    }
                }
            }
            Ok(())
        })?;
        ensure!(needed.is_empty()&&head.seq>=max,"Archived manual source revision missing");
        tx.commit()?;self.current()?;Ok(epochs)
    }
}
