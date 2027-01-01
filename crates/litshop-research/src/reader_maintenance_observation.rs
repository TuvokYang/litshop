//! Native owner-local Reader observation and explicit idle retirement.
//! No cache/provider action, pricing grant, background timer or model input.
use super::*;
use litshop_plugins::turn_telemetry::TokenBasis;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ReaderMaintenanceStamp{
    session:Uuid,epoch:String,config_revision:u64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ReaderUsageScope{ProviderTurn,ObservedModelCalls}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ReaderMaintenanceObservation{
    pub stamp:ReaderMaintenanceStamp,pub idle_ready:bool,
    /// Exact current reported public configuration selector, if safe to
    /// disclose to this local owner projection. Not a provider offer match.
    pub model:Option<String>,
    pub context:Option<(u64,u64)>,
    pub usage_scope:Option<ReaderUsageScope>,
    pub input_total:Option<u64>,pub cache_read:Option<u64>,pub cache_write:Option<u64>,pub output:Option<u64>,
    /// Basis points (0..10000) from exact observed denominator, not a TTL
    /// estimate or a reusable hit count on a future request.
    pub cache_hit_basis_points:Option<u32>,
    /// The peer's actual reported cost observation, not a session spend
    /// ledger or confirmed invoice. Currency restricted for local display.
    pub reported_cost:Option<(String,String)>,
}
fn observed_model(caps:&litshop_plugins::acp_sessions::NegotiatedCapabilities,guard:&ResultGuard)->Option<String>{
    let model=caps.reviewed_reader_model()?;
    (!model.is_empty()&&model.len()<=256&&model.bytes().all(|v|v.is_ascii_alphanumeric()||matches!(v,b'_'|b'-'|b'.'|b':'|b'/'|b'@'|b'+'))
        &&!crate::prompt_framework::portable_text_has_local_path(model)&&guard.check_bytes(model.as_bytes()).is_ok()).then(||model.to_owned())
}
fn hit_basis_points(read:Option<u64>,total:Option<u64>)->Option<u32>{
    let (read,total)=read.zip(total)?;
    (total>0&&read<=total).then(||((u128::from(read)*10_000)/u128::from(total)) as u32)
}
impl ReaderAssistantRuntime{
    pub fn maintenance_observation(&self,session:Uuid)->Option<ReaderMaintenanceObservation>{
        let e=self.entries.get(&session)?;
        // No translation, stale or other source's observation.
        if e.launch.purpose!=ReaderAssistantKind::Conversation||!(e.authority)(){return None}
        let id=session.to_string();let s=self.manager.status(&id)?;
        if s.session_epoch!=e.epoch||self.manager.worker_reaped(&id,&e.epoch)
            ||matches!(s.phase,SessionPhase::Closing|SessionPhase::Closed|SessionPhase::Failed)||s.config_pending{return None}
        let caps=s.negotiated.as_ref()?;
        let model=observed_model(caps,&self.guard);
        let context=s.usage.context.as_ref().and_then(|c|(c.size>0&&c.used<=c.size).then_some((c.used,c.size)));
        // Old turn summaries can survive an idle configuration change. Only
        // exact same-actor/config/profile/turn telemetry is current here.
        let record=s.last_turn_telemetry.as_ref().filter(|r|
            r.local_session_id==id&&r.session_epoch.as_deref()==Some(e.epoch.as_str())
            &&r.profile_id==e.launch.launch.profile().id&&r.profile_revision==e.launch.launch.profile().revision
            &&r.executable_sha256==e.launch.launch.sha256()&&s.completed_turn==Some(r.turn)
            &&r.config_before.revision==s.config_revision&&r.config_after.revision==s.config_revision);
        let usage_scope=record.and_then(|r|match r.statistics.token_basis{
            TokenBasis::ProviderTurn=>Some(ReaderUsageScope::ProviderTurn),
            TokenBasis::ObservedModelCalls=>Some(ReaderUsageScope::ObservedModelCalls),_=>None,
        });
        let tokens=record.filter(|_|usage_scope.is_some()).map(|r|&r.statistics.tokens);
        let input_total=tokens.and_then(|t|t.input_total);let cache_read=tokens.and_then(|t|t.read_cache);
        let cache_write=tokens.and_then(|t|t.write_cache);let output=tokens.and_then(|t|t.write);
        let reported_cost=s.usage.context.as_ref().and_then(|c|c.cost.as_ref()).filter(|cost|
            cost.amount.is_finite()&&cost.amount>=0.&&matches!(cost.unit.as_str(),"USD"|"CNY"|"usd"|"cny"))
            .map(|cost|(cost.amount.to_string(),cost.unit.clone()));
        let stamp=ReaderMaintenanceStamp{session,epoch:e.epoch.clone(),config_revision:s.config_revision};
        Some(ReaderMaintenanceObservation{stamp,idle_ready:s.phase==SessionPhase::Ready&&s.active_turn.is_none()&&e.active.is_none()
            &&!s.transcript_persist_failed,model,context,usage_scope,input_total,cache_read,cache_write,output,
            cache_hit_basis_points:hit_basis_points(cache_read,input_total),reported_cost})
    }
    /// Owner explicitly selected Stop on an exact idle Assistant actor.
    /// Never accepts a pending/running turn, stale stamp, another session
    /// or a translation. Caller waits for actual close/reap; this is not
    /// an immediate successful-stop receipt.
    pub fn retire_idle_assistant(&self,stamp:ReaderMaintenanceStamp)->Result<()>{
        let current=self.maintenance_observation(stamp.session).context("Reader Assistant actor unavailable")?;
        ensure!(current.idle_ready&&current.stamp==stamp,"Reader Assistant actor/config changed or not idle");
        self.manager.close(&stamp.session.to_string())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn reader_hit_ratio_is_observed_not_estimated(){
        assert_eq!(hit_basis_points(Some(25),Some(100)),Some(2500));
        assert_eq!(hit_basis_points(Some(0),Some(100)),Some(0));
        assert_eq!(hit_basis_points(Some(5),Some(4)),None);
        assert_eq!(hit_basis_points(None,Some(100)),None);
        assert_eq!(hit_basis_points(Some(0),Some(0)),None);
    }
}
