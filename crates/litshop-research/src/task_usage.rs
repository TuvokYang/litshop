//! Read-only observed statistics from exact scheduler attempts and immutable
//! archived physical turns. No provider/account/global cumulative counters,
//! XML round inference, overlap-based TODO allocation or missing = zero.
use crate::study_scheduler::ProgressAttempt;
use litshop_plugins::{
    agent_telemetry::CanonicalTokens,
    turn_telemetry::{TokenBasis, TurnStatistics, TurnTelemetryStore},
    turn_transcript::{TranscriptSummary, TurnTranscriptStore},
};
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Explicit lower-bound coverage: recovered v1 archives cannot prove every
/// model call, logical loop or tool was recorded. Bucket absence means
/// missing/ambiguous among the linked turns, never a manufactured zero.
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct ObservedExecution {
    pub started_attempts:u64,
    pub recorded_attempts:u64,
    pub archived_physical_starts:u64,
    pub linked_physical_turns:u64,
    pub provider_turns:u64,
    pub observed_call_turns:u64,
    pub unreported_turns:u64,
    pub tokens:CanonicalTokens,
    pub observed_model_calls:Option<u64>,
    pub provider_tool_calls:Option<u64>,
    pub native_tool_calls:Option<u64>,
    pub distinct_observed_tool_calls:Option<u64>,
    pub tool_rounds:Option<u64>,
    /// Sum of linked physical prompt wall durations, not model-only work,
    /// scheduler end-start, or union of separately measured tool intervals.
    pub linked_wall_ms:Option<u64>,
    pub average_wall_tps:Option<f64>,
    pub peak_reported_tps:Option<f64>,
    pub observed_wall_rpm:Option<f64>,
    pub cache_hit_percent:Option<f64>,
}

#[derive(Default)]
struct Evidence { starts:u64, stats:Vec<TurnStatistics> }
#[derive(Default)]
pub(crate) struct UsageProjection {
    pub tasks:BTreeMap<String,ObservedExecution>,
    pub attempts:BTreeMap<String,ObservedExecution>,
}

fn sum(rows:&[&TurnStatistics], f:impl Fn(&TurnStatistics)->Option<u64>)->Option<u64>{
    if rows.is_empty(){return None;}
    rows.iter().try_fold(0u64,|n,r|n.checked_add(f(r)?))
}
fn aggregate(started_attempts:u64,evidence:&[&Evidence])->Option<ObservedExecution>{
    let recorded_attempts=evidence.iter().filter(|e|e.starts>0).count() as u64;
    if recorded_attempts==0{return None;}
    let rows=evidence.iter().flat_map(|e|e.stats.iter()).collect::<Vec<_>>();
    let known=|r:&TurnStatistics| matches!(r.token_basis,TokenBasis::ProviderTurn|TokenBasis::ObservedModelCalls);
    let tokens=CanonicalTokens{
        read:sum(&rows,|r|known(r).then_some(r.tokens.read).flatten()),
        write:sum(&rows,|r|known(r).then_some(r.tokens.write).flatten()),
        read_cache:sum(&rows,|r|known(r).then_some(r.tokens.read_cache).flatten()),
        write_cache:sum(&rows,|r|known(r).then_some(r.tokens.write_cache).flatten()),
        input_total:sum(&rows,|r|known(r).then_some(r.tokens.input_total).flatten()),
    };
    let linked_wall_ms=sum(&rows,|r|Some(r.elapsed_ms));
    let observed_model_calls=sum(&rows,|r|u64::try_from(r.observed_model_calls).ok()).filter(|n|*n>0);
    let seconds=linked_wall_ms.filter(|v|*v>0).map(|v|v as f64/1000.);
    let average_wall_tps=tokens.write.zip(seconds).map(|(n,t)|n as f64/t);
    let observed_wall_rpm=observed_model_calls.zip(seconds).map(|(n,t)|n as f64*60./t);
    // Only actual generation peak measurements; never max of wall averages.
    let peak_reported_tps=if rows.is_empty(){None}else{
        rows.iter().try_fold(0f64,|peak,r|Some(peak.max(r.max_tps?)))
    };
    Some(ObservedExecution{
        started_attempts,recorded_attempts,
        archived_physical_starts:evidence.iter().map(|e|e.starts).sum(),
        linked_physical_turns:rows.len() as u64,
        provider_turns:rows.iter().filter(|r|r.token_basis==TokenBasis::ProviderTurn).count() as u64,
        observed_call_turns:rows.iter().filter(|r|r.token_basis==TokenBasis::ObservedModelCalls).count() as u64,
        unreported_turns:rows.iter().filter(|r|matches!(r.token_basis,TokenBasis::Unreported|TokenBasis::LegacyResponseUnknownScope)).count() as u64,
        cache_hit_percent:tokens.cache_hit_percent(),tokens,observed_model_calls,
        provider_tool_calls:sum(&rows,|r|(!r.tools.truncated).then_some(r.tools.provider.started)),
        native_tool_calls:sum(&rows,|r|(!r.tools.truncated).then_some(r.tools.native.started)),
        distinct_observed_tool_calls:sum(&rows,|r|r.tools.exact_observed_calls()),
        tool_rounds:sum(&rows,|r|r.tools.rounds),
        linked_wall_ms,average_wall_tps,peak_reported_tps,observed_wall_rpm,
    })
}

fn identity(row:&TranscriptSummary,project:&str,generation:u64,attempt:&ProgressAttempt)->bool{
    let Some(agent)=&attempt.agent else{return false;};
    let Some(g)=row.scope.project_revision.filter(|g|*g>0&&*g<=generation) else{return false;};
    agent.role.as_ref().is_none_or(|r|r.project_id==project&&r.project_generation==g)
        &&row.scope.project_id.as_deref()==Some(project)
        &&row.scope.task_id.as_deref()==Some(attempt.task_id.as_str())
        &&row.scope.task_attempt_id.as_deref()==Some(attempt.attempt_id.as_str())
        &&row.local_id==attempt.attempt_id
        &&row.turn>0
}

pub(crate) fn collect(project:&str,generation:u64,attempts:&[ProgressAttempt],
    telemetry:&TurnTelemetryStore,transcripts:&TurnTranscriptStore)->Result<UsageProjection>{
    // Legacy provenance can be incomplete. Use only genuinely started
    // attempts; count started without agent receipt as missing coverage.
    let started=attempts.iter().filter(|a|a.started_ms.is_some()).collect::<Vec<_>>();
    let selection=started.iter().filter(|a|a.agent.is_some())
        .map(|a|(a.attempt_id.clone(),a.task_id.clone())).collect::<BTreeMap<_,_>>();
    let rows=transcripts.summaries_for_attempts(project,&selection)?;
    let mut by_attempt=BTreeMap::<String,Vec<TranscriptSummary>>::new();
    for row in rows {by_attempt.entry(row.local_id.clone()).or_default().push(row);}
    let mut evidence=BTreeMap::<String,Evidence>::new();
    let mut out=UsageProjection::default();
    let mut per_task=BTreeMap::<String,Vec<&ProgressAttempt>>::new();
    for attempt in started {
        per_task.entry(attempt.task_id.clone()).or_default().push(attempt);
        let Some(rows)=by_attempt.get(&attempt.attempt_id) else{continue;};
        let Some(agent)=&attempt.agent else{continue;};
        // A scheduler attempt is one physical actor. Reused IDs across
        // lifetimes or inconsistent scope cannot justify cumulative totals.
        if rows.iter().any(|r|!identity(r,project,generation,attempt)
            ||r.session_epoch!=rows[0].session_epoch
            ||r.scope.project_revision!=rows[0].scope.project_revision){continue;}
        let mut e=Evidence::default();
        let mut turns=BTreeSet::new();
        let mut ids=BTreeSet::new();
        for row in rows {
            if !turns.insert(row.turn){e=Evidence::default();break;}
            e.starts+=1;
            let Some((id,outcome))=row.telemetry_id.as_deref().zip(row.outcome) else{continue;};
            let Ok(r)=telemetry.read_exact(id,&row.session_epoch,row.turn) else{continue;};
            if r.local_session_id!=attempt.attempt_id||r.profile_id!=agent.profile_id||
                r.profile_revision!=agent.profile_revision||r.executable_sha256!=agent.executable_sha256||
                r.outcome!=outcome||!ids.insert(id.to_owned()){continue;}
            e.stats.push(r.statistics);
        }
        if let Some(a)=aggregate(1,&[&e]){out.attempts.insert(attempt.attempt_id.clone(),a);}
        evidence.insert(attempt.attempt_id.clone(),e);
    }
    for(task,attempts)in per_task {
        let rows=attempts.iter().filter_map(|a|evidence.get(&a.attempt_id)).collect::<Vec<_>>();
        if let Some(a)=aggregate(attempts.len() as u64,&rows){out.tasks.insert(task,a);}
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_plugins::turn_telemetry::{ToolCounts,ToolObservation};
    fn sample(n:u64,elapsed:u64)->TurnStatistics{TurnStatistics{
        tokens:CanonicalTokens{read:Some(n),write:Some(n),read_cache:Some(n),write_cache:Some(0),input_total:Some(n*2)},
        token_basis:TokenBasis::ProviderTurn,observed_model_calls:1,
        tools:ToolObservation{provider:ToolCounts{started:1,completed:1,..Default::default()},..Default::default()},
        elapsed_ms:elapsed,average_tps:Some(n as f64/(elapsed as f64/1000.)),max_tps:None,rpm:Some(60.),cache_hit_percent:Some(50.)
    }}
    #[test]
    fn observed_totals_preserve_unknown_and_weighted_rates(){
        let mut b=sample(50,3000);b.token_basis=TokenBasis::ObservedModelCalls;b.tokens.write_cache=None;
        b.tools.native=ToolCounts{started:1,completed:1,..Default::default()};
        let ev=Evidence{starts:3,stats:vec![sample(100,1000),b]};
        let result=aggregate(2,&[&ev]).unwrap();
        assert_eq!((result.started_attempts,result.recorded_attempts,result.archived_physical_starts,result.linked_physical_turns),(2,1,3,2));
        assert_eq!((result.provider_turns,result.observed_call_turns),(1,1));
        assert_eq!(result.tokens.read,Some(150));assert_eq!(result.tokens.write_cache,None);
        assert_eq!(result.cache_hit_percent,Some(50.));assert_eq!(result.average_wall_tps,Some(37.5));
        assert_eq!(result.observed_wall_rpm,Some(30.));assert_eq!(result.peak_reported_tps,None);
        assert_eq!(result.provider_tool_calls,Some(2));assert_eq!(result.native_tool_calls,Some(1));
        assert_eq!(result.distinct_observed_tool_calls,None);assert_eq!(result.tool_rounds,None);
        assert!(aggregate(1,&[]).is_none());
    }
    #[test]
    fn incomplete_receipts_and_overflow_are_not_zero(){
        let e=Evidence{starts:1,stats:vec![]};let a=aggregate(1,&[&e]).unwrap();
        assert_eq!(a.linked_physical_turns,0);assert_eq!(a.tokens,CanonicalTokens::default());assert_eq!(a.linked_wall_ms,None);
        let mut x=sample(1,1);x.tokens.read=Some(u64::MAX);
        let e=Evidence{starts:2,stats:vec![x,sample(1,1)]};
        assert_eq!(aggregate(1,&[&e]).unwrap().tokens.read,None);
    }
}
