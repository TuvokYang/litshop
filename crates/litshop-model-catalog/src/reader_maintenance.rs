//! Pure reader-idle policy: integer reference prices, explicitly observed
//! host facts, bounded hypothetical requests, no provider/session/timer calls.
//! A decision is a forecast, never a dispatch or cache-retention guarantee.
use crate::{ModelOverview,PriceMeter,ReadTokenBasis,reference_output_limits,
    pricing::{ProviderLocalTime,TariffMatch,select_tariff,exact_cost_numerator}};

pub const MIN_MAINTENANCE_INTERVAL_SECONDS:u32=60;
pub const MAX_IDLE_HORIZON_SECONDS:u32=24*60*60;
pub const MAX_REFRESH_CALLS:usize=16;
pub const MAX_CATALOG_PRICE_AGE_MS:u64=7*24*60*60*1000;

/// Host-held actual pricing freshness witness for the exact catalog/offer.
/// A provider-announced effective date with unknown timezone/hour cannot
/// be mapped to a guessed UTC cutover. Supply only a separately verified
/// interval certainly using these rates; leave missing/uncertain as None.
/// No automatic catalog replacement, timezone conversion or provider call.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct PricingWitness{
    pub catalog_version:u64,pub current_catalog_version:u64,
    pub catalog_generated_at_ms:u64,pub assessment_now_ms:u64,
    pub verified_valid_from_ms:u64,pub verified_valid_until_exclusive_ms:u64,
}
impl PricingWitness{
    pub fn covers(self,offset_seconds:u32)->bool{
        let Some(at)=u64::from(offset_seconds).checked_mul(1000).and_then(|delta|self.assessment_now_ms.checked_add(delta))else{return false};
        self.catalog_version>0&&self.catalog_version==self.current_catalog_version
            &&self.catalog_generated_at_ms>0&&self.catalog_generated_at_ms<=self.assessment_now_ms
            &&at.checked_sub(self.catalog_generated_at_ms).is_some_and(|age|age<=MAX_CATALOG_PRICE_AGE_MS)
            &&self.verified_valid_from_ms>0&&self.verified_valid_from_ms<=at
            &&at<self.verified_valid_until_exclusive_ms
    }
}


/// Currency multiplied by 10^12 (rate micros per million tokens * count).
/// No floating point or intermediate rounding.
pub type CostNumerator=u128;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Strategy{Optimal,HotHold,AutoCompact,Stop}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReaderRole{Translator,Assistant}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Plan{Stop,HotHoldPassive,HotHoldRefresh,AutoCompact}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum CacheBilling{
    /// Explicitly known non-cached text route, not an unknown cache policy.
    Uncached,
    /// Misses billed as ordinary input; no separately billed cache write.
    ImplicitRead,
    /// Separately billed cacheable prefix on miss. A current exact tariff
    /// for that actual cache-write option is required; reference-only TTL
    /// figures cannot be converted into a tariff.
    ExplicitWrite,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum TierBasis{
    /// Only currently supported tier interpretation. Caller must know that
    /// provider thresholds use total input including cache reads/writes.
    TotalInput,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ActualLimits{pub context:u64,pub input:u64,pub output:u64}
/// Exact current model/provider route identified by the host, never inferred
/// from an ACP display name or a canonical model-only catalog hit. These
/// fields do not authorize anything. Actual limits and billing are separate
/// from the reference catalog; a future adapter must establish both.
pub struct AcceptedOffer<'a>{
    pub provider_id:&'a str,pub api_model_id:&'a str,
    pub current:bool,pub text_supported:bool,pub limits:ActualLimits,
    pub billing:CacheBilling,pub tier_basis:TierBasis,
}
/// Actual provider counters. None means missing observation, not zero.
/// For an explicitly reviewed Uncached/ImplicitRead route an unreported
/// non-applicable write counter should be normalized by the caller to Some(0).
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ObservedUsage{
    pub reported_input:Option<u64>,pub read:Option<u64>,pub write:Option<u64>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct NormalizedInput{pub total:u64,pub fresh:u64,pub read:u64,pub write:u64}
impl ObservedUsage{
    pub fn normalize(self,basis:ReadTokenBasis)->Option<NormalizedInput>{
        let reported=self.reported_input?;let read=self.read?;let write=self.write?;
        let cache=read.checked_add(write)?;
        let (total,fresh)=match basis{
            ReadTokenBasis::Fresh=>(reported.checked_add(cache)?,reported),
            ReadTokenBasis::Inclusive=>(reported,reported.checked_sub(cache)?),
        };
        Some(NormalizedInput{total,fresh,read,write})
    }
}
/// Same reviewed retained document/role/dialogue prefix. A changed config,
/// source, or prefix must invalidate the reusable-read observation first.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ContextObservation{
    pub usage:ObservedUsage,pub retained_prefix_tokens:u64,
    /// The exact document+role prefix is retained across any future compaction.
    pub fixed_document_role_tokens:u64,pub cacheable_prefix_tokens:u64,
    /// Host proved the observed prior hit corresponds to this exact prefix.
    /// A generic provider-wide hit rate is NOT such proof.
    pub reusable_read_tokens:Option<u64>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct CacheObservation{
    /// Explicit provider-specific estimate from actual cache age/policy.
    /// It is never derived from process liveness or model catalog price.
    pub remaining_seconds:u32,
}
/// All offsets are relative to the current assessment time. Local billing
/// time must come from a caller's verified provider-timezone conversion.
/// We never project DST or holidays using the machine clock.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct BillingTime{pub offset_seconds:u32,pub provider_local:Option<ProviderLocalTime>}
/// Expected next question and conservative maximum output, both counted for
/// this actual route. These are hypothetical *fixed-size* requests, not an
/// admission bound for another prompt or a provider-reported future charge.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct NextTurn{pub suffix_tokens:u64,pub output_tokens:u64,pub time:BillingTime}
/// Optional separately reviewed, actual same-prefix cache renewal mechanism.
/// None is the production-safe default. Generic ACP ping, session polling,
/// or an arbitrary chat prompt do not establish this mechanism.
pub struct KeepWarm<'a>{
    pub reviewed_same_prefix_refresh:bool,
    pub ttl_after_refresh_seconds:u32,
    pub suffix_tokens:u64,pub output_tokens:u64,
    pub steps:&'a [BillingTime],
}
/// Optional separately reviewed same-offer, tool-free single compaction call.
/// Its output must be bounded and the proposed replacement prefix strictly
/// smaller. This policy doesn't produce, accept or install a summary.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Compaction{
    pub reviewed_same_offer_tool_free:bool,
    pub instruction_tokens:u64,pub max_summary_tokens:u64,
    pub compacted_prefix_tokens:u64,pub compacted_cacheable_tokens:u64,
    pub time:BillingTime,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Budget<'a>{
    pub currency:&'a str,pub ceiling:CostNumerator,
    /// Actual settled plus conservatively reserved/uncertain prior spend.
    pub spent_and_reserved:CostNumerator,pub maintenance_calls_remaining:u8,
    /// None = verified no earlier maintenance call on this logical session.
    pub since_last_maintenance_seconds:Option<u32>,
}
pub struct Input<'a>{
    pub role:ReaderRole,pub strategy:Strategy,pub overview:&'a ModelOverview,
    pub accepted:AcceptedOffer<'a>,pub observed:ContextObservation,
    pub pricing:Option<PricingWitness>,
    pub cache:Option<CacheObservation>,pub next:Option<NextTurn>,
    pub reviewed_cold_continuation:bool,pub keep_warm:Option<KeepWarm<'a>>,
    pub compact:Option<Compaction>,pub budget:Budget<'a>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Reason{
    TranslationOneShot,NoExpectedReturn,ExplicitStop,MinEstimatedCost,RequestedStrategy,
    NoFeasiblePricedPlan,RouteOrCapacityUnknown,CurrencyOrBudgetInvalid,PriceFreshnessUnavailable,
    MissingUsage,InvalidForecast,ContinuationUnavailable,CacheUnavailable,
    RefreshUnavailable,CompactionUnavailable,CadenceLimit,ContextLimit,
    TariffUnknown(PriceMeter),TariffAmbiguous(PriceMeter),TariffUnsourced(PriceMeter),
    BillingTimeUnknown,ArithmeticOverflow,BudgetExceeded,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Quote{
    /// Expected token cost across maintenance and one next user turn.
    pub estimate:CostNumerator,
    /// Conservative envelope: highest relevant input meter per cacheable
    /// token, even if cache hit is lost or a write occurs, plus all output.
    /// This is valid only at the quoted sizes/times and actual billing mode.
    pub upper_bound:CostNumerator,
    pub idle_upper_bound:CostNumerator,pub maintenance_calls:u8,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Candidate{pub plan:Plan,pub quote:Result<Quote,Reason>}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct Decision{
    pub selected:Plan,pub quote:Option<Quote>,pub reason:Reason,
    pub candidates:Vec<Candidate>,
}
type Result<T,E=Reason>=std::result::Result<T,E>;
fn stop(reason:Reason,candidates:Vec<Candidate>,quote:Option<Quote>)->Decision{
    Decision{selected:Plan::Stop,quote,reason,candidates}
}
/// Explicit projection for an actual host that lacks the exact inputs to
/// construct `Input`. No dummy offer, guessed route or fabricated zero
/// counters. The local fail-safe is advisory; it never closes an actor.
pub fn unavailable(role:ReaderRole,strategy:Strategy,missing:Reason)->Decision{
    let reason=if role==ReaderRole::Translator{Reason::TranslationOneShot}
        else if strategy==Strategy::Stop{Reason::ExplicitStop}else{missing};
    stop(reason,vec![],None)
}
fn capability(overview:&ModelOverview,key:&str)->Option<bool>{
    overview.offer.capabilities.get(key).or_else(||overview.model.capabilities.get(key))?.as_bool()
}
fn actual_limits(input:&Input<'_>)->Result<ActualLimits>{
    let a=&input.accepted;let o=input.overview;let l=a.limits;
    let reference_output=reference_output_limits(&o.model,Some(&o.offer)).ordinary;
    if !a.current||!a.text_supported||a.provider_id!=o.provider.id||a.provider_id!=o.offer.provider_id
        ||a.api_model_id!=o.offer.api_model_id||o.offer.model_id!=o.model.id
        ||capability(o,"text_input")!=Some(true)||capability(o,"text_output")!=Some(true)
        ||(a.billing!=CacheBilling::Uncached&&capability(o,"prompt_cache")!=Some(true))
        ||l.context==0||l.input==0||l.output==0||l.input>l.context||l.output>l.context
        ||o.context_window().is_some_and(|v|l.context>v)||o.max_input().is_some_and(|v|l.input>v)
        ||reference_output.is_some_and(|v|l.output>v){return Err(Reason::RouteOrCapacityUnknown)}
    Ok(l)
}
fn tariff(input:&Input<'_>,meter:PriceMeter,context:u64,time:Option<ProviderLocalTime>)->Result<u64>{
    match select_tariff(&input.overview.prices,input.accepted.provider_id,input.accepted.api_model_id,meter,context,time){
        TariffMatch::Unknown=>Err(Reason::TariffUnknown(meter)),TariffMatch::Ambiguous=>Err(Reason::TariffAmbiguous(meter)),
        TariffMatch::Known(row)=>{
            if row.source_url.as_ref().is_none_or(|url|url.is_empty()){return Err(Reason::TariffUnsourced(meter))}
            if (row.time_start_minute.is_some()||row.time_end_minute.is_some()||row.weekday_mask.is_some_and(|m|m!=0x7f))
                &&(time.is_none()||input.overview.provider.timezone.is_none()){return Err(Reason::BillingTimeUnknown)}
            row.rate_micros_per_million_tokens.ok_or(Reason::TariffUnknown(meter))
        }
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
struct Charge{estimate:CostNumerator,upper:CostNumerator}
fn sum(a:u128,b:u128)->Result<u128>{a.checked_add(b).ok_or(Reason::ArithmeticOverflow)}
fn quote_call(input:&Input<'_>,limits:ActualLimits,prefix:u64,cacheable:u64,expected_read:u64,
    suffix:u64,output:u64,time:BillingTime)->Result<Charge>{
    if !input.pricing.is_some_and(|w|w.covers(time.offset_seconds)){return Err(Reason::PriceFreshnessUnavailable)}
    let total=prefix.checked_add(suffix).ok_or(Reason::ArithmeticOverflow)?;
    if total==0||cacheable>prefix||expected_read>cacheable{return Err(Reason::InvalidForecast)}
    if total>limits.input||output>limits.output||total.checked_add(output).is_none_or(|n|n>limits.context){return Err(Reason::ContextLimit)}
    if input.accepted.billing==CacheBilling::Uncached&&(cacheable!=0||expected_read!=0){return Err(Reason::CacheUnavailable)}
    // Every token has exactly one mutually exclusive billing category.
    let miss=cacheable-expected_read;
    let write=if input.accepted.billing==CacheBilling::ExplicitWrite{miss}else{0};
    let fresh=total-expected_read-write;
    let plain=total-cacheable;
    // Even if expected hits cover everything, retain ordinary input
    // rate in the ceiling: a cacheable token may be billed fresh rather
    // than written/read. Never make missing input price into free traffic.
    let tier_context=match input.accepted.tier_basis{TierBasis::TotalInput=>total};
    let input_rate=tariff(input,PriceMeter::Input,tier_context,time.provider_local)?;
    let read_rate=if cacheable>0{
        tariff(input,PriceMeter::CacheRead,tier_context,time.provider_local)?
    }else{0};
    let write_rate=if cacheable>0&&input.accepted.billing==CacheBilling::ExplicitWrite{
        tariff(input,PriceMeter::CacheWrite,tier_context,time.provider_local)?
    }else{0};
    let output_rate=if output>0{tariff(input,PriceMeter::Output,tier_context,time.provider_local)?}else{0};
    let out=exact_cost_numerator(output_rate,output);
    let estimate=sum(sum(exact_cost_numerator(input_rate,fresh),exact_cost_numerator(read_rate,expected_read))?,
        sum(exact_cost_numerator(write_rate,write),out)?)?;
    let max_cache_meter=input_rate.max(read_rate).max(write_rate);
    let upper=sum(sum(exact_cost_numerator(input_rate,plain),exact_cost_numerator(max_cache_meter,cacheable))?,out)?;
    Ok(Charge{estimate,upper})
}
fn combine(idle:Charge,next:Charge,calls:u8)->Result<Quote>{
    Ok(Quote{estimate:sum(idle.estimate,next.estimate)?,upper_bound:sum(idle.upper,next.upper)?,
        idle_upper_bound:idle.upper,maintenance_calls:calls})
}
fn ensure_budget(input:&Input<'_>,quote:Quote)->Result<Quote>{
    let b=input.budget;
    if quote.maintenance_calls>b.maintenance_calls_remaining{return Err(Reason::CadenceLimit)}
    if quote.upper_bound>b.ceiling.checked_sub(b.spent_and_reserved).ok_or(Reason::BudgetExceeded)?{return Err(Reason::BudgetExceeded)}
    Ok(quote)
}
fn valid_cache(input:&Input<'_>,normalized:NormalizedInput)->Result<(u64,u32)>{
    let p=input.observed;let hits=p.reusable_read_tokens.ok_or(Reason::CacheUnavailable)?;
    let ttl=input.cache.ok_or(Reason::CacheUnavailable)?.remaining_seconds;
    if capability(input.overview,"prompt_cache")!=Some(true)||input.accepted.billing==CacheBilling::Uncached
        ||hits==0||hits>normalized.read||hits>p.cacheable_prefix_tokens||ttl==0||ttl>MAX_IDLE_HORIZON_SECONDS{return Err(Reason::CacheUnavailable)}
    Ok((hits,ttl))
}
fn next_charge(input:&Input<'_>,limits:ActualLimits,next:NextTurn,prefix:u64,cacheable:u64,read:u64)->Result<Charge>{
    quote_call(input,limits,prefix,cacheable,read,next.suffix_tokens,next.output_tokens,next.time)
}
const ZERO:Charge=Charge{estimate:0,upper:0};
fn can_act(input:&Input<'_>,offset:u32)->bool{
    input.budget.since_last_maintenance_seconds.is_none_or(|s|s.saturating_add(offset)>=MIN_MAINTENANCE_INTERVAL_SECONDS)
}
fn evaluate(input:&Input<'_>,limits:ActualLimits,normalized:NormalizedInput,next:NextTurn,plan:Plan)->Result<Quote>{
    let p=input.observed;let horizon=next.time.offset_seconds;
    let next_full=|read|next_charge(input,limits,next,p.retained_prefix_tokens,p.cacheable_prefix_tokens,read);
    let quote=match plan{
        Plan::Stop=>{
            if !input.reviewed_cold_continuation{return Err(Reason::ContinuationUnavailable)}
            combine(ZERO,next_full(0)?,0)?
        }
        Plan::HotHoldPassive=>{
            let(hits,ttl)=valid_cache(input,normalized)?;
            if horizon>=ttl{return Err(Reason::CacheUnavailable)}
            combine(ZERO,next_full(hits)?,0)?
        }
        Plan::HotHoldRefresh=>{
            let(hits,mut expiry)=valid_cache(input,normalized)?;
            let plan=input.keep_warm.as_ref().ok_or(Reason::RefreshUnavailable)?;
            if !plan.reviewed_same_prefix_refresh||plan.steps.is_empty()||plan.steps.len()>MAX_REFRESH_CALLS
                ||plan.ttl_after_refresh_seconds<MIN_MAINTENANCE_INTERVAL_SECONDS
                ||plan.ttl_after_refresh_seconds>MAX_IDLE_HORIZON_SECONDS{return Err(Reason::RefreshUnavailable)}
            let mut prev=None::<u32>;let mut idle=ZERO;
            for time in plan.steps{
                let at=time.offset_seconds;
                if at<MIN_MAINTENANCE_INTERVAL_SECONDS||at>=horizon||at>=expiry||!can_act(input,at)
                    ||prev.is_some_and(|last|at.checked_sub(last).is_none_or(|d|d<MIN_MAINTENANCE_INTERVAL_SECONDS)){return Err(Reason::CadenceLimit)}
                let charge=quote_call(input,limits,p.retained_prefix_tokens,p.cacheable_prefix_tokens,hits,
                    plan.suffix_tokens,plan.output_tokens,*time)?;
                idle=Charge{estimate:sum(idle.estimate,charge.estimate)?,upper:sum(idle.upper,charge.upper)?};
                expiry=at.checked_add(plan.ttl_after_refresh_seconds).ok_or(Reason::ArithmeticOverflow)?;prev=Some(at);
            }
            if horizon>=expiry{return Err(Reason::CacheUnavailable)}
            combine(idle,next_full(hits)?,plan.steps.len() as u8)?
        }
        Plan::AutoCompact=>{
            let c=input.compact.ok_or(Reason::CompactionUnavailable)?;
            if !c.reviewed_same_offer_tool_free||!input.reviewed_cold_continuation||c.time.offset_seconds!=0
                ||c.max_summary_tokens==0||c.instruction_tokens==0
                ||p.fixed_document_role_tokens.checked_add(c.max_summary_tokens).is_none_or(|n|c.compacted_prefix_tokens<n)
                ||c.compacted_prefix_tokens>=p.retained_prefix_tokens||c.compacted_cacheable_tokens>c.compacted_prefix_tokens{
                return Err(Reason::CompactionUnavailable)
            }
            if !can_act(input,0){return Err(Reason::CadenceLimit)}
            // Reuse observed read only with valid exact same prefix/TTL.
            // Whether a dedicated helper actually shares it is unproven:
            // conservatively quote the summary helper cold.
            let charge=quote_call(input,limits,p.retained_prefix_tokens,p.cacheable_prefix_tokens,0,
                c.instruction_tokens,c.max_summary_tokens,c.time)?;
            combine(charge,next_charge(input,limits,next,c.compacted_prefix_tokens,c.compacted_cacheable_tokens,0)?,1)?
        }
    };
    ensure_budget(input,quote)
}
/// Compare only complete, known estimates. Incomparable/unsupported options
/// retain a reason, not a zero cost. If no safe estimate exists, Stop is the
/// local fail-safe with no autonomous network call and no claim of savings.
/// A requested strategy never silently calls a different maintenance lane.
pub fn decide(input:&Input<'_>)->Decision{
    if input.role==ReaderRole::Translator{return stop(Reason::TranslationOneShot,vec![],None)}
    if input.strategy==Strategy::Stop{return stop(Reason::ExplicitStop,vec![],None)}
    let Some(next)=input.next else{return stop(Reason::NoExpectedReturn,vec![],None)};
    if !input.pricing.is_some_and(|w|w.covers(0)&&w.covers(next.time.offset_seconds)){return stop(Reason::PriceFreshnessUnavailable,vec![],None)}
    let limits=match actual_limits(input){Ok(v)=>v,Err(e)=>return stop(e,vec![],None)};
    if input.overview.provider.currency.as_deref()!=Some(input.budget.currency)||input.budget.currency.is_empty()
        ||input.budget.spent_and_reserved>input.budget.ceiling{return stop(Reason::CurrencyOrBudgetInvalid,vec![],None)}
    if next.time.offset_seconds==0||next.time.offset_seconds>MAX_IDLE_HORIZON_SECONDS
        ||next.suffix_tokens==0||next.output_tokens==0{return stop(Reason::InvalidForecast,vec![],None)}
    let Some(normalized)=input.overview.provider.read_basis.and_then(|b|input.observed.usage.normalize(b))else{
        return stop(Reason::MissingUsage,vec![],None)
    };
    let p=input.observed;
    if p.retained_prefix_tokens==0||p.retained_prefix_tokens>limits.context||p.cacheable_prefix_tokens>p.retained_prefix_tokens
        ||p.fixed_document_role_tokens==0||p.fixed_document_role_tokens>p.retained_prefix_tokens
        ||normalized.total==0||normalized.total>limits.input
        ||(input.accepted.billing==CacheBilling::Uncached&&(p.cacheable_prefix_tokens!=0||normalized.read!=0||normalized.write!=0))
        ||(input.accepted.billing==CacheBilling::ImplicitRead&&normalized.write!=0){
        return stop(Reason::InvalidForecast,vec![],None)
    }
    let candidates=[Plan::Stop,Plan::HotHoldPassive,Plan::HotHoldRefresh,Plan::AutoCompact].into_iter().map(|plan|
        Candidate{plan,quote:evaluate(input,limits,normalized,next,plan)}).collect::<Vec<_>>();
    let permitted=|plan|match input.strategy{
        Strategy::Optimal=>true,Strategy::HotHold=>matches!(plan,Plan::HotHoldPassive|Plan::HotHoldRefresh),
        Strategy::AutoCompact=>plan==Plan::AutoCompact,Strategy::Stop=>plan==Plan::Stop,
    };
    // In equal-cost cases prefer fewer extra calls, then Stop, then passive.
    let selected=candidates.iter().filter(|c|permitted(c.plan)).filter_map(|c|c.quote.ok().map(|q|(c.plan,q)))
        .min_by_key(|(plan,q)|(q.estimate,q.maintenance_calls,match plan{Plan::Stop=>0,Plan::HotHoldPassive=>1,Plan::HotHoldRefresh=>2,Plan::AutoCompact=>3}));
    match selected{
        Some((plan,quote))=>Decision{selected:plan,quote:Some(quote),reason:if input.strategy==Strategy::Optimal{Reason::MinEstimatedCost}else{Reason::RequestedStrategy},candidates},
        None=>stop(Reason::NoFeasiblePricedPlan,candidates,None),
    }
}

/// A warning receipt is host-local UI state, never a send or launch grant.
/// Actual per-worker actor/epoch/config and source review gates stay intact.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ConfigStamp{
    /// Opaque host-owned logical reader session and physical actor identities.
    /// No raw model/profile, transcript, provider key or path.
    pub actor:[u8;16],pub revision:u64,
    /// Canonical accepted saved-profile revision and actual model/options/
    /// route digest; excludes physical actor, volatile counters and document.
    pub fingerprint:[u8;32],
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ConfigNotice{Initial,Unchanged,CacheRiskPending}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ConfigNoticeError{InvalidStamp,StaleOrUnreviewedActor,StaleNotice,ActorHistoryLimit}
#[derive(Default)]
pub struct ConfigWarning{
    current:Option<ConfigStamp>,pending:Option<ConfigStamp>,retired:Vec<[u8;16]>,
}
impl ConfigWarning{
    /// Called only AFTER the actual current configuration has been accepted
    /// by the owned provider worker. Actor rotation requires explicit
    /// reviewed replacement and retirement proof from the host; never use
    /// an arbitrary incoming revision/event as acceptance.
    pub fn accepted(&mut self,stamp:ConfigStamp,reviewed_actor_rotation:bool)->Result<ConfigNotice,ConfigNoticeError>{
        if stamp.actor==[0;16]||stamp.revision==0||stamp.fingerprint==[0;32]{return Err(ConfigNoticeError::InvalidStamp)}
        let notice=match self.current{
            None=>ConfigNotice::Initial,
            Some(previous) if previous==stamp=>return Ok(if self.pending.is_some(){ConfigNotice::CacheRiskPending}else{ConfigNotice::Unchanged}),
            Some(previous) if previous.actor==stamp.actor&&stamp.revision>previous.revision=>{
                // A revision-only notification (label/options list, same
                // accepted values) is not a cache-risk change. Keep a real
                // unshown warning pending and retarget it to the live stamp.
                if previous.fingerprint==stamp.fingerprint&&self.pending.is_none(){ConfigNotice::Unchanged}else{ConfigNotice::CacheRiskPending}
            },
            Some(previous) if previous.actor!=stamp.actor&&reviewed_actor_rotation&&!self.retired.contains(&stamp.actor)=>{
                if self.retired.len()>=128{return Err(ConfigNoticeError::ActorHistoryLimit)}
                self.retired.push(previous.actor);
                // An explicitly reopened physical actor using the same
                // accepted configuration is not a new config warning.
                // Preserve an unshown pending warning, if any, for its
                // new exact live actor. Fingerprint includes the *saved*
                // profile revision and accepted values, not epoch/revision.
                if previous.fingerprint==stamp.fingerprint&&self.pending.is_none(){ConfigNotice::Unchanged}else{ConfigNotice::CacheRiskPending}
            },
            Some(_)=>return Err(ConfigNoticeError::StaleOrUnreviewedActor),
        };
        self.current=Some(stamp);
        self.pending=(notice==ConfigNotice::CacheRiskPending).then_some(stamp);
        Ok(notice)
    }
    pub fn pending_notice(&self)->Option<ConfigStamp>{self.pending}
    /// A renderer acknowledges the exact warning only after showing it.
    /// A failed display remains pending; a newer acceptance supersedes it.
    /// This receipt is emphatically not acceptance of a continuation prompt.
    pub fn mark_shown(&mut self,stamp:ConfigStamp)->Result<(),ConfigNoticeError>{
        if self.current!=Some(stamp)||self.pending!=Some(stamp){return Err(ConfigNoticeError::StaleNotice)}
        self.pending=None;Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Model,Provider,Offer,Price};
    use serde_json::json;
    fn fixture(basis:ReadTokenBasis)->ModelOverview{
        let mut prices=vec![];
        for (meter,rate) in [(PriceMeter::Input,10),(PriceMeter::CacheRead,1),(PriceMeter::CacheWrite,20),(PriceMeter::Output,10)]{
            prices.push(Price{id:meter.as_str().into(),provider_id:"owned".into(),api_model_id:"model-v1".into(),meter,
                rate_micros_per_million_tokens:Some(rate),context_min_tokens:None,context_max_tokens_exclusive:None,
                time_start_minute:None,time_end_minute:None,weekday_mask:None,source_url:Some("https://example.invalid/synthetic-price".into())});
        }
        ModelOverview{
            model:Model{id:"canonical".into(),vendor:"fixture".into(),name:"Fixture".into(),family:None,
                context_window:Some(10000),max_input:Some(9000),max_output:Some(1000),description:None,
                capabilities:json!({"text_input":true,"text_output":true,"prompt_cache":true}),parameters:json!({}),source_url:None},
            provider:Provider{id:"owned".into(),name:"Owned fixture".into(),base_url:None,protocol:"fixture".into(),
                currency:Some("USD".into()),timezone:Some("UTC".into()),read_basis:Some(basis),source_url:None},
            offer:Offer{provider_id:"owned".into(),api_model_id:"model-v1".into(),model_id:"canonical".into(),
                context_override:None,input_override:None,output_override:None,capabilities:json!({}),parameters:json!({}),source_url:None},
            prices,
        }
    }
    fn time(offset_seconds:u32,minute:u16)->BillingTime{BillingTime{offset_seconds,provider_local:Some(ProviderLocalTime{weekday:0,minute})}}
    fn case(o:&ModelOverview)->Input<'_>{
        Input{role:ReaderRole::Assistant,strategy:Strategy::Optimal,overview:o,
            accepted:AcceptedOffer{provider_id:"owned",api_model_id:"model-v1",current:true,text_supported:true,
                limits:ActualLimits{context:10000,input:9000,output:1000},billing:CacheBilling::ImplicitRead,tier_basis:TierBasis::TotalInput},
            observed:ContextObservation{usage:ObservedUsage{reported_input:Some(1000),read:Some(800),write:Some(0)},
                retained_prefix_tokens:1000,fixed_document_role_tokens:100,cacheable_prefix_tokens:800,reusable_read_tokens:Some(800)},
            pricing:Some(PricingWitness{catalog_version:1,current_catalog_version:1,catalog_generated_at_ms:1_000_000,
                assessment_now_ms:1_010_000,verified_valid_from_ms:1_000_000,verified_valid_until_exclusive_ms:100_000_000}),
            cache:Some(CacheObservation{remaining_seconds:300}),
            next:Some(NextTurn{suffix_tokens:100,output_tokens:100,time:time(120,2)}),
            reviewed_cold_continuation:true,keep_warm:None,compact:None,
            budget:Budget{currency:"USD",ceiling:1_000_000,spent_and_reserved:0,maintenance_calls_remaining:3,since_last_maintenance_seconds:None}}
    }
    fn candidate(d:&Decision,plan:Plan)->Result<Quote>{d.candidates.iter().find(|c|c.plan==plan).unwrap().quote}
    #[test]fn passive_is_cheaper_but_budget_reserves_full_miss_and_unknown_is_not_free(){
        let o=fixture(ReadTokenBasis::Inclusive);let mut input=case(&o);
        let d=decide(&input);assert_eq!(d.selected,Plan::HotHoldPassive);
        assert_eq!(d.quote.unwrap().estimate,4800);
        assert_eq!(d.quote.unwrap().upper_bound,12000);
        assert_eq!(candidate(&d,Plan::Stop).unwrap().estimate,12000);
        input.budget.ceiling=11999;assert_eq!(decide(&input).selected,Plan::Stop);
        assert_eq!(candidate(&decide(&input),Plan::HotHoldPassive),Err(Reason::BudgetExceeded));
        input.budget.ceiling=12000;assert_eq!(decide(&input).selected,Plan::HotHoldPassive);
        input.cache=None;let d=decide(&input);assert_eq!(d.selected,Plan::Stop);assert_eq!(d.reason,Reason::MinEstimatedCost);
        assert_eq!(candidate(&d,Plan::HotHoldPassive),Err(Reason::CacheUnavailable));
        input.role=ReaderRole::Translator;assert_eq!(decide(&input).reason,Reason::TranslationOneShot);
    }
    #[test]fn refresh_plan_has_explicit_ttl_cadence_and_session_budget(){
        let mut o=fixture(ReadTokenBasis::Inclusive);
        let steps=[time(180,3)];let mut input=case(&o);
        input.next.as_mut().unwrap().time=time(400,6);
        input.keep_warm=Some(KeepWarm{reviewed_same_prefix_refresh:true,ttl_after_refresh_seconds:300,suffix_tokens:1,output_tokens:1,steps:&steps});
        let d=decide(&input);assert_eq!(d.selected,Plan::HotHoldRefresh);
        assert_eq!(d.quote.unwrap().estimate,7620);assert_eq!(d.quote.unwrap().upper_bound,22020);
        input.budget.maintenance_calls_remaining=0;assert_eq!(candidate(&decide(&input),Plan::HotHoldRefresh),Err(Reason::CadenceLimit));
        input.budget.maintenance_calls_remaining=3;input.strategy=Strategy::HotHold;
        input.budget.ceiling=22019;assert_eq!(decide(&input).reason,Reason::NoFeasiblePricedPlan);
        input.budget.ceiling=22020;assert_eq!(decide(&input).selected,Plan::HotHoldRefresh);
        let bad=[time(30,0),time(45,0)];
        input.keep_warm.as_mut().unwrap().steps=&bad;
        assert_eq!(candidate(&decide(&input),Plan::HotHoldRefresh),Err(Reason::CadenceLimit));
        input.keep_warm.as_mut().unwrap().steps=&steps;
        input.keep_warm.as_mut().unwrap().reviewed_same_prefix_refresh=false;
        assert_eq!(candidate(&decide(&input),Plan::HotHoldRefresh),Err(Reason::RefreshUnavailable));
        // Missing/unsourced tariff cannot be treated as a provider's free operation.
        o.prices.iter_mut().find(|p|p.meter==PriceMeter::CacheRead).unwrap().rate_micros_per_million_tokens=None;
        let mut input=case(&o);input.strategy=Strategy::HotHold;
        assert_eq!(candidate(&decide(&input),Plan::HotHoldPassive),Err(Reason::TariffUnknown(PriceMeter::CacheRead)));
    }
    #[test]fn separate_write_and_fresh_inclusive_usage_are_exact(){
        assert_eq!(ObservedUsage{reported_input:Some(100),read:Some(20),write:Some(30)}.normalize(ReadTokenBasis::Fresh),
            Some(NormalizedInput{total:150,fresh:100,read:20,write:30}));
        assert_eq!(ObservedUsage{reported_input:Some(150),read:Some(20),write:Some(30)}.normalize(ReadTokenBasis::Inclusive),
            Some(NormalizedInput{total:150,fresh:100,read:20,write:30}));
        assert!(ObservedUsage{reported_input:Some(20),read:Some(20),write:Some(1)}.normalize(ReadTokenBasis::Inclusive).is_none());
        assert!(ObservedUsage{reported_input:Some(20),read:None,write:Some(0)}.normalize(ReadTokenBasis::Fresh).is_none());
        let mut o=fixture(ReadTokenBasis::Inclusive);
        let mut input=case(&o);input.accepted.billing=CacheBilling::ExplicitWrite;
        let d=decide(&input);assert_eq!(d.selected,Plan::HotHoldPassive);
        assert_eq!(d.quote.unwrap().estimate,4800);assert_eq!(d.quote.unwrap().upper_bound,20000);
        assert_eq!(candidate(&d,Plan::Stop).unwrap().estimate,20000);
        // Reference-only TTL rates remain unknown, never fabricated zero.
        o.prices.iter_mut().find(|p|p.meter==PriceMeter::CacheWrite).unwrap().rate_micros_per_million_tokens=None;
        let mut input=case(&o);input.accepted.billing=CacheBilling::ExplicitWrite;
        let d=decide(&input);assert_eq!(d.reason,Reason::NoFeasiblePricedPlan);
        assert_eq!(candidate(&d,Plan::HotHoldPassive),Err(Reason::TariffUnknown(PriceMeter::CacheWrite)));
    }
    #[test]fn cross_tier_and_time_quotes_over_exact_provider_offer(){
        // A long-context future turn costs much more after the time/tier boundary;
        // a separately reviewed short summary now and small next-turn wins.
        let mut o=fixture(ReadTokenBasis::Inclusive);
        o.prices.clear();
        for (meter,base) in [(PriceMeter::Input,10),(PriceMeter::CacheRead,1),(PriceMeter::CacheWrite,20),(PriceMeter::Output,10)]{
            for (long,lo,hi) in [(false,None,Some(1100)),(true,Some(1100),None)]{
                for (peak,start,end) in [(false,0,5),(true,5,1440)]{
                    o.prices.push(Price{id:format!("{meter:?}-{long}-{peak}"),provider_id:"owned".into(),api_model_id:"model-v1".into(),
                        meter,rate_micros_per_million_tokens:Some(if long&&peak{base*10}else{base}),
                        context_min_tokens:lo,context_max_tokens_exclusive:hi,time_start_minute:Some(start),time_end_minute:Some(end),
                        weekday_mask:None,source_url:Some("https://example.invalid/fixture".into())});
                }
            }
        }
        let mut input=case(&o);input.next.as_mut().unwrap().time=time(600,10);input.cache=None;
        input.compact=Some(Compaction{reviewed_same_offer_tool_free:true,instruction_tokens:20,max_summary_tokens:50,
            compacted_prefix_tokens:200,compacted_cacheable_tokens:0,time:time(0,0)});
        let d=decide(&input);assert_eq!(d.selected,Plan::AutoCompact);assert_eq!(d.quote.unwrap().estimate,14700);
        assert_eq!(candidate(&d,Plan::Stop).unwrap().estimate,120000);
        input.budget.since_last_maintenance_seconds=Some(59);
        assert_eq!(candidate(&decide(&input),Plan::AutoCompact),Err(Reason::CadenceLimit));
        input.budget.since_last_maintenance_seconds=Some(60);
        input.next.as_mut().unwrap().time.provider_local=None;
        assert_eq!(candidate(&decide(&input),Plan::AutoCompact),Err(Reason::TariffUnknown(PriceMeter::Input)));
        input.accepted.api_model_id="wrong";assert_eq!(decide(&input).reason,Reason::RouteOrCapacityUnknown);
    }
    #[test]fn fixed_effective_price_window_and_gemini_like_write_change(){
        // Synthetic fixed UTC boundary for arithmetic only. The official
        // announcement does NOT identify a real exact UTC cutover instant.
        let boundary=20_000_000;
        let mut o=fixture(ReadTokenBasis::Inclusive);
        o.model.context_window=Some(100000);o.model.max_input=Some(90000);
        for p in &mut o.prices{p.rate_micros_per_million_tokens=Some(match p.meter{
            PriceMeter::Input=>1_000_000,PriceMeter::CacheRead=>50_000,
            PriceMeter::CacheWrite=>1_250_000,PriceMeter::Output=>1_000_000,
        });}
        let limits=ActualLimits{context:100000,input:90000,output:1000};
        let mut input=case(&o);input.accepted.limits=limits;
        let pre=PricingWitness{catalog_version:1,current_catalog_version:1,catalog_generated_at_ms:1_000_000,
            assessment_now_ms:boundary-1000,verified_valid_from_ms:1_000_000,verified_valid_until_exclusive_ms:boundary};
        input.pricing=Some(pre);
        let miss=quote_call(&input,limits,10000,10000,0,0,0,time(0,0)).unwrap();
        assert_eq!(miss.estimate,10_000*1_000_000);
        assert_eq!(quote_call(&input,limits,10000,10000,0,0,0,time(1,0)),Err(Reason::PriceFreshnessUnavailable));
        let post=PricingWitness{catalog_version:2,current_catalog_version:2,catalog_generated_at_ms:boundary,
            assessment_now_ms:boundary,verified_valid_from_ms:boundary,verified_valid_until_exclusive_ms:boundary+60_000};
        input.pricing=Some(post);input.accepted.billing=CacheBilling::ExplicitWrite;
        let miss=quote_call(&input,limits,10000,10000,0,0,0,time(0,0)).unwrap();
        assert_eq!(miss.estimate,12_500*1_000_000);
        let hit=quote_call(&input,limits,10000,10000,10000,0,0,time(0,0)).unwrap();
        assert_eq!(hit.estimate,500*1_000_000);assert_eq!(hit.upper,12_500*1_000_000);
        input.pricing=None;assert_eq!(decide(&input).reason,Reason::PriceFreshnessUnavailable);
        input.pricing=Some(PricingWitness{current_catalog_version:3,..post});
        assert!(!input.pricing.unwrap().covers(0));
        input.pricing=Some(PricingWitness{assessment_now_ms:boundary+MAX_CATALOG_PRICE_AGE_MS+1,
            verified_valid_until_exclusive_ms:u64::MAX,..post});
        assert!(!input.pricing.unwrap().covers(0));
        o.prices.iter_mut().find(|p|p.meter==PriceMeter::CacheWrite).unwrap().rate_micros_per_million_tokens=None;
        let mut input=case(&o);input.accepted.limits=limits;input.accepted.billing=CacheBilling::ExplicitWrite;input.pricing=Some(post);
        assert_eq!(quote_call(&input,limits,10000,10000,0,0,0,time(0,0)),Err(Reason::TariffUnknown(PriceMeter::CacheWrite)));
    }
    #[test]fn warning_is_exact_once_after_display_and_never_authority(){
        let a=ConfigStamp{actor:[1;16],revision:1,fingerprint:[1;32]};
        let b=ConfigStamp{revision:2,fingerprint:[2;32],..a};
        let c=ConfigStamp{actor:[2;16],revision:1,fingerprint:[3;32]};
        let mut w=ConfigWarning::default();
        assert_eq!(w.accepted(a,false),Ok(ConfigNotice::Initial));assert!(w.pending_notice().is_none());
        let revision_only=ConfigStamp{revision:2,..a};
        assert_eq!(w.accepted(revision_only,false),Ok(ConfigNotice::Unchanged));assert!(w.pending_notice().is_none());
        let b=ConfigStamp{revision:3,..b};
        assert_eq!(w.accepted(b,false),Ok(ConfigNotice::CacheRiskPending));assert_eq!(w.pending_notice(),Some(b));
        assert_eq!(w.mark_shown(a),Err(ConfigNoticeError::StaleNotice));
        assert_eq!(w.accepted(b,false),Ok(ConfigNotice::CacheRiskPending));
        // A same-value notification while the real warning is pending
        // transfers the notice to the exact current revision.
        let b_new=ConfigStamp{revision:4,..b};
        assert_eq!(w.accepted(b_new,false),Ok(ConfigNotice::CacheRiskPending));
        assert_eq!(w.mark_shown(b),Err(ConfigNoticeError::StaleNotice));
        assert_eq!(w.mark_shown(b_new),Ok(()));assert_eq!(w.accepted(b_new,false),Ok(ConfigNotice::Unchanged));
        let b_shown=ConfigStamp{revision:5,..b_new};
        assert_eq!(w.accepted(b_shown,false),Ok(ConfigNotice::Unchanged));assert!(w.pending_notice().is_none());
        assert_eq!(w.mark_shown(b_new),Err(ConfigNoticeError::StaleNotice));
        assert_eq!(w.accepted(a,false),Err(ConfigNoticeError::StaleOrUnreviewedActor));
        assert_eq!(w.accepted(c,false),Err(ConfigNoticeError::StaleOrUnreviewedActor));
        assert_eq!(w.accepted(c,true),Ok(ConfigNotice::CacheRiskPending));
        assert_eq!(w.accepted(b,true),Err(ConfigNoticeError::StaleOrUnreviewedActor));
        assert_eq!(w.mark_shown(c),Ok(()));
        let d=ConfigStamp{actor:[3;16],revision:1,..c};
        assert_eq!(w.accepted(d,true),Ok(ConfigNotice::Unchanged));assert!(w.pending_notice().is_none());
        let e=ConfigStamp{revision:2,fingerprint:[4;32],..d};
        assert_eq!(w.accepted(e,false),Ok(ConfigNotice::CacheRiskPending));
        let f=ConfigStamp{actor:[4;16],revision:1,..e};
        assert_eq!(w.accepted(f,true),Ok(ConfigNotice::CacheRiskPending));
        assert_eq!(w.mark_shown(e),Err(ConfigNoticeError::StaleNotice));assert_eq!(w.mark_shown(f),Ok(()));
    }
}
