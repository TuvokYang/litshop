//! Device-local, append-only turn observations. Nothing here grants an Agent
//! execution authority or stores prompts, outputs, credentials, paths, raw
//! tool arguments, provider session identifiers or account labels.
use crate::acp::{AcpEvent, NativeResearchPhase};
use crate::native_tool_timing::{NativeTimingAccumulator,NativeToolTimings};
use crate::acp_sessions::{SessionStatus, NegotiatedCapabilities};
use crate::agent_profiles::ConfigValue;
use crate::agent_telemetry::{
    AccountQuota, CanonicalTokens, ContextBreakdown, ContextUsage, CumulativeUsage,
    ModelCallUsage, QuotaMeterStatus, QuotaPoolState, ReportedCost, TelemetryUpdate, TokenUsage, TurnUsage, TurnUsageSource,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs,io::{Read,Write},path::{Path,PathBuf},time::{Instant,SystemTime,UNIX_EPOCH}};
use uuid::Uuid;
const MAX_CALL_RECORDS: usize=512;
const MAX_TOOL_IDS: usize=4096;
const MAX_RECORD_BYTES: usize=512*1024;
const MAX_DIRECTORY_ENTRIES:usize=100_000;
const MAX_SCAN_BYTES:u64=512*1024*1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum TurnOutcome {Completed,Cancelled,Failed,Interrupted,CancelledBeforeDispatch}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum TokenBasis {
    /// Exact provider-specific turn total. Never add observed calls to it.
    ProviderTurn,
    /// Sum of only the model-call events seen in this exact turn. The agent
    /// may omit internal calls or fail before reporting a call.
    ObservedModelCalls,
    /// Raw older response has ambiguous scope/semantics, not a known total.
    LegacyResponseUnknownScope,
    Unreported,
}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCounts {
    /// Distinct observed call IDs, even if first seen at terminal update.
    pub started:u64,
    pub completed:u64,
    pub failed:u64,
    pub denied:u64,
    pub unresolved:u64,
}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolObservation {
    /// Both channels are separate observations; no unjustified cross-channel
    /// identity assumption or combined count.
    pub provider:ToolCounts,
    pub native:ToolCounts,
    /// No standardized tool-round boundaries in ACP v1.
    pub rounds:Option<u64>,
    pub truncated:bool,
}
impl ToolObservation {
    /// Exact count of distinct observed invocations for this physical turn,
    /// after the separate provider/native per-ID reducers. With both
    /// channels present ACP does not supply a trustworthy cross-channel
    /// identity, so never add them and potentially count one call twice.
    /// Zero means only that no call was observed in either channel.
    pub fn exact_observed_calls(&self)->Option<u64>{
        if self.truncated||self.provider.started>0&&self.native.started>0{return None;}
        self.provider.started.checked_add(self.native.started)
    }
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnStatistics{
    pub tokens:CanonicalTokens,
    pub token_basis:TokenBasis,
    pub observed_model_calls:usize,
    pub tools:ToolObservation,
    pub elapsed_ms:u64,
    /// Generated output tokens divided by the whole observed wall turn.
    /// This includes tools/latency, not the model's generation-only TPS.
    pub average_tps:Option<f64>,
    /// Not derivable from token totals received without generation timing.
    pub max_tps:Option<f64>,
    /// Observed calls per minute of this wall turn, never account RPM quota.
    pub rpm:Option<f64>,
    pub cache_hit_percent:Option<f64>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigSelection{pub id:String,pub category:String,pub value:ConfigValue}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnConfigSnapshot{
    pub revision:u64,
    pub model:Option<String>,
    pub options:Vec<ConfigSelection>,
}
fn safe_identifier(s:&str)->bool{
    let lower=s.to_ascii_lowercase();
    !s.is_empty()&&s.len()<=160&&!s.starts_with('/')&&!s.contains("//")
        &&!s.as_bytes().get(1..3).is_some_and(|b|b==b":/")
        &&!["sk-","sk_","aiza","ghp_","gho_","github_pat_"].iter().any(|p|lower.starts_with(p))
        &&!s.contains("..")&&!s.contains("://")
        &&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'|b':'|b'/'|b'['|b']'))
        &&!(s.len()>=32&&s.bytes().all(|b|b.is_ascii_hexdigit())) // avoid opaque hashes/keys (model names normally contain letters beyond hex)
}
fn safe_identity(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')}
fn safe_value(v:&ConfigValue)->bool{match v{ConfigValue::Boolean(_)=>true,ConfigValue::Select(v)=>safe_identifier(v)||!v.is_empty()&&v.bytes().all(|b|b.is_ascii_digit())&&v.len()<=16}}
fn safe_model(s:&str)->Option<String>{safe_identifier(s).then(||s.to_owned())}
fn config_snapshot(caps:Option<&NegotiatedCapabilities>,revision:u64)->TurnConfigSnapshot{
    let mut out=TurnConfigSnapshot{revision,..Default::default()};
    let Some(caps)=caps else{return out};
    out.model=caps.current_model.as_deref().and_then(safe_model);
    for option in caps.options.iter().filter(|o|o.research_control_allowed()).take(32){
        let Some(category)=option.category.as_deref().filter(|v|safe_identifier(v))else{continue};
        if category=="model"{if let ConfigValue::Select(s)=&option.current{out.model=safe_model(s);}}
        if safe_identifier(&option.id)&&safe_value(&option.current){
            out.options.push(ConfigSelection{id:option.id.clone(),category:category.into(),value:option.current.clone()});
        }
    }
    out
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextReceipt{pub used:u64,pub size:u64,pub breakdown:Option<ContextBreakdown>}
impl From<&ContextUsage> for ContextReceipt{fn from(v:&ContextUsage)->Self{Self{used:v.used,size:v.size,breakdown:v.breakdown.clone()}}}
/// Exact numeric meter fields, opaque hashed identifiers; no raw account
/// labels or credential metadata are persisted.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaMeterReceipt{
    pub pool_sha256:String,pub meter_sha256:String,pub pool_state:Option<QuotaPoolState>,
    pub status:Option<QuotaMeterStatus>,pub used_percent:Option<f64>,pub used:Option<f64>,
    pub limit:Option<f64>,pub remaining:Option<f64>,pub unit:Option<String>,
    pub window:Option<String>,pub resets_at:Option<String>,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaReceipt{pub meters:Vec<QuotaMeterReceipt>,pub truncated:bool}
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn quota_receipt(q:&AccountQuota)->QuotaReceipt{
    let mut out=QuotaReceipt{meters:vec![],truncated:false};
    for p in &q.pools{
        let pool_sha256=sha(p.pool_id.as_bytes());
        for m in &p.meters{
            if out.meters.len()>=128{out.truncated=true;return out;}
            out.meters.push(QuotaMeterReceipt{
                pool_sha256:pool_sha256.clone(),meter_sha256:sha(m.meter_id.as_bytes()),pool_state:p.state,
                status:m.status,used_percent:m.used_percent,used:m.used,limit:m.limit,remaining:m.remaining,
                unit:m.unit.clone(),window:m.window.clone(),resets_at:m.resets_at.clone(),
            });
        }
    }
    out
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentReceipt {pub frame_sha256:String,pub acknowledged:bool}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnTelemetryRecord{
    /// Digest of the exact host JSON in the untrusted ACP content block; raw filenames
    /// and task labels are not duplicated into a second archive.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub environment:Option<EnvironmentReceipt>,
    pub id:String,
    pub local_session_id:String,
    /// Opaque local lifetime, independent of conversation label and remote ID.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub session_epoch:Option<String>,
    pub profile_id:String,
    pub profile_revision:u64,
    pub executable_sha256:String,
    pub turn:u64,
    pub started_at_unix_ms:u64,
    pub ended_at_unix_ms:u64,
    pub outcome:TurnOutcome,
    pub config_before:TurnConfigSnapshot,
    pub config_after:TurnConfigSnapshot,
    pub context_before:Option<ContextReceipt>,
    /// Only a newly observed context update, not the previous turn's value.
    pub context_after:Option<ContextReceipt>,
    pub cumulative_before:Option<TokenUsage>,
    pub cumulative_after:Option<TokenUsage>,
    pub cost_before:Option<ReportedCost>,
    pub cost_after:Option<ReportedCost>,
    pub quota_before:Option<QuotaReceipt>,
    pub quota_after:Option<QuotaReceipt>,
    /// Distinguishes an actual report/clear from no account update this turn.
    pub quota_after_observed:bool,
    pub reported_turn:Option<TurnUsage>,
    /// Raw exact values from model-call usage notifications, with safe model
    /// identifiers only. Additional observed calls are counted/aggregated.
    pub model_calls:Vec<ModelCallUsage>,
    pub model_calls_truncated:bool,
    pub statistics:TurnStatistics,
    /// Absent in immutable legacy receipts. Native admission/return timing only.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub native_tool_timing:Option<NativeToolTimings>,
}
fn cumulative(v:&ContextUsage)->Option<TokenUsage>{match &v.cumulative{CumulativeUsage::Reported(t)=>Some(t.clone()),_=>None}}
fn unix_ms()->u64{SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d|u64::try_from(d.as_millis()).ok()).unwrap_or(0)}
#[derive(Clone,Copy,PartialEq,Eq)]
enum CallOutcome{Pending,Completed,Failed,Denied,Uncertain}
fn observe_call(map:&mut BTreeMap<String,CallOutcome>,id:&str,observed:CallOutcome,truncated:&mut bool){
    if id.is_empty(){*truncated=true;return;}
    if let Some(old)=map.get_mut(id){
        if *old==CallOutcome::Pending{*old=observed;}
        else if observed!=CallOutcome::Pending&&*old!=observed{*old=CallOutcome::Uncertain;}
    }else if map.len()<MAX_TOOL_IDS{map.insert(id.to_owned(),observed);}
    else{*truncated=true;}
}
fn counts(map:&BTreeMap<String,CallOutcome>)->ToolCounts{
    let mut c=ToolCounts{started:map.len() as u64,..Default::default()};
    for v in map.values(){match v{CallOutcome::Completed=>c.completed+=1,CallOutcome::Failed=>c.failed+=1,CallOutcome::Denied=>c.denied+=1,_=>c.unresolved+=1}}
    c
}
pub struct TurnAccumulator{
    id:String,local_session_id:String,session_epoch:Option<String>,profile_id:String,profile_revision:u64,executable_sha256:String,turn:u64,
    started:Instant,started_at_unix_ms:u64,
    config_before:TurnConfigSnapshot,
    before:Option<ContextUsage>,after:Option<ContextUsage>, quota_before:Option<QuotaReceipt>,quota_after:Option<Option<QuotaReceipt>>,
    raw_turn:Option<TurnUsage>,model_calls:Vec<ModelCallUsage>,observed_model_calls:usize,aggregate:Option<CanonicalTokens>,
    provider_calls:BTreeMap<String,CallOutcome>,native_calls:BTreeMap<String,CallOutcome>,truncated:bool,native_timing:NativeTimingAccumulator,
}
impl TurnAccumulator{
    /// Worker invokes at actual prompt dispatch, never when a draft is queued.
    pub fn start(status:&SessionStatus,turn:u64)->Result<Self>{
        Self::start_inner(status,turn,None)
    }
    pub fn start_with_epoch(status:&SessionStatus,turn:u64,epoch:&str)->Result<Self>{
        ensure!(valid_uuid(epoch),"Invalid local session telemetry epoch");
        Self::start_inner(status,turn,Some(epoch.to_owned()))
    }
    fn start_inner(status:&SessionStatus,turn:u64,session_epoch:Option<String>)->Result<Self>{
        ensure!(turn>0&&safe_identity(&status.local_id)&&safe_identity(&status.binding.profile_id)&&status.binding.profile_revision>0,"Invalid turn identity");
        Ok(Self{id:Uuid::new_v4().to_string(),local_session_id:status.local_id.clone(),session_epoch,profile_id:status.binding.profile_id.clone(),
            profile_revision:status.binding.profile_revision,executable_sha256:status.binding.executable_sha256.clone(),turn,
            started:Instant::now(),started_at_unix_ms:unix_ms(),config_before:config_snapshot(status.negotiated.as_deref(),status.config_revision),
            before:status.usage.context.clone(),after:None,quota_before:status.usage.account_quota.as_ref().map(quota_receipt),quota_after:None,
            raw_turn:None,model_calls:vec![],observed_model_calls:0,aggregate:None,provider_calls:BTreeMap::new(),native_calls:BTreeMap::new(),truncated:false,native_timing:Default::default()})
    }
    /// Only events in the currently dispatched exact turn are passed here.
    /// No transcript text or arbitrary peer labels enter the record.
    pub fn observe(&mut self,event:&AcpEvent){
        if matches!(event,AcpEvent::NativeResearchTool{..}|AcpEvent::NativeResearchReceipt{..}|AcpEvent::NativeLifecycleReport{..}){
            self.native_timing.observe(&self.id,event,unix_ms(),u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
        match event{
            AcpEvent::Telemetry{update:TelemetryUpdate::Context(v)}=>self.after=Some(v.clone()),
            AcpEvent::Telemetry{update:TelemetryUpdate::Turn(v)}=>self.raw_turn=Some(v.clone()),
            AcpEvent::Telemetry{update:TelemetryUpdate::AccountQuota(v)}=>self.quota_after=Some(v.as_ref().map(quota_receipt)),
            AcpEvent::Telemetry{update:TelemetryUpdate::ModelCall(v)}=>{
                self.observed_model_calls=self.observed_model_calls.saturating_add(1);
                let canonical=CanonicalTokens::inclusive(&v.counts);
                if let Some(total)=&mut self.aggregate{total.add_observed(&canonical);}else{self.aggregate=Some(canonical);}
                if self.model_calls.len()<MAX_CALL_RECORDS{
                    self.model_calls.push(ModelCallUsage{model:v.model.as_deref().and_then(safe_model),counts:v.counts.clone()});
                }
            }
            AcpEvent::ToolStatus{id,status,..}=>{
                let outcome=match status.as_str(){"completed"=>CallOutcome::Completed,"failed"=>CallOutcome::Failed,
                    "pending"|"in_progress"|""=>CallOutcome::Pending,_=>CallOutcome::Uncertain};
                observe_call(&mut self.provider_calls,id,outcome,&mut self.truncated);
            }
            AcpEvent::NativeResearchTool{call_id,phase,..}=>{
                let outcome=match phase{NativeResearchPhase::Running=>CallOutcome::Pending,NativeResearchPhase::Returned=>CallOutcome::Completed,
                    NativeResearchPhase::Denied=>CallOutcome::Denied,NativeResearchPhase::DeniedOrUncertain=>CallOutcome::Uncertain};
                observe_call(&mut self.native_calls,call_id,outcome,&mut self.truncated);
            }
            AcpEvent::NativeResearchReceipt{call_id,receipt} if receipt.tool_reported_error=>{
                // Returned transport receipt may contain an explicit tool
                // error; update the observed native outcome, not a new call.
                if let Some(v)=self.native_calls.get_mut(call_id){if *v==CallOutcome::Completed{*v=CallOutcome::Failed;}}
            }
            _=>{}
        }
    }
    fn statistics_at(&self,elapsed_ms:u64)->TurnStatistics{
        let known_turn=self.raw_turn.as_ref().filter(|v|v.source!=TurnUsageSource::LegacyAcp)
            .map(CanonicalTokens::from_turn).filter(|v|v!=&CanonicalTokens::default());
        let (tokens,token_basis)=if let Some(v)=known_turn{(v,TokenBasis::ProviderTurn)}
            else if let Some(total)=&self.aggregate{(total.clone(),TokenBasis::ObservedModelCalls)}
            else{(CanonicalTokens::default(),if self.raw_turn.is_some(){TokenBasis::LegacyResponseUnknownScope}else{TokenBasis::Unreported})};
        let wall_secs=(elapsed_ms>0).then_some(elapsed_ms as f64/1000.);
        let average_tps=tokens.write.zip(wall_secs).map(|(n,s)|n as f64/s);
        let rpm=wall_secs.filter(|_|self.observed_model_calls>0).map(|s|self.observed_model_calls as f64*60./s);
        let cache_hit_percent=tokens.cache_hit_percent();
        TurnStatistics{tokens,token_basis,observed_model_calls:self.observed_model_calls,
            tools:ToolObservation{provider:counts(&self.provider_calls),native:counts(&self.native_calls),rounds:None,truncated:self.truncated},
            elapsed_ms,average_tps,max_tps:None,rpm,cache_hit_percent}
    }
    /// Owner display clock only: no counters are inferred and no receipt is
    /// changed. An obsolete actor or turn can never read another turn clock.
    pub(crate) fn elapsed_for(&self,epoch:&str,turn:u64)->Option<u64>{
        (self.session_epoch.as_deref()==Some(epoch)&&self.turn==turn&&turn>0)
            .then(||u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
    pub fn statistics(&self)->TurnStatistics{self.statistics_at(u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX))}
    pub fn finish(self,status:&SessionStatus,outcome:TurnOutcome)->TurnTelemetryRecord{
        let statistics=self.statistics();let ended_at_unix_ms=unix_ms();
        let native_tool_timing=Some(self.native_timing.finish(self.started_at_unix_ms,ended_at_unix_ms,statistics.elapsed_ms));
        let after=self.after.as_ref();
        let mut record=TurnTelemetryRecord{environment:None,id:self.id,local_session_id:self.local_session_id,session_epoch:self.session_epoch,profile_id:self.profile_id,
            profile_revision:self.profile_revision,executable_sha256:self.executable_sha256,turn:self.turn,
            started_at_unix_ms:self.started_at_unix_ms,ended_at_unix_ms,outcome,
            config_before:self.config_before,config_after:config_snapshot(status.negotiated.as_deref(),status.config_revision),
            context_before:self.before.as_ref().map(ContextReceipt::from),context_after:after.map(ContextReceipt::from),
            cumulative_before:self.before.as_ref().and_then(cumulative),cumulative_after:after.and_then(cumulative),
            cost_before:self.before.as_ref().and_then(|v|v.cost.clone()),cost_after:after.and_then(|v|v.cost.clone()),
            quota_before:self.quota_before,quota_after_observed:self.quota_after.is_some(),quota_after:self.quota_after.flatten(),
            reported_turn:self.raw_turn,model_calls:self.model_calls,model_calls_truncated:statistics.observed_model_calls>MAX_CALL_RECORDS,statistics,native_tool_timing};
        record.fit_optional_native_timing(MAX_RECORD_BYTES);record
    }
}
impl TurnTelemetryRecord{
    pub(crate) fn set_environment_receipt(&mut self,r:Option<EnvironmentReceipt>){
        self.environment=r;self.fit_optional_native_timing(MAX_RECORD_BYTES);
    }

    /// The existing immutable envelope budget is authoritative. Additional
    /// optional timing metadata may never be the reason a previously fitting
    /// aggregate receipt becomes unpublishable. First retain explicit missing
    /// coverage, then omit the optional field if even that exceeds the cap.
    fn fit_optional_native_timing(&mut self,max_envelope:usize){
        if self.native_tool_timing.is_none(){return}
        // Format-1 envelope prefix/suffix is constant with a 64-char digest;
        // a conservative 128-byte reserve also avoids a second serialization
        // of the entire envelope during turn finalization.
        let fits=|r:&Self|serde_json::to_vec(r).is_ok_and(|v|v.len()<=max_envelope.saturating_sub(128));
        if fits(self){return}
        if let Some(timing)=self.native_tool_timing.as_mut(){timing.calls.clear();timing.incomplete=true;}
        if !fits(self){self.native_tool_timing=None;}
    }
}

#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope{format:u32,sha256:String,record:TurnTelemetryRecord}
/// Validate exact v1 bytes, not a second serialization of parsed floats.
/// This preserves valid old receipts even when the JSON parser chooses a
/// nearby representable f64. The envelope and typed record both reject
/// duplicate/unknown fields before use.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvelope<'a>{format:u32,sha256:String,#[serde(borrow)]record:&'a serde_json::value::RawValue}

fn valid_uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s)}
fn valid_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())}
fn plain_directory(path:&Path,private:bool)->Result<()>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Telemetry directory is not ordinary");
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Telemetry directory is reparse point");}
    #[cfg(unix)]{use std::os::unix::fs::{MetadataExt,PermissionsExt};ensure!(m.uid()==unsafe{libc::geteuid()}&&(!private||m.permissions().mode()&0o077==0),"Telemetry directory is not private");}
    let _=private;Ok(())
}
fn create_private(path:&Path)->Result<()>{
    let mut builder=fs::DirBuilder::new();
    #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
    match builder.create(path){Ok(())=>{},Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}
    plain_directory(path,true)
}
fn sync_dir(path:&Path)->Result<()>{
    #[cfg(unix)]{fs::File::open(path)?.sync_all()?;}
    // Windows tempfile persist_noclobber plus sync_all of the file. Directory
    // power-loss durability cannot be guaranteed without native acceptance.
    let _=path;Ok(())
}
fn checked_record_meta(meta:&fs::Metadata)->Result<()>{
    ensure!(meta.is_file()&&!meta.file_type().is_symlink()&&meta.len()<=MAX_RECORD_BYTES as u64,"Invalid telemetry record");
    #[cfg(unix)]{use std::os::unix::fs::{MetadataExt,PermissionsExt};ensure!(meta.uid()==unsafe{libc::geteuid()}&&meta.nlink()==1&&meta.permissions().mode()&0o077==0,"Telemetry record is not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(meta.file_attributes()&0x400==0,"Telemetry record is reparse point");}
    Ok(())
}
fn read_record(path:&Path)->Result<TurnTelemetryRecord>{
    let meta=fs::symlink_metadata(path)?;
    checked_record_meta(&meta)?;
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
    let file=options.open(path)?;let opened=file.metadata()?;
    checked_record_meta(&opened)?;
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(meta.dev()==opened.dev()&&meta.ino()==opened.ino(),"Telemetry file identity changed");}
    let mut bytes=Vec::new();file.take(MAX_RECORD_BYTES as u64+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len()<=MAX_RECORD_BYTES,"Telemetry record exceeds budget");
    let envelope:RawEnvelope<'_>=serde_json::from_slice(&bytes)?;
    ensure!(envelope.format==1&&sha(envelope.record.get().as_bytes())==envelope.sha256,"Telemetry record integrity failure");
    let record:TurnTelemetryRecord=serde_json::from_str(envelope.record.get())?;
    validate(&record)?;
    ensure!(path.file_stem().and_then(|s|s.to_str())==Some(record.id.as_str()),"Telemetry file identity mismatch");
    Ok(record)
}
fn validate(r:&TurnTelemetryRecord)->Result<()>{
    ensure!(valid_uuid(&r.id)&&safe_identity(&r.local_session_id)&&r.session_epoch.as_deref().is_none_or(valid_uuid)&&safe_identity(&r.profile_id)&&r.profile_revision>0&&
        valid_sha(&r.executable_sha256)&&r.turn>0&&r.model_calls.len()<=MAX_CALL_RECORDS&&r.statistics.observed_model_calls>=r.model_calls.len(),"Invalid turn telemetry identity or budget");
    ensure!(r.environment.as_ref().is_none_or(|e| valid_sha(&e.frame_sha256)), "invalid environment digest");
    for conf in [&r.config_before,&r.config_after]{
        ensure!(conf.model.as_deref().is_none_or(safe_identifier)&&conf.options.len()<=32&&conf.options.iter().all(|o|safe_identifier(&o.id)&&safe_identifier(&o.category)&&safe_value(&o.value)),"Invalid retained configuration identifier");
    }
    ensure!(r.model_calls.iter().all(|c|c.model.as_deref().is_none_or(safe_identifier)),"Invalid retained model identifier");
    for ctx in [&r.context_before,&r.context_after].into_iter().flatten(){
        ensure!(ctx.size>0,"Invalid context capacity");
        if let Some(b)=&ctx.breakdown{
            let known=[b.tools,b.conversation,b.system_prompt,b.mcp].into_iter().flatten().try_fold(0u64,|sum,n|sum.checked_add(n));
            ensure!(known.and_then(|n|n.checked_add(b.unclassified))==Some(ctx.used),"Inconsistent context component total");
        }
    }
    for q in [&r.quota_before,&r.quota_after].into_iter().flatten(){
        ensure!(q.meters.len()<=128&&q.meters.iter().all(|m|valid_sha(&m.pool_sha256)&&valid_sha(&m.meter_sha256)
            &&[m.used_percent,m.used,m.limit,m.remaining].into_iter().flatten().all(f64::is_finite)
            &&[m.unit.as_deref(),m.window.as_deref(),m.resets_at.as_deref()].into_iter().flatten().all(|s|!s.is_empty()&&s.len()<=64&&!s.chars().any(char::is_control)&&!s.contains(['/', '\\','@','?','#']))),"Invalid retained quota receipt");
    }
    for cost in [&r.cost_before,&r.cost_after].into_iter().flatten(){
        ensure!(cost.amount.is_finite()&&cost.amount>=0.&&cost.unit.len()<=32&&!cost.unit.is_empty()&&cost.unit.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-'),"Invalid retained cost");
    }
    let stats=&r.statistics;
    for c in [&stats.tools.provider,&stats.tools.native]{
        ensure!([c.completed,c.failed,c.denied,c.unresolved].into_iter().try_fold(0u64,|sum,n|sum.checked_add(n))==Some(c.started)&&c.started<=MAX_TOOL_IDS as u64,"Invalid retained tool counts");
    }
    if let Some(timing)=&r.native_tool_timing{timing.validate(r.started_at_unix_ms,r.ended_at_unix_ms,stats.elapsed_ms,stats.tools.native.started)?;}
    ensure!([stats.average_tps,stats.max_tps,stats.rpm,stats.cache_hit_percent].into_iter().flatten().all(|v|v.is_finite()&&v>=0.),"Invalid retained rates");
    Ok(())
}
/// One immutable checksummed file per record; no overwrite or mutable
/// aggregate. No IPC, automatic upload, or Agent-facing filesystem API.
#[derive(Clone,Debug)]
pub struct TurnTelemetryStore{root:PathBuf}
impl TurnTelemetryStore{
    pub fn open(base:&Path)->Result<Self>{
        ensure!(base.is_absolute(),"Device telemetry base must be absolute");
        plain_directory(base,false)?;
        let root=base.join("turn-telemetry-v1");
        create_private(&root)?;sync_dir(base)?;
        Ok(Self{root})
    }
    pub fn default_device()->Result<Self>{
        let path=crate::agent_profiles::default_registry_path()?;
        let base=path.parent().context("Device configuration directory unavailable")?;
        // Production registry already creates this directory for profiles;
        // no recursive creation or following an arbitrary Agent path.
        Self::open(base)
    }
    /// Read-only discovery. Unlike default_device/open this never initializes
    /// an absent archive or changes the local configuration directory.
    pub fn device_existing()->Result<Option<Self>>{
        let path=crate::agent_profiles::default_registry_path()?;
        Self::open_existing(path.parent().context("Device configuration directory unavailable")?)
    }
    /// Host-resolved, already reviewed local configuration base. No creation.
    pub fn open_existing(base:&Path)->Result<Option<Self>>{
        ensure!(base.is_absolute(),"Absolute reviewed telemetry base required");
        match fs::symlink_metadata(base){
            Ok(_)=>plain_directory(base,false)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
            Err(e)=>return Err(e.into()),
        }
        let root=base.join("turn-telemetry-v1");
        match fs::symlink_metadata(&root){
            Ok(_)=>{plain_directory(&root,true)?;Ok(Some(Self{root}))},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e.into()),
        }
    }
    pub fn append(&self,record:&TurnTelemetryRecord)->Result<()>{
        plain_directory(&self.root,true)?;
        validate(record)?;
        let envelope=Envelope{format:1,sha256:sha(&serde_json::to_vec(record)?),record:record.clone()};
        let bytes=serde_json::to_vec(&envelope)?;
        ensure!(bytes.len()<=MAX_RECORD_BYTES,"Telemetry record exceeds budget");
        let path=self.root.join(format!("{}.json",record.id));
        let mut temp=tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&bytes)?;temp.as_file().sync_all()?;
        temp.persist_noclobber(&path).map_err(|_|anyhow::anyhow!("Telemetry record already exists or cannot be published"))?.sync_all()?;
        sync_dir(&self.root)?;
        Ok(())
    }
    fn scan(&self,mut visit:impl FnMut(TurnTelemetryRecord)->Result<()>)->Result<()>{
        plain_directory(&self.root,true)?;
        let mut entries=0usize;let mut bytes=0u64;
        for e in fs::read_dir(&self.root)?{
            entries+=1;ensure!(entries<=MAX_DIRECTORY_ENTRIES,"Telemetry directory review budget exceeded");
            let path=e?.path();
            if path.extension().and_then(|s|s.to_str())!=Some("json"){continue;}
            let meta=fs::symlink_metadata(&path)?;
            checked_record_meta(&meta)?;
            bytes=bytes.checked_add(meta.len()).context("Telemetry scan overflow")?;
            ensure!(bytes<=MAX_SCAN_BYTES,"Telemetry history scan exceeds byte budget");
            visit(read_record(&path)?)?;
        }
        Ok(())
    }
    /// Exact archive cross-reference. Neither a label match nor a previous
    /// session lifetime can be substituted for this receipt.
    pub fn read_exact(&self,id:&str,epoch:&str,turn:u64)->Result<TurnTelemetryRecord>{
        ensure!(valid_uuid(id)&&valid_uuid(epoch)&&turn>0,"Invalid telemetry receipt identity");
        plain_directory(&self.root,true)?;
        let receipt=read_record(&self.root.join(format!("{id}.json")))?;
        ensure!(receipt.id==id&&receipt.session_epoch.as_deref()==Some(epoch)&&receipt.turn==turn,"Telemetry receipt identity mismatch");
        Ok(receipt)
    }
    /// Import an inert, sanitized historical receipt only. No profile/account
    /// binding exists, and exact collision mismatches never overwrite.
    pub fn restore_archived_record(&self,r:&TurnTelemetryRecord,apply:bool)->Result<()>{
        validate(r)?;
        ensure!(r.profile_id=="archived"&&r.profile_revision==1&&r.executable_sha256=="0".repeat(64)
            &&r.quota_before.is_none()&&r.quota_after.is_none()&&!r.quota_after_observed
            &&r.config_before.options.is_empty()&&r.config_after.options.is_empty(),"Nonportable telemetry");
        let p=self.root.join(format!("{}.json",r.id));
        if p.try_exists()?{ensure!(read_record(&p)?==*r,"Existing telemetry conflicts");return Ok(())}
        if apply{self.append(r)?;}Ok(())
    }
    /// Bounded newest-first local history. Invalid records fail rather than
    /// silently deleting or hiding corrupt evidence. No private paths returned.
    pub fn list(&self,limit:usize)->Result<Vec<TurnTelemetryRecord>>{
        ensure!((1..=1024).contains(&limit),"Invalid telemetry history limit");
        let mut records=BTreeMap::new();
        self.scan(|r|{
            let key=(r.started_at_unix_ms,r.id.clone());
            ensure!(records.insert(key,r).is_none(),"Duplicate telemetry receipt");
            if records.len()>limit{records.pop_first();}
            Ok(())
        })?;
        Ok(records.into_values().rev().collect())
    }
    /// Load latest exact-run receipts in a single bounded background scan.
    /// Unlike a newest-N global window, this does not omit older selected
    /// sessions. The caller still fences profile revision/turn against its
    /// own scheduler binding. Any corrupt/oversized scan fails closed.
    pub fn latest_for_sessions(&self,sessions:&BTreeSet<String>)->Result<BTreeMap<String,TurnTelemetryRecord>>{
        ensure!(sessions.len()<=4096&&sessions.iter().all(|s|safe_identity(s)),"Invalid telemetry session selection");
        let mut matches=BTreeMap::<String,TurnTelemetryRecord>::new();
        if sessions.is_empty(){return Ok(matches);}
        self.scan(|r|{
            if sessions.contains(&r.local_session_id){
                let key=(r.turn,r.started_at_unix_ms,r.id.as_str());
                if matches.get(&r.local_session_id).is_none_or(|old|key>(old.turn,old.started_at_unix_ms,old.id.as_str())){
                    matches.insert(r.local_session_id.clone(),r);
                }
            }
            Ok(())
        })?;
        Ok(matches)
    }
    /// Identify a single actual lifetime for an exact scheduler run and
    /// reviewed executing profile, from bounded telemetry metadata only.
    /// Duplicate or missing epoch, conflicting profile, or multiple lifetimes
    /// are never silently resolved by selecting the newest row. Retain the
    /// complete bounded turn->receipt identity set: an archive reader must
    /// not certify a subset when an entire transcript pair is missing.
    pub fn unique_session_turns(&self,local:&str,profile:&str,profile_revision:u64,executable_sha256:&str)->Result<Option<(String,BTreeMap<u64,String>)>>{
        ensure!(valid_uuid(local)&&safe_identity(profile)&&profile_revision>0,"Invalid task telemetry identity");
        let mut epoch:Option<String>=None;let mut turns=BTreeMap::new();
        self.scan(|r|{
            if r.local_session_id!=local{return Ok(())}
            ensure!(r.profile_id==profile&&r.profile_revision==profile_revision&&r.executable_sha256==executable_sha256,
                "Task telemetry profile differs from canonical attempt");
            let actual=r.session_epoch.context("Task telemetry lacks exact lifetime")?;
            ensure!(valid_uuid(&actual)&&epoch.as_ref().is_none_or(|v|v==&actual)&&turns.insert(r.turn,r.id).is_none()&&turns.len()<=1024,
                "Task telemetry lifetime ambiguous or exceeds budget");
            epoch=Some(actual);Ok(())
        })?;
        Ok(epoch.map(|e|(e,turns)))
    }
    /// Strict lifetime lookup. Old receipts lacking the epoch cannot match
    /// an exact new lifetime, even if local ID and turn number were reused.
    pub fn latest_for_session_epochs(&self,epochs:&BTreeMap<String,String>)->Result<BTreeMap<String,TurnTelemetryRecord>>{
        ensure!(epochs.len()<=4096&&epochs.iter().all(|(id,epoch)|safe_identity(id)&&valid_uuid(epoch)),"Invalid telemetry lifetime selection");
        let mut matches=BTreeMap::<String,TurnTelemetryRecord>::new();
        if epochs.is_empty(){return Ok(matches);}
        self.scan(|r|{
            if epochs.get(&r.local_session_id).map(String::as_str)==r.session_epoch.as_deref()&&r.session_epoch.is_some(){
                let key=(r.turn,r.started_at_unix_ms,r.id.as_str());
                if matches.get(&r.local_session_id).is_none_or(|old|key>(old.turn,old.started_at_unix_ms,old.id.as_str())){
                    matches.insert(r.local_session_id.clone(),r);
                }
            }
            Ok(())
        })?;
        Ok(matches)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_telemetry::{parse_model_call_usage,parse_turn_usage_for_provider,TurnUsageProvider};
    use serde_json::json;
    fn accumulator()->TurnAccumulator{
        TurnAccumulator{id:Uuid::new_v4().to_string(),local_session_id:"fixture-session".into(),session_epoch:Some(Uuid::new_v4().to_string()),
            profile_id:"fixture-profile".into(),profile_revision:7,executable_sha256:"a".repeat(64),turn:2,
            started:Instant::now(),started_at_unix_ms:123,config_before:TurnConfigSnapshot::default(),
            before:None,after:None,quota_before:None,quota_after:None,raw_turn:None,model_calls:vec![],
            observed_model_calls:0,aggregate:None,provider_calls:BTreeMap::new(),native_calls:BTreeMap::new(),truncated:false,native_timing:Default::default()}
    }
    #[test]
    fn silent_turn_elapsed_is_monotonic_and_exact_without_changing_statistics(){
        let mut a=accumulator();let epoch=a.session_epoch.clone().unwrap();
        let observed=a.statistics_at(0);
        a.started=Instant::now()-std::time::Duration::from_secs(4);
        assert!(a.elapsed_for(&epoch,a.turn).unwrap()>=4000);
        assert!(a.elapsed_for(&epoch,a.turn+1).is_none());
        assert!(a.elapsed_for("another-epoch",a.turn).is_none());
        assert_eq!(a.statistics_at(0),observed);
        assert!(observed.average_tps.is_none()&&observed.rpm.is_none()&&observed.max_tps.is_none());
    }
    #[test]
    fn turn_observer_keeps_calls_counters_and_rates_separate(){
        let mut a=accumulator();
        let empty=a.statistics_at(1000);
        assert_eq!(empty.tokens,CanonicalTokens::default());
        assert!(empty.average_tps.is_none()&&empty.max_tps.is_none()&&empty.rpm.is_none()&&empty.cache_hit_percent.is_none());
        let call=parse_model_call_usage(&json!({"sessionUpdate":"token_usage","model":"fixture-model","usage":{
            "totalTokens":50,"inputTokens":40,"outputTokens":10,"cachedReadTokens":30,"cachedWriteTokens":0
        }})).unwrap();
        a.observe(&AcpEvent::Telemetry{update:TelemetryUpdate::ModelCall(call)});
        let one=a.statistics_at(2000);
        assert_eq!(one.tokens.read,Some(10));
        assert_eq!(one.tokens.write,Some(10));
        assert_eq!(one.average_tps,Some(5.));
        assert_eq!(one.rpm,Some(30.));
        assert_eq!(one.cache_hit_percent,Some(75.));
        assert_eq!(one.token_basis,TokenBasis::ObservedModelCalls);
        assert!(a.statistics_at(0).average_tps.is_none());
        let raw=parse_turn_usage_for_provider(&json!({"_meta":{"quota":{"token_count":{
            "totalTokens":50,"inputTokens":10,"cachedInputTokens":30,"cacheWriteInputTokens":0,"outputTokens":10
        }}}}),TurnUsageProvider::Codex2180).unwrap().unwrap();
        a.observe(&AcpEvent::Telemetry{update:TelemetryUpdate::Turn(raw)});
        let exact=a.statistics_at(2000);
        assert_eq!(exact.token_basis,TokenBasis::ProviderTurn);
        assert_eq!(exact.tokens,one.tokens); // response and model-call not added
        for status in ["pending","in_progress","completed","completed"]{
            a.observe(&AcpEvent::ToolStatus{id:"provider-1".into(),status:status.into(),title:"ignored private argument".into(),tool_kind:"read".into()});
        }
        for phase in [NativeResearchPhase::Running,NativeResearchPhase::Denied]{
            a.observe(&AcpEvent::NativeResearchTool{call_id:"native-1".into(),name:"ignored".into(),phase});
        }
        let s=a.statistics_at(2000);
        assert_eq!((s.tools.provider.started,s.tools.provider.completed),(1,1));
        assert_eq!((s.tools.native.started,s.tools.native.denied),(1,1));
        assert!(s.tools.rounds.is_none()&&s.max_tps.is_none());
        assert!(!serde_json::to_string(&s).unwrap().contains("provider-1"));
    }
    fn record_fixture()->TurnTelemetryRecord{
        let a=accumulator();let statistics=a.statistics_at(1000);
        TurnTelemetryRecord{environment:None,id:a.id,local_session_id:a.local_session_id,session_epoch:a.session_epoch,profile_id:a.profile_id,profile_revision:a.profile_revision,
            executable_sha256:a.executable_sha256,turn:a.turn,started_at_unix_ms:123,ended_at_unix_ms:1123,outcome:TurnOutcome::Completed,
            config_before:a.config_before,config_after:TurnConfigSnapshot::default(),
            context_before:None,context_after:None,cumulative_before:None,cumulative_after:None,cost_before:None,cost_after:None,
            quota_before:None,quota_after:None,quota_after_observed:false,reported_turn:None,model_calls:vec![],model_calls_truncated:false,statistics,native_tool_timing:None}
    }
    #[test]
    fn optional_native_timing_budget_preserves_exact_old_aggregate(){
        use crate::native_tool_timing::{NativeToolTiming,NativeToolTimingOutcome,NativeToolTimings};
        let mut base=record_fixture();base.statistics.tools.native.started=1;base.statistics.tools.native.completed=1;
        let mut enriched=base.clone();enriched.native_tool_timing=Some(NativeToolTimings{calls:vec![NativeToolTiming{call_sha256:"e".repeat(64),name:"complete".into(),started_at_unix_ms:124,ended_at_unix_ms:Some(130),elapsed_ms:Some(6),outcome:NativeToolTimingOutcome::Returned,complete_report_sha256:Some("f".repeat(64))}],incomplete:false});
        let exact_base=serde_json::to_vec(&base).unwrap();let base_len=exact_base.len();
        enriched.fit_optional_native_timing(base_len+128+100);let coverage=enriched.native_tool_timing.as_ref().unwrap();assert!(coverage.incomplete&&coverage.calls.is_empty());assert_eq!(enriched.statistics,base.statistics);
        enriched.fit_optional_native_timing(base_len+128);assert!(enriched.native_tool_timing.is_none());assert_eq!(serde_json::to_vec(&enriched).unwrap(),exact_base);
    }
    #[test]
    fn optional_native_timing_immutable_roundtrip_and_legacy_absence(){
        use crate::native_tool_timing::{NativeToolTiming,NativeToolTimingOutcome,NativeToolTimings};
        let temp=tempfile::tempdir().unwrap();let store=TurnTelemetryStore::open(temp.path()).unwrap();
        let mut old=record_fixture();assert!(!serde_json::to_string(&old).unwrap().contains("native_tool_timing"));store.append(&old).unwrap();assert!(store.read_exact(&old.id,old.session_epoch.as_deref().unwrap(),old.turn).unwrap().native_tool_timing.is_none());
        old.id=Uuid::new_v4().to_string();old.statistics.tools.native.started=1;old.statistics.tools.native.completed=1;
        old.native_tool_timing=Some(NativeToolTimings{calls:vec![NativeToolTiming{call_sha256:"c".repeat(64),name:"complete".into(),started_at_unix_ms:124,ended_at_unix_ms:Some(130),elapsed_ms:Some(6),outcome:NativeToolTimingOutcome::Returned,complete_report_sha256:Some("d".repeat(64))}],incomplete:false});
        store.append(&old).unwrap();let r=store.read_exact(&old.id,old.session_epoch.as_deref().unwrap(),old.turn).unwrap();assert_eq!(r,old);assert!(store.append(&old).is_err());
        let mut malformed=old.clone();malformed.id=Uuid::new_v4().to_string();malformed.native_tool_timing.as_mut().unwrap().calls[0].ended_at_unix_ms=Some(99999);assert!(store.append(&malformed).is_err());
    }
    #[test]
    fn turn_records_append_reopen_and_detect_tamper(){
        let temp=tempfile::tempdir().unwrap();
        let store=TurnTelemetryStore::open(temp.path()).unwrap();
        let first=record_fixture();
        store.append(&first).unwrap();
        let path=store.root.join(format!("{}.json",first.id));
        let original=fs::read(&path).unwrap();
        assert!(store.append(&first).is_err());
        assert_eq!(fs::read(&path).unwrap(),original);
        let mut second=record_fixture();second.started_at_unix_ms=2000;second.ended_at_unix_ms=3000;
        second.local_session_id="another-session".into();
        store.append(&second).unwrap();
        let reopened=TurnTelemetryStore::open(temp.path()).unwrap();
        assert_eq!(reopened.list(2).unwrap(),vec![second.clone(),first.clone()]);
        assert_eq!(reopened.list(1).unwrap(),vec![second]);
        let selected=BTreeSet::from([first.local_session_id.clone(),"unknown-session".into()]);
        let exact=reopened.latest_for_sessions(&selected).unwrap();
        assert_eq!(exact.len(),1);assert_eq!(exact[&first.local_session_id],first);
        assert!(reopened.latest_for_sessions(&BTreeSet::from(["../private".into()])).is_err());
        assert!(reopened.list(0).is_err());
        let mut reused=record_fixture();reused.started_at_unix_ms=4000;reused.ended_at_unix_ms=5000;
        assert_eq!(reused.local_session_id,first.local_session_id);
        assert_ne!(reused.session_epoch,first.session_epoch);
        reopened.append(&reused).unwrap();
        let epochs=BTreeMap::from([(first.local_session_id.clone(),first.session_epoch.clone().unwrap())]);
        assert_eq!(reopened.latest_for_session_epochs(&epochs).unwrap()[&first.local_session_id],first);
        // An invalid record cannot overwrite or discard the original.
        let mut bad=record_fixture();bad.config_after.model=Some("C:/private/auth".into());
        assert!(reopened.append(&bad).is_err());
        let mut envelope:serde_json::Value=serde_json::from_slice(&original).unwrap();
        envelope["record"]["profile_revision"]=json!(999);
        fs::write(&path,serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(reopened.list(2).is_err());
    }
    #[test]
    fn fractional_legacy_receipt_verifies_raw_bytes_and_exact_epoch(){
        let dir=tempfile::tempdir().unwrap();let store=TurnTelemetryStore::open(dir.path()).unwrap();
        let mut r=record_fixture();r.statistics.average_tps=Some(1000.0/1.115);r.statistics.rpm=Some(60.0/1.115);
        r.statistics.cache_hit_percent=Some(100.0/3000.0*100.0);
        r.cost_after=Some(ReportedCost{amount:0.25,unit:"USD".into()});
        store.append(&r).unwrap();
        let path=store.root.join(format!("{}.json",r.id));let original=fs::read(&path).unwrap();
        let e=r.session_epoch.as_deref().unwrap();
        let exact=store.read_exact(&r.id,e,r.turn).unwrap();
        assert_eq!(exact.cost_after.as_ref().unwrap().amount,0.25);
        assert_eq!(exact.cost_after.as_ref().map(|v|v.unit.as_str()),Some("USD"));
        assert!((exact.statistics.average_tps.unwrap()-r.statistics.average_tps.unwrap()).abs()<1e-9);
        assert!(store.read_exact(&r.id,&Uuid::new_v4().to_string(),r.turn).is_err());
        assert!(store.read_exact(&r.id,e,r.turn+1).is_err());
        assert_eq!(fs::read(&path).unwrap(),original);
        let forged=String::from_utf8(original).unwrap().replace(r#""amount":0.25"#,r#""amount":0.26"#);
        fs::write(&path,forged).unwrap();assert!(store.read_exact(&r.id,e,r.turn).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn turn_history_rejects_symlink_and_preserves_external_target(){
        use std::os::unix::fs::symlink;
        let temp=tempfile::tempdir().unwrap();
        let outside=temp.path().join("outside");
        fs::write(&outside,b"synthetic private").unwrap();
        let store=TurnTelemetryStore::open(temp.path()).unwrap();
        let r=record_fixture();let path=store.root.join(format!("{}.json",r.id));
        symlink(&outside,&path).unwrap();
        assert!(store.append(&r).is_err());
        assert!(store.list(1).is_err());
        assert_eq!(fs::read(&outside).unwrap(),b"synthetic private");
    }
}
