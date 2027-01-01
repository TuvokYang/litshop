//! Read-only research projection adapter. A connection-owned registry holds
//! only bounded frozen views of owner-approved local project roots. No
//! path-bearing wire fields, Agent calls, mutation, or recovery side effects.
use crate::{roots::RootBinding,*};
use litshop_research::{
    research_progress_service as domain,
    study_project::{validate_disjoint, StudyAgentRole, StudyProject},
    effective_work::WorkCoverage,
    study_scheduler::{TaskStatus,TodoStatus,TaskAgentChoice},
};
use std::{collections::BTreeMap,time::{Duration,Instant},path::Path};
use uuid::Uuid;
use prost::Message;

type WireResult<T>=std::result::Result<T,RpcError>;
pub(crate) const MAX_VIEWS:u32=2;
pub(crate) const MAX_PROGRESS_PAGE:u32=domain::MAX_PROGRESS_PAGE as u32;
pub(crate) const IDLE_MS:u32=300_000;
fn invalid()->RpcError{RpcError::new(-32602,"Invalid research progress parameters")}
fn stale()->RpcError{RpcError::new(-32031,"Research progress unavailable or changed; release the view and refresh")}
fn unavailable()->RpcError{RpcError::new(-32003,"Research root was not authorized at startup")}
fn full()->RpcError{RpcError::new(-32032,"Release an existing research progress view first")}
fn uuid(id:&str)->bool{Uuid::parse_str(id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==id)}
fn sha(id:&str)->bool{id.len()==64&&id.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn count(v:usize)->WireResult<u32>{u32::try_from(v).map_err(|_|RpcError::new(-32012,"Research progress representation exceeds limits"))}
fn scope_from_wire(p:Option<ResearchProgressScope>)->WireResult<domain::ProgressScope>{
    let p=p.ok_or_else(invalid)?;
    let valid_stamp=match (&p.schedule_revision,&p.schedule_sha256){
        (None,None)=>true,
        (Some(rev),Some(hash))=>*rev>0&&sha(hash),
        _=>false,
    };
    if !uuid(&p.view_id)||!uuid(&p.project_id)||p.project_generation==0||!valid_stamp{return Err(invalid());}
    Ok(domain::ProgressScope{view_id:p.view_id,project_id:p.project_id,project_generation:p.project_generation,
        schedule_revision:p.schedule_revision,schedule_sha256:p.schedule_sha256})
}
fn scope_to_wire(p:domain::ProgressScope)->ResearchProgressScope{
    ResearchProgressScope{view_id:p.view_id,project_id:p.project_id,project_generation:p.project_generation,
        schedule_revision:p.schedule_revision,schedule_sha256:p.schedule_sha256}
}
fn selection_from_wire(p:Option<ResearchProgressSelection>)->WireResult<domain::ProgressPageKind>{
    use research_progress_selection::Kind;
    match p.and_then(|p|p.kind){
        Some(Kind::Tasks(_))=>Ok(domain::ProgressPageKind::Tasks),
        Some(Kind::Todos(t)) if t.task_id.as_deref().is_none_or(uuid)=>Ok(domain::ProgressPageKind::Todos{task_id:t.task_id}),
        Some(Kind::Attempts(t)) if uuid(&t.task_id)=>Ok(domain::ProgressPageKind::Attempts{task_id:t.task_id}),
        _=>Err(invalid()),
    }
}
fn selection_to_wire(p:domain::ProgressPageKind)->ResearchProgressSelection{
    use research_progress_selection::Kind;
    ResearchProgressSelection{kind:Some(match p{
        domain::ProgressPageKind::Tasks=>Kind::Tasks(Empty{}),
        domain::ProgressPageKind::Todos{task_id}=>Kind::Todos(ResearchTodosSelection{task_id}),
        domain::ProgressPageKind::Attempts{task_id}=>Kind::Attempts(ResearchAttemptsSelection{task_id}),
    })}
}
fn cursor_from_wire(p:ResearchProgressCursor)->WireResult<domain::ProgressCursor>{
    if !uuid(&p.view_id)||p.next_offset==0{return Err(invalid());}
    Ok(domain::ProgressCursor{view_id:p.view_id,kind:selection_from_wire(p.selection)?,next_offset:p.next_offset as usize})
}
fn cursor_to_wire(p:domain::ProgressCursor)->WireResult<ResearchProgressCursor>{
    Ok(ResearchProgressCursor{view_id:p.view_id,selection:Some(selection_to_wire(p.kind)),next_offset:count(p.next_offset)?})
}
fn counts(p:domain::ProgressCounts)->WireResult<ResearchProgressCounts>{
    Ok(ResearchProgressCounts{done:count(p.done)?,total:count(p.total)?})
}
fn archive(p:domain::ArchiveAvailability)->i32{
    (match p{
        domain::ArchiveAvailability::Available=>ResearchArchiveAvailability::Available,
        domain::ArchiveAvailability::Missing=>ResearchArchiveAvailability::Missing,
        domain::ArchiveAvailability::Unavailable=>ResearchArchiveAvailability::Unavailable,
    }) as i32
}
fn header(p:domain::ProgressHeader)->WireResult<ResearchProgressHeader>{
    Ok(ResearchProgressHeader{scope:Some(scope_to_wire(p.scope)),project_name:p.project_name,
        schedule_initialized:p.schedule_initialized,schedule_title:p.schedule_title,
        total_tasks:count(p.total_tasks)?,total_todos:count(p.total_todos)?,total_attempts:count(p.total_attempts)?,
        task_progress:Some(counts(p.task_progress)?),todo_progress:Some(counts(p.todo_progress)?),
        effective_work_archive:archive(p.effective_work_archive),telemetry_archive:archive(p.telemetry_archive),
        transcript_text_available:p.transcript_text_available,
        graph_control:p.graph_control.map(|g|ResearchGraphControlSummary{
            saved_revision:g.saved_revision,saved_generation:g.saved_generation,saved_grant:g.saved_grant,topology:g.topology,
            task_rules:g.task_rules,role_template:g.role_template,max_pins:g.max_pins.map(u32::from),
            child_roles:g.child_roles.into_iter().map(role).collect(),pending_proposals:g.pending_proposals.into_iter().map(|p|ResearchGraphProposalSummary{sequence:p.sequence,source_turn:p.source_turn,base_revision:p.base_revision,edit_count:p.edit_count as u32,pin_count:p.pin_count as u32}).collect()})})
}
pub(crate) fn task_status(p:TaskStatus)->i32{
    (match p{
        TaskStatus::Pending=>ResearchTaskStatus::Pending,TaskStatus::Claimed=>ResearchTaskStatus::Claimed,
        TaskStatus::Running=>ResearchTaskStatus::Running,TaskStatus::Succeeded=>ResearchTaskStatus::Succeeded,
        TaskStatus::Failed=>ResearchTaskStatus::Failed,TaskStatus::Cancelled=>ResearchTaskStatus::Cancelled,
        TaskStatus::Interrupted=>ResearchTaskStatus::Interrupted,TaskStatus::Invalidated=>ResearchTaskStatus::Invalidated,
    }) as i32
}
pub(crate) fn todo_status(p:TodoStatus)->i32{
    (match p{
        TodoStatus::Pending=>ResearchTodoStatus::Pending,TodoStatus::Running=>ResearchTodoStatus::Running,
        TodoStatus::Done=>ResearchTodoStatus::Done,TodoStatus::Invalidated=>ResearchTodoStatus::Invalidated,
    }) as i32
}
fn role(p:StudyAgentRole)->i32{
    (match p{
        StudyAgentRole::Coordinator=>ResearchRole::Coordinator,StudyAgentRole::Executor=>ResearchRole::Executor,
        StudyAgentRole::Verifier=>ResearchRole::Verifier,StudyAgentRole::Writer=>ResearchRole::Writer,
        StudyAgentRole::Reviewer=>ResearchRole::Reviewer,StudyAgentRole::Custom=>ResearchRole::Custom,
        StudyAgentRole::Researcher=>ResearchRole::Researcher,
    }) as i32
}
fn choice(p:TaskAgentChoice)->ResearchAgentChoice{
    ResearchAgentChoice{profile_id:p.profile_id,profile_revision:p.profile_revision,
        binding:p.binding.map(|(id,revision)|ResearchRoleBinding{id,revision})}
}
fn agent(p:domain::AgentReceipt)->ResearchAgentReceipt{
    ResearchAgentReceipt{profile_id:p.profile_id,profile_revision:p.profile_revision,profile_name:p.profile_name,
        executable_sha256:p.executable_sha256,prompt_sha256:p.prompt_sha256,graph_revision:p.graph_revision,
        role:p.role.map(|r|ResearchRoleReceipt{project_id:r.project_id,project_generation:r.project_generation,
            binding_id:r.binding_id,binding_revision:r.binding_revision,role:role(r.role),name:r.name})}
}
fn assigned_role(p:domain::AssignedRole)->ResearchAssignedRole{
    ResearchAssignedRole{project_id:p.project_id,project_generation:p.project_generation,
        binding_id:p.binding_id,binding_revision:p.binding_revision,profile_id:p.profile_id,
        profile_revision:p.profile_revision,role:role(p.role),name:p.name}
}
fn committed_summary(p:domain::CommittedTaskSummary)->ResearchCommittedTaskSummary{
    let source=p.source;
    ResearchCommittedTaskSummary{
        source:Some(ResearchSummarySource{project_id:source.project_id,project_generation:source.project_generation,
            task_id:source.task_id,task_revision:source.task_revision,source_revision:source.source_revision,
            attempt_id:source.attempt_id}),
        profile:Some(ResearchSummaryProfile{profile_id:p.profile.profile_id,profile_revision:p.profile.profile_revision}),
        title:p.title,overview:p.overview,committed_at_ms:p.committed_at_ms}
}
fn times(t:domain::TaskTimes)->ResearchTaskTimes{
    ResearchTaskTimes{created_ms:t.created_ms,updated_ms:t.updated_ms,attempt_count:t.attempt_count,
        last_run:t.last_run,claimed_ms:t.claimed_ms,started_ms:t.started_ms,ended_ms:t.ended_ms,invalidated_ms:t.invalidated_ms}
}
fn work(p:domain::MeasuredWork)->ResearchMeasuredWork{
    ResearchMeasuredWork{attempt_id:p.attempt_id,coverage:(match p.coverage{
        WorkCoverage::Unknown=>ResearchWorkCoverage::Unknown,WorkCoverage::Partial=>ResearchWorkCoverage::Partial,
    }) as i32,measured_ms:p.measured_ms,observed_intervals:p.observed_intervals as u64,
        clock_epochs:p.clock_epochs as u64,agent_time_unknown:p.agent_time_unknown}
}
fn tool_counts(p:domain::ToolCounts)->ResearchToolCounts{
    ResearchToolCounts{started:p.started,completed:p.completed,failed:p.failed,denied:p.denied,unresolved:p.unresolved}
}
fn turn(p:domain::RecordedTurnStatistics)->ResearchRecordedTurn{
    use domain::TurnOutcome;
    let stats=p.statistics;
    ResearchRecordedTurn{attempt_id:p.attempt_id,session_epoch:p.session_epoch,turn:p.turn,telemetry_id:p.telemetry_id,
        project_generation:p.project_generation,started_ms:p.started_ms,ended_ms:p.ended_ms,
        outcome:(match p.outcome{
            TurnOutcome::Completed=>ResearchTurnOutcome::Completed,TurnOutcome::Cancelled=>ResearchTurnOutcome::Cancelled,TurnOutcome::CancelledBeforeDispatch=>ResearchTurnOutcome::CancelledBeforeDispatch,
            TurnOutcome::Failed=>ResearchTurnOutcome::Failed,TurnOutcome::Interrupted=>ResearchTurnOutcome::Interrupted,
        }) as i32,
        statistics:Some(turn_statistics(stats))}
}
fn turn_statistics(stats:domain::TurnStatistics)->ResearchTurnStatistics{
    use domain::TokenBasis;
    ResearchTurnStatistics{
            tokens:Some(ResearchTokens{read:stats.tokens.read,write:stats.tokens.write,read_cache:stats.tokens.read_cache,
                write_cache:stats.tokens.write_cache,input_total:stats.tokens.input_total}),
            token_basis:(match stats.token_basis{
                TokenBasis::ProviderTurn=>ResearchTokenBasis::ProviderTurn,
                TokenBasis::ObservedModelCalls=>ResearchTokenBasis::ObservedModelCalls,
                TokenBasis::LegacyResponseUnknownScope=>ResearchTokenBasis::LegacyResponseUnknownScope,
                TokenBasis::Unreported=>ResearchTokenBasis::Unreported,
            }) as i32,
            observed_model_calls:stats.observed_model_calls as u64,
            tools:Some(ResearchToolObservation{provider:Some(tool_counts(stats.tools.provider)),native:Some(tool_counts(stats.tools.native)),
                rounds:stats.tools.rounds,truncated:stats.tools.truncated}),
            elapsed_ms:stats.elapsed_ms,average_tps:stats.average_tps,max_tps:stats.max_tps,rpm:stats.rpm,cache_hit_percent:stats.cache_hit_percent,
        }
}
fn history_cursor(p:domain::HistoryCursor)->WireResult<CoordinatorHistoryCursor>{
    Ok(CoordinatorHistoryCursor{turn_index:count(p.turn_index)?,origin:history_origin(p.origin),byte_offset:count(p.byte_offset)?})
}
fn history_origin(p:domain::HistoryOrigin)->i32{
    (match p{domain::HistoryOrigin::Human=>CoordinatorHistoryOrigin::Human,domain::HistoryOrigin::Assistant=>CoordinatorHistoryOrigin::Assistant}) as i32
}
fn history_cursor_from_wire(p:CoordinatorHistoryCursor)->WireResult<domain::HistoryCursor>{
    let origin=match CoordinatorHistoryOrigin::try_from(p.origin).map_err(|_|invalid())?{
        CoordinatorHistoryOrigin::Human=>domain::HistoryOrigin::Human,
        CoordinatorHistoryOrigin::Assistant=>domain::HistoryOrigin::Assistant,
        _=>return Err(invalid()),
    };
    Ok(domain::HistoryCursor{turn_index:p.turn_index as usize,origin,byte_offset:p.byte_offset as usize})
}
fn task_completion(p:domain::TaskCompletionReceipt)->WireResult<TaskCompletionReceipt>{
    use litshop_plugins::lifecycle_wire::CompletionOutcome as Outcome;
    let outcome=match p.report.outcome{
        Outcome::Completed=>TaskCompletionOutcome::Completed,
        Outcome::Failed=>TaskCompletionOutcome::Failed,
        Outcome::Blocked=>TaskCompletionOutcome::Blocked,
    } as i32;
    Ok(TaskCompletionReceipt{tool_name:p.tool_name,task_id:p.task_id,attempt_id:p.attempt_id,claim_revision:p.claim_revision,
        journal_sequence:p.journal_sequence,committed_ms:p.committed_ms,outcome,report:p.report.report,
        checklist:p.report.checklist.into_iter().map(|c|TaskCompletionCheckItem{item:c.item,done:c.done}).collect(),
        dependencies:p.report.dependencies.into_iter().map(|d|TaskCompletionDependency{id:d.id,resolved:d.resolved}).collect(),
        duplicate_assistant_epoch:p.duplicate_assistant_epoch,duplicate_assistant_turn:p.duplicate_assistant_turn,
        // Exact physical invocation witness only; never journal commit time.
        actual_timing:p.actual_timing.map(|t|TaskCompletionTiming{session_epoch:t.session_epoch,turn:t.turn,call_sha256:t.call_sha256,
            started_ms:t.started_ms,ended_ms:Some(t.ended_ms),elapsed_ms:Some(t.elapsed_ms),outcome:"returned".into()})})
}
fn history_chunk(p:domain::HistoryChunk)->WireResult<CoordinatorHistoryChunk>{
    use domain::TurnOutcome;
    Ok(CoordinatorHistoryChunk{turn_index:count(p.turn_index)?,session_epoch:p.session_epoch,turn:p.turn,project_generation:p.project_generation,
        profile_name:p.profile_name,started_ms:p.started_ms,ended_ms:p.ended_ms,
        outcome:p.outcome.map(|o|(match o{TurnOutcome::Completed=>ResearchTurnOutcome::Completed,
            TurnOutcome::Cancelled=>ResearchTurnOutcome::Cancelled,TurnOutcome::CancelledBeforeDispatch=>ResearchTurnOutcome::CancelledBeforeDispatch,TurnOutcome::Failed=>ResearchTurnOutcome::Failed,
            TurnOutcome::Interrupted=>ResearchTurnOutcome::Interrupted}) as i32),
        origin:history_origin(p.origin),byte_offset:count(p.byte_offset)?,message_complete:p.message_complete,text:p.text,
        source_truncated:p.source_truncated,telemetry:p.telemetry.map(|t|CoordinatorHistoryTelemetry{
            receipt_id:t.receipt_id,reported_model:t.reported_model,statistics:Some(turn_statistics(t.statistics))})})
}
fn execution(p:domain::ObservedExecution)->ResearchObservedExecution{
    ResearchObservedExecution{started_attempts:p.started_attempts,recorded_attempts:p.recorded_attempts,
        archived_physical_starts:p.archived_physical_starts,linked_physical_turns:p.linked_physical_turns,
        provider_turns:p.provider_turns,observed_call_turns:p.observed_call_turns,unreported_turns:p.unreported_turns,
        tokens:Some(ResearchTokens{read:p.tokens.read,write:p.tokens.write,read_cache:p.tokens.read_cache,
            write_cache:p.tokens.write_cache,input_total:p.tokens.input_total}),
        observed_model_calls:p.observed_model_calls,provider_tool_calls:p.provider_tool_calls,
        native_tool_calls:p.native_tool_calls,distinct_observed_tool_calls:p.distinct_observed_tool_calls,
        tool_rounds:p.tool_rounds,linked_wall_ms:p.linked_wall_ms,average_wall_tps:p.average_wall_tps,
        peak_reported_tps:p.peak_reported_tps,observed_wall_rpm:p.observed_wall_rpm,cache_hit_percent:p.cache_hit_percent}
}
pub(crate) fn valid_permanent_task_title(title:&str)->bool{
    !title.is_empty()&&title.trim()==title&&title.chars().count()<=16&&!title.chars().any(char::is_control)
}
fn task(p:domain::TaskProjection)->WireResult<ResearchTaskProjection>{
    if p.permanent_title.as_deref().is_some_and(|t|!valid_permanent_task_title(t)){return Err(stale())}
    Ok(ResearchTaskProjection{id:p.id,revision:p.revision,title:p.title,permanent_title:p.permanent_title,parent_id:p.parent_id,
        dependencies:p.dependencies,blocked_by:p.blocked_by,status:task_status(p.status),result_usable:p.result_usable,
        active_run:p.active_run,times:Some(times(p.times)),todo_progress:Some(counts(p.todo_progress)?),
        assigned_agent:p.assigned_agent.map(choice),actual_attempt_agent:p.actual_attempt_agent.map(agent),
        assigned_role:p.assigned_role.map(assigned_role),committed_summary:p.committed_summary.map(committed_summary),
        delegation:p.delegation.map(|d|ResearchDelegationReceipt{event_revision:d.event_revision,parent_task_id:d.parent_task_id,parent_attempt_id:d.parent_attempt_id}),
        effective_work:p.effective_work.map(work),latest_recorded_turn:p.latest_recorded_turn.map(turn),execution:p.execution.map(execution),
        graph_pin:p.graph_pin.map(|g|ResearchTaskGraphPinSummary{project_generation:g.project_generation,graph_revision:g.graph_revision})})
}
fn todo(p:domain::TodoProjection)->ResearchTodoProjection{
    ResearchTodoProjection{id:p.id,task_id:p.task_id,title:p.title,revision:p.revision,status:todo_status(p.status),
        created_ms:p.created_ms,updated_ms:p.updated_ms,started_ms:p.started_ms,ended_ms:p.ended_ms,
        invalidated_ms:p.invalidated_ms,invalidated_reason:p.invalidated_reason,effective_work:p.effective_work.map(work)}
}
fn attempt(p:domain::AttemptProjection)->ResearchAttemptProjection{
    ResearchAttemptProjection{task_id:p.task_id,attempt_id:p.attempt_id,claim_revision:p.claim_revision,status:task_status(p.status),
        claimed_ms:p.claimed_ms,started_ms:p.started_ms,ended_ms:p.ended_ms,actual_agent:p.actual_agent.map(agent),
        effective_work:p.effective_work.map(work),latest_recorded_turn:p.latest_recorded_turn.map(turn),execution:p.execution.map(execution)}
}
fn page(p:domain::ProgressPage)->WireResult<ResearchProgressPage>{
    use research_progress_page::Rows;
    let rows=match p.rows{
        domain::ProgressRows::Tasks(rows)=>Rows::Tasks(ResearchTaskRows{rows:rows.into_iter().map(task).collect::<WireResult<_>>()?}),
        domain::ProgressRows::Todos(rows)=>Rows::Todos(ResearchTodoRows{rows:rows.into_iter().map(todo).collect()}),
        domain::ProgressRows::Attempts(rows)=>Rows::Attempts(ResearchAttemptRows{rows:rows.into_iter().map(attempt).collect()}),
    };
    Ok(ResearchProgressPage{scope:Some(scope_to_wire(p.scope)),rows:Some(rows),total:count(p.total)?,
        next:p.next.map(cursor_to_wire).transpose()?})
}
fn progress_event(row:litshop_research::study_scheduler::ProgressEvent)->ResearchProgressEvent{
    use litshop_research::study_scheduler::ProgressEventKind as K;
    use ResearchProgressEventKind as W;
    let kind=match row.kind{
        K::TaskAdded=>W::TaskAdded,K::TaskDelegated=>W::TaskDelegated,K::TaskAssigned=>W::TaskAssigned,
        K::TaskClaimed=>W::TaskClaimed,K::TaskRunning=>W::TaskRunning,K::TaskFinished=>W::TaskFinished,
        K::TaskCancelRequested=>W::TaskCancelRequested,K::TaskInvalidated=>W::TaskInvalidated,K::TaskRetried=>W::TaskRetried,
        K::TaskRecovered=>W::TaskRecovered,K::TodoAdded=>W::TodoAdded,K::TodoStatus=>W::TodoStatus,K::TodoRenamed=>W::TodoRenamed,K::Lifecycle=>W::Lifecycle,
        K::CoordinatorReserved=>W::CoordinatorReserved,K::CoordinatorActivated=>W::CoordinatorActivated,
        K::CoordinatorTitle=>W::CoordinatorTitle,K::CoordinatorSummary=>W::CoordinatorSummary,
        K::CoordinatorTodoAdded=>W::CoordinatorTodoAdded,K::CoordinatorTodoStatus=>W::CoordinatorTodoStatus,
        K::CoordinatorDelegated=>W::CoordinatorDelegated,K::CoordinatorClosed=>W::CoordinatorClosed,K::CoordinatorRecovered=>W::CoordinatorRecovered,
    };
    ResearchProgressEvent{sequence:row.sequence,time_ms:row.time_ms,kind:kind as i32,
        task_id:row.task_id,attempt_id:row.attempt_id,parent_task_id:row.parent_task_id,parent_attempt_id:row.parent_attempt_id,
        todo_id:row.todo_id,task_status:row.task_status.map(task_status),todo_status:row.todo_status.map(todo_status),coordinator_conversation_id:row.coordinator_conversation_id,child_task_id:row.child_task_id,coordinator_owner:row.coordinator_owner}
}
pub(crate) fn coordinator_role(r:&litshop_research::study_scheduler::AttemptRoleReceipt)->ResearchRoleReceipt{
    ResearchRoleReceipt{project_id:r.project_id.clone(),project_generation:r.project_generation,binding_id:r.binding_id.clone(),
        binding_revision:r.binding_revision,role:role(r.role),name:r.name.clone()}
}
fn coordinator_text(t:&litshop_research::study_scheduler::CoordinatorText)->CoordinatorRecordedText{
    CoordinatorRecordedText{value:t.value.clone(),sequence:t.sequence,committed_ms:t.committed_ms,
        source_project_generation:t.source.actor.project_generation,source_profile_id:t.source.actor.agent.profile_id.clone(),
        source_profile_revision:t.source.actor.agent.profile_revision,source_role:t.source.actor.agent.role.as_ref().map(coordinator_role)}
}
fn handoff_endpoint(value:litshop_research::study_scheduler::HandoffEndpoint)->ResearchHandoffEndpoint{
    use litshop_research::study_scheduler::HandoffEndpoint as E;
    use ResearchHandoffEndpointKind as K;
    match value{
        E::Task{task_id,revision,attempt_id}=>ResearchHandoffEndpoint{kind:K::Task as i32,participant_id:task_id,revision,attempt_id,session_epoch:None},
        E::Coordinator{conversation_id,revision,session_epoch}=>ResearchHandoffEndpoint{kind:K::Coordinator as i32,participant_id:conversation_id,revision,attempt_id:None,session_epoch:Some(session_epoch)},
    }
}
pub(crate) fn handoff_detail(value:litshop_research::study_scheduler::HandoffSubmission)->ResearchHandoffDetail{
    use litshop_research::{study_scheduler::{EvidenceLocator as L,VerificationCategory as C,VerificationFindingOutcome as O},study_project::ReferenceStatus as S};
    use ResearchHandoffReferenceStatus as W;
    ResearchHandoffDetail{
        references:value.references.into_iter().map(|r|ResearchHandoffReference{reference_id:r.reference_id,reference_generation:r.reference_generation,
            unit_id:r.unit_id,unit_revision:r.unit_revision,status:match r.status{S::Attached=>W::Attached,S::Missing=>W::Missing,S::Detached=>W::Detached} as i32,doi:r.doi,
            locator:r.locator.map(|v|match v{L::PdfPage{page}=>research_handoff_reference::Locator::PdfPage(page),L::Section{title}=>research_handoff_reference::Locator::SectionTitle(title)})}).collect(),
        artifacts:value.artifacts.into_iter().map(|a|ResearchHandoffArtifact{relative_path:a.relative_path,sha256:a.sha256}).collect(),
        remaining_todo_ids:value.remaining_todo_ids,
        verification:value.verification.map(|v|ResearchHandoffVerification{
            category:match v.category{C::LiteratureAuthenticity=>ResearchHandoffVerificationCategory::LiteratureAuthenticity,
                C::CitationSupport=>ResearchHandoffVerificationCategory::CitationSupport,C::ExperimentReproduction=>ResearchHandoffVerificationCategory::ExperimentReproduction,
                C::CodeReproduction=>ResearchHandoffVerificationCategory::CodeReproduction} as i32,
            outcome:match v.outcome{O::Supported=>ResearchHandoffVerificationOutcome::Supported,O::NotSupported=>ResearchHandoffVerificationOutcome::NotSupported,O::Inconclusive=>ResearchHandoffVerificationOutcome::Inconclusive} as i32,
            summary:v.summary,reference_ids:v.reference_ids,artifact_paths:v.artifact_paths}),
    }
}
fn handoff_row(value:domain::ResearchHandoffRow)->ResearchHandoffRow{
    use litshop_research::study_scheduler::{HandoffDirection as D,HandoffKind as K,HandoffState as S};
    use ResearchHandoffState as W;
    let r=value.summary;
    let (state,recipient,turn)=match r.state{
        S::Queued=>(W::Queued,None,None),S::Offered{..}=>(W::Offered,None,None),
        S::RetryPending=>(W::RetryPending,None,None),S::Exhausted=>(W::Exhausted,None,None),
        S::Acknowledged{..}=>(W::HostAcknowledged,None,None),S::Uncertain{..}=>(W::Uncertain,None,None),
        S::ApiClaimed{claim}=>(W::ApiClaimed,Some(claim.recipient),None),
        S::ApiAdmitted{claim,turn}=>(W::ApiAdmitted,Some(claim.recipient),Some(turn)),
        S::ApiUncertain{claim}=>(W::ApiUncertain,Some(claim.recipient),None),
    };
    let kind=match r.kind{
        K::Evidence=>ResearchHandoffKind::Evidence,K::ExperimentPlan=>ResearchHandoffKind::ExperimentPlan,K::Result=>ResearchHandoffKind::Result,
        K::Verification=>ResearchHandoffKind::Verification,K::ReviewRequest=>ResearchHandoffKind::ReviewRequest,
        K::ReviewFeedback=>ResearchHandoffKind::ReviewFeedback,K::PhaseReport=>ResearchHandoffKind::PhaseReport,
    };
    ResearchHandoffRow{event_id:r.event_id,project_generation:r.project_generation,sequence:r.sequence,revision:r.revision,
        source:Some(handoff_endpoint(r.source)),target:Some(handoff_endpoint(r.target)),
        direction:match value.direction{D::Incoming=>ResearchHandoffDirection::Incoming,D::Outgoing=>ResearchHandoffDirection::Outgoing} as i32,
        kind:kind as i32,summary:r.summary,state:state as i32,created_ms:r.created_ms,updated_ms:r.updated_ms,attempts:u32::from(r.attempts),
        reference_count:r.reference_count,artifact_count:r.artifact_count,todo_count:r.todo_count,
        receive_attempt_id:recipient.as_ref().map(|a|a.attempt_id.clone()),receive_session_epoch:recipient.map(|a|a.session_epoch),admitted_turn:turn,
        detail:value.payload.map(handoff_detail),owner_replacement:r.owner_replacement.map(|v|ResearchHandoffOwnerReplacement{owner_reviewed:v.owner_reviewed,archived_source_status:task_status(v.archived_source_status)}),route:r.route.map(|r|{
            use litshop_research::{prompt_framework::SignalKind as K,study_scheduler::SignalProtocol as P};
            ResearchHandoffRoute{output_port:r.route.output_port,input_slot:r.route.input_slot,graph_revision:r.route.graph_revision,
                schema_kind:match r.route.schema.kind{K::ExperimentPlan=>ResearchSignalKind::ExperimentPlan,K::Result=>ResearchSignalKind::Result,
                    K::Verification=>ResearchSignalKind::Verification,K::Note=>ResearchSignalKind::Note,K::VerificationFailed=>ResearchSignalKind::VerificationFailed,
                    K::VerificationSupported=>ResearchSignalKind::VerificationSupported,K::VerificationInconclusive=>ResearchSignalKind::VerificationInconclusive} as i32,
                schema_version:u32::from(r.route.schema.version),source_turn:r.origin.turn,source_session_epoch:r.origin.session_epoch,
                origin_protocol:match r.origin.protocol{P::Native=>ResearchSignalProtocol::Native,P::Xml=>ResearchSignalProtocol::Xml} as i32}
        })}
}
struct Entry{
    selected:RootBinding,
    scope:domain::ProgressScope,
    view:domain::ResearchProgressView,
    touched:Instant,
    history_next:Option<domain::HistoryCursor>,
    task_history_next:Option<(String,String,u64,domain::HistoryCursor)>,
}
/// Local connection lifetime only. Expiry is checked before dispatch, and
/// release discards the exact opaque view (even when its journal is stale).
pub(crate) struct ProgressViews{
    session:String,
    archive:Option<RootBinding>,
    entries:BTreeMap<String,Entry>,
}
fn roots_current(library:&RootBinding,studies:&RootBinding,archive:Option<&RootBinding>)->bool{
    library.verify_projection().is_ok()&&studies.verify().is_ok()&&
        validate_disjoint(studies.path(),library.path()).is_ok()&&archive.is_none_or(|a|a.verify().is_ok())
}
impl ProgressViews{
    pub(crate) fn new()->Self{Self{session:Uuid::new_v4().to_string(),archive:None,entries:BTreeMap::new()}}
    pub(crate) fn session(&self)->&str{&self.session}
    pub(crate) fn archive_binding(&self)->Option<&RootBinding>{self.archive.as_ref()}
    pub(crate) fn bind_archive(&mut self,base:&Path,library:&RootBinding,studies:&RootBinding)->anyhow::Result<()>{
        anyhow::ensure!(self.entries.is_empty()&&self.archive.is_none(),"Archive root can only be reviewed at startup");
        // Missing base means no archive evidence, not an attempt to create it.
        // An existing symlink/reparse/overlapping directory remains rejected.
        anyhow::ensure!(base.is_absolute(),"Explicit absolute archive base required");
        match std::fs::symlink_metadata(base){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(()),
            Err(e)=>return Err(e.into()),
            Ok(_)=>{}
        }
        let archive=RootBinding::open(base)?;
        validate_disjoint(archive.path(),library.path())?;
        validate_disjoint(archive.path(),studies.path())?;
        self.archive=Some(archive);
        Ok(())
    }
    pub(crate) fn prune(&mut self){
        self.entries.retain(|_,v|v.touched.elapsed()<Duration::from_millis(IDLE_MS.into()));
    }
    fn authorize(&mut self,session:&str)->WireResult<()>{
        self.prune();
        if session!=self.session{return Err(stale());}
        Ok(())
    }
    pub(crate) fn open(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:OpenResearchProgress)->WireResult<ResearchProgressHeader>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        if !uuid(&req.project_id)||req.expected_project_generation==0{return Err(invalid());}
        if self.entries.len()>=MAX_VIEWS as usize{return Err(full());}
        let current=||roots_current(library,studies,self.archive.as_ref());
        if !current(){return Err(stale());}
        // UUID is the only remote selection. Resolve immediately beneath
        // the reviewed study base; forbid link/reparse aliases and rebound roots.
        let path=studies.path().join(&req.project_id);
        let selected=RootBinding::open(&path).map_err(|_|stale())?;
        if selected.path()!=path{return Err(stale());}
        let project=StudyProject::open(selected.path(),library.path()).map_err(|_|stale())?;
        let view=domain::ResearchProgressView::open_reviewed_archive(&project,&req.project_id,req.expected_project_generation,
            self.archive.as_ref().map(RootBinding::path),&||current()&&selected.verify().is_ok()).map_err(|_|stale())?;
        let h=view.header(&||current()&&selected.verify().is_ok()).map_err(|_|stale())?;
        let scope=h.scope.clone();let h=header(h)?;
        // Retain only after exact view/projection is safe to represent.
        if self.entries.contains_key(&scope.view_id){return Err(stale());}
        self.entries.insert(scope.view_id.clone(),Entry{selected,scope,view,touched:Instant::now(),history_next:None,task_history_next:None});
        Ok(h)
    }
    /// Native owner-only selected physical project behind an already held
    /// exact read view. Never reconstruct a project path from renderer IDs.
    pub(crate) fn native_selected_root(&self,library:&RootBinding,studies:&RootBinding,session:&str,wire:&ResearchProgressScope,current:&dyn Fn()->bool)->anyhow::Result<RootBinding>{
        anyhow::ensure!(session==self.session&&current(),"Native selected research view changed");
        let scope=scope_from_wire(Some(wire.clone()))?;
        let entry=self.entries.get(&scope.view_id).ok_or_else(stale)?;
        anyhow::ensure!(entry.scope==scope&&entry.touched.elapsed()<Duration::from_millis(IDLE_MS.into()),"Native selected research view changed");
        let live=||current()&&roots_current(library,studies,self.archive.as_ref())&&entry.selected.verify().is_ok();
        let header=entry.view.header(&live)?;
        anyhow::ensure!(header.scope==scope&&live(),"Native selected research view changed");
        Ok(entry.selected.clone())
    }
    pub(crate) fn read_page(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadResearchProgressPage)->WireResult<ResearchProgressPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        if !(1..=MAX_PROGRESS_PAGE).contains(&req.limit){return Err(invalid());}
        let scope=scope_from_wire(req.scope)?;
        let kind=selection_from_wire(req.selection)?;
        let cursor=req.cursor.map(cursor_from_wire).transpose()?;
        if cursor.as_ref().is_some_and(|c|c.view_id!=scope.view_id||c.kind!=kind){return Err(invalid());}
        let current=||roots_current(library,studies,self.archive.as_ref());
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if scope!=entry.scope{return Err(stale());}
        let p=entry.view.page(domain::ProgressPageRequest{scope,kind,cursor,limit:req.limit as usize},&current).map_err(|_|stale())?;
        let reply=page(p)?;
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{
            return Err(RpcError::new(-32012,"Research progress page exceeds wire budget; request fewer rows"));
        }
        entry.touched=Instant::now();
        Ok(reply)
    }
    pub(crate) fn read_events(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadResearchProgressEvents)->WireResult<ResearchProgressEventsPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        let scope=scope_from_wire(req.scope)?;
        if !(1..=MAX_PROGRESS_PAGE).contains(&req.limit)||req.after_sequence>scope.schedule_revision.unwrap_or(0){return Err(invalid());}
        let current=||roots_current(library,studies,self.archive.as_ref());
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if entry.scope!=scope{return Err(stale());}
        let p=entry.view.progress_events_with_coordinator(&scope,req.after_sequence,req.limit as usize,req.include_coordinator_events,&current).map_err(|_|stale())?;
        let reply=ResearchProgressEventsPage{scope:Some(scope_to_wire(p.scope)),after_sequence:p.after_sequence,
            high_water_sequence:p.high_water_sequence,discarded_through:p.discarded_through,history_gap:p.history_gap,
            events:p.rows.into_iter().map(progress_event).collect(),next_after_sequence:p.next_after_sequence,include_coordinator_events:req.include_coordinator_events};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Research progress event page exceeds wire budget"));}
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn read_coordinator(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadCoordinatorProgress)->WireResult<CoordinatorProgressPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        let scope=scope_from_wire(req.scope)?;
        let selection=CoordinatorPageKind::try_from(req.selection).map_err(|_|invalid())?;
        if selection==CoordinatorPageKind::Unspecified||!(1..=MAX_PROGRESS_PAGE).contains(&req.limit){return Err(invalid())}
        let current=||roots_current(library,studies,self.archive.as_ref());
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if entry.scope!=scope{return Err(stale())}
        let main=entry.view.coordinator(&scope,&current).map_err(|_|stale())?;
        let mut reply=CoordinatorProgressPage{scope:Some(scope_to_wire(scope)),selection:req.selection,offset:req.offset,..Default::default()};
        if let Some(m)=main{
            use litshop_research::study_scheduler::CoordinatorPhase as P;
            let own=m.checklist.values().filter(|i|i.status!=TodoStatus::Invalidated);
            let total=own.clone().count();let done=own.filter(|i|i.status==TodoStatus::Done).count();
            reply.main=Some(CoordinatorRecordedMain{conversation_id:m.conversation_id.clone(),revision:m.revision,
                recorded_phase:(match m.phase{P::Reserved=>CoordinatorRecordedPhase::Reserved,P::RecordedActive=>CoordinatorRecordedPhase::Active,P::Closed=>CoordinatorRecordedPhase::Closed,P::Interrupted=>CoordinatorRecordedPhase::Interrupted}) as i32,
                profile_id:m.agent.profile_id.clone(),profile_revision:m.agent.profile_revision,role:m.agent.role.as_ref().map(coordinator_role),
                updated_ms:m.updated_ms,title:m.title.as_ref().map(coordinator_text),summary:m.summary.as_ref().map(coordinator_text),
                own_checklist_progress:Some(ResearchProgressCounts{done:count(done)?,total:count(total)?})});
            let offset=req.offset as usize;let limit=req.limit as usize;
            match selection{
                CoordinatorPageKind::Checklist=>{
                    reply.total=count(m.checklist.len())?;
                    let mut items=m.checklist.values().collect::<Vec<_>>();items.sort_by(|a,b|(a.created_ms,a.id.as_str()).cmp(&(b.created_ms,b.id.as_str())));
                    reply.checklist=items.into_iter().skip(offset).take(limit).map(|v|CoordinatorChecklistRow{
                        id:v.id.clone(),title:v.title.clone(),revision:v.revision,status:todo_status(v.status),created_ms:v.created_ms,updated_ms:v.updated_ms,
                        started_ms:v.started_ms,ended_ms:v.ended_ms,invalidated_ms:v.invalidated_ms}).collect();
                },
                CoordinatorPageKind::Delegations=>{
                    reply.total=count(m.delegations.len())?;
                    let mut items=m.delegations.values().collect::<Vec<_>>();items.sort_by_key(|v|v.sequence);
                    reply.delegations=items.into_iter().skip(offset).take(limit).map(|v|CoordinatorDelegationRow{
                        child_task_id:v.task_id.clone(),source_conversation_id:v.origin.actor.conversation_id.clone(),sequence:v.sequence,created_ms:v.created_ms,
                        source_role:v.origin.actor.agent.role.as_ref().map(coordinator_role),target_role:Some(coordinator_role(&v.target_role))}).collect();
                },
                CoordinatorPageKind::Unspecified=>return Err(invalid()),
            }
        }
        if req.offset>reply.total||(req.offset==reply.total&&reply.total!=0){return Err(invalid())}
        let consumed=reply.checklist.len()+reply.delegations.len();
        let end=req.offset+count(consumed)?;
        if end<reply.total{reply.next_offset=Some(end)}
        // Recheck root/head after bounded projection, before exposing data.
        entry.view.coordinator(&entry.scope,&current).map_err(|_|stale())?;
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Coordinator progress page exceeds wire budget"))}
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn has_reviewed_archive(&self)->bool{self.archive.is_some()}
    pub(crate) fn read_coordinator_history(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadCoordinatorHistory)->WireResult<CoordinatorHistoryPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        if self.archive.is_none(){return Err(unavailable())}
        let scope=scope_from_wire(req.scope)?;
        if !uuid(&req.conversation_id)||req.expected_main_revision==0||!(1..=domain::MAX_HISTORY_PAGE as u32).contains(&req.limit){return Err(invalid())}
        let cursor=req.cursor.map(history_cursor_from_wire).transpose()?;
        let current=||roots_current(library,studies,self.archive.as_ref());
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if entry.scope!=scope{return Err(stale())}
        // Continuation must be the exact cursor issued by this view. An owner
        // can explicitly start again, never jump to arbitrary byte offsets.
        if cursor.is_some()&&cursor!=entry.history_next{return Err(invalid())}
        let page=entry.view.coordinator_history(&scope,&req.conversation_id,req.expected_main_revision,cursor,req.limit as usize,&current).map_err(|_|stale())?;
        let reply=CoordinatorHistoryPage{scope:Some(scope_to_wire(scope)),conversation_id:page.conversation_id,
            main_revision:page.main_revision,availability:archive(page.availability),total_turns:count(page.total_turns)?,
            chunks:page.chunks.into_iter().map(history_chunk).collect::<WireResult<_>>()?,
            next:page.next.clone().map(history_cursor).transpose()?};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Coordinator history page exceeds budget"))}
        entry.history_next=page.next;entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn read_task_history(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadTaskHistory)->WireResult<TaskHistoryPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;if self.archive.is_none(){return Err(unavailable())}
        let scope=scope_from_wire(req.scope)?;
        if !uuid(&req.task_id)||!uuid(&req.attempt_id)||req.expected_claim_revision==0||!(1..=domain::MAX_HISTORY_PAGE as u32).contains(&req.limit){return Err(invalid())}
        let cursor=req.cursor.map(history_cursor_from_wire).transpose()?;
        let current=||roots_current(library,studies,self.archive.as_ref());
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if entry.scope!=scope{return Err(stale())}
        if let Some(cursor)=cursor.as_ref(){
            if !entry.task_history_next.as_ref().is_some_and(|(task,attempt,rev,next)|task==&req.task_id&&attempt==&req.attempt_id&&*rev==req.expected_claim_revision&&next==cursor){return Err(invalid())}
        }
        // Consumed even on a late stale read. No cross-attempt cursor reuse.
        entry.task_history_next=None;
        let page=entry.view.task_history(&scope,&req.task_id,&req.attempt_id,req.expected_claim_revision,cursor,req.limit as usize,&current).map_err(|_|stale())?;
        let reply=TaskHistoryPage{scope:Some(scope_to_wire(scope)),task_id:page.task_id,attempt_id:page.attempt_id,
            claim_revision:page.claim_revision,availability:archive(page.availability),total_turns:count(page.total_turns)?,
            chunks:page.chunks.into_iter().map(history_chunk).collect::<WireResult<_>>()?,next:page.next.clone().map(history_cursor).transpose()?,session_epoch:page.session_epoch,
            completion:page.completion.map(task_completion).transpose()?};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Task history page exceeds budget"))}
        entry.task_history_next=page.next.map(|next|(req.task_id,req.attempt_id,req.expected_claim_revision,next));
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn read_handoff_history(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadHandoffHistory)->WireResult<HandoffHistoryPage>{
        self.authorize(&req.progress_session)?;
        let studies=studies.ok_or_else(unavailable)?;
        let scope=scope_from_wire(req.scope)?;
        if !uuid(&req.participant_id)||!(1..=32).contains(&req.limit)||req.event_id.as_ref().is_some_and(|id|!uuid(id)||req.after_sequence!=0||req.limit!=1){return Err(invalid())}
        if scope.schedule_revision.is_none_or(|head|req.after_sequence>head){return Err(invalid())}
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;
        if entry.scope!=scope{return Err(stale())}
        let current=||roots_current(library,studies,self.archive.as_ref());
        // All persisted payloads went through the active owner matcher when
        // enqueued/claimed; this read-only process also applies the baseline
        // credential/path result guard. No vault opening or new disclosure.
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let page=entry.view.handoff_history(&scope,&req.participant_id,req.after_sequence,req.limit as usize,req.event_id.as_deref(),&guard,&current).map_err(|_|stale())?;
        let reply=HandoffHistoryPage{scope:Some(scope_to_wire(page.scope)),participant_id:page.participant,
            rows:page.rows.into_iter().map(handoff_row).collect(),next_after_sequence:page.next_after_sequence};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Handoff history page exceeds budget"))}
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn read_board_signals(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadBoardSignals)->WireResult<BoardSignalsPage>{
        self.authorize(&req.progress_session)?;let studies=studies.ok_or_else(unavailable)?;let scope=scope_from_wire(req.scope)?;
        if !(1..=32).contains(&req.limit)||scope.schedule_revision.is_none_or(|head|req.after_sequence>head){return Err(invalid())}
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;if entry.scope!=scope{return Err(stale())}
        let current=||roots_current(library,studies,self.archive.as_ref());let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let page=entry.view.board_signals(&scope,req.after_sequence,req.limit as usize,&guard,&current).map_err(|_|stale())?;
        let reply=BoardSignalsPage{scope:Some(scope_to_wire(page.scope)),after_sequence:page.after_sequence,high_water_sequence:page.high_water_sequence,rows:page.rows.into_iter().map(handoff_row).collect(),next_after_sequence:page.next_after_sequence};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES{return Err(RpcError::new(-32012,"Board signal page exceeds budget"))}
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn read_research_evidence(&mut self,library:&RootBinding,studies:Option<&RootBinding>,req:ReadResearchEvidence)->WireResult<ResearchEvidencePage>{
        self.authorize(&req.progress_session)?;let studies=studies.ok_or_else(unavailable)?;let scope=scope_from_wire(req.scope)?;
        let selection=ResearchEvidenceSelection::try_from(req.selection).map_err(|_|invalid())?;
        if selection==ResearchEvidenceSelection::Unspecified||!(1..=16).contains(&req.limit){return Err(invalid())}
        let entry=self.entries.get_mut(&scope.view_id).ok_or_else(stale)?;if entry.scope!=scope{return Err(stale())}
        let current=||roots_current(library,studies,self.archive.as_ref());let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let page=entry.view.research_evidence(&scope,selection==ResearchEvidenceSelection::Claims,req.offset as usize,req.limit as usize,&guard,&current).map_err(|_|stale())?;
        let rows=match page.rows{
            domain::ResearchEvidenceRows::References(rows)=>research_evidence_page::Rows::References(ResearchEvidenceReferenceRows{rows:rows.into_iter().map(crate::evidence_wire::reference).collect()}),
            domain::ResearchEvidenceRows::Claims(rows)=>research_evidence_page::Rows::Claims(ResearchEvidenceClaimRows{rows:rows.into_iter().map(crate::evidence_wire::claim).collect()}),
        };
        let wire_scope=scope_to_wire(page.scope);
        let reply=ResearchEvidencePage{scope:Some(wire_scope.clone()),offset:req.offset,total:count(page.total)?,rows:Some(rows),next_offset:page.next_offset.map(count).transpose()?};
        if reply.encoded_len()>domain::MAX_PROGRESS_PAGE_BYTES||!crate::evidence_wire::valid_page(&reply,&wire_scope,selection,req.offset,req.limit){return Err(RpcError::new(-32012,"Research evidence representation unavailable"))}
        entry.touched=Instant::now();Ok(reply)
    }
    pub(crate) fn release(&mut self,req:ReleaseResearchProgress)->WireResult<Empty>{
        self.authorize(&req.progress_session)?;
        let scope=scope_from_wire(req.scope)?;
        if self.entries.get(&scope.view_id).is_none_or(|v|v.scope!=scope){return Err(stale());}
        // No filesystem action, writer release, or hidden project mutation.
        self.entries.remove(&scope.view_id);
        Ok(Empty{})
    }
}
