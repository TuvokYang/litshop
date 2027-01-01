//! Concurrent, independently attached ACP conversations. A worker owns its
//! child and isolated workspace. No automatic context transfer or replay.
use crate::acp::{AcpAttach,AcpAuthMethod,AcpClient,AcpConfigChoice,AcpConnectFailure,AcpEvent,AcpRemoteError,AcpSessionSetup,CancelHandle,PromptResult,LegacySelector};
use crate::agent_telemetry::{AccountQuota,ContextUsage,CumulativeUsage,ModelCallUsage,TelemetryUpdate,TurnUsage};
use crate::agent_profiles::{AgentLaunchReview,ConfigValue};
use crate::prompt_content::{self,PromptAttachment,PromptCapabilities};
use crate::acp_queue::{QueueScope,QueueEntry,QueueSnapshot,QueueStore,QueueOwner,QueueEntryState,QueueDispatch};
use sha2::{Digest,Sha256};
use crate::turn_transcript::{TranscriptScope,TurnTranscriptStore};
use crate::turn_telemetry::{TurnAccumulator,TurnStatistics,TurnTelemetryRecord,TurnTelemetryStore,TurnOutcome};
use serde_json::Value;
use anyhow::{ensure,Context,Result};
use serde::{Deserialize,Serialize};
use std::{collections::{BTreeMap,VecDeque},fs,io::{Read,Write},path::Path,sync::{Arc,Mutex,mpsc},thread};
const MAX_SESSIONS:usize=8;
const MAX_PROMPT:usize=512*1024;
const MAX_HISTORY:usize=12*1024*1024;
const MAX_EVENTS:usize=128;
const MAX_EVENT_BYTES:usize=512*1024;
/// Device-local v3 managed history identity. No path or executable arguments.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedHistoryProof {
    pub workspace_id:String,
    pub registration_sha256:String,
    pub remote_id_sha256:String,
}
impl ManagedHistoryProof {
    pub(crate) fn validate(&self)->Result<()> {
        let id=uuid::Uuid::parse_str(&self.workspace_id)?;
        ensure!(id.get_version_num()==4&&id.to_string()==self.workspace_id,"invalid managed workspace ID");
        for h in [&self.registration_sha256,&self.remote_id_sha256]{
            ensure!(h.len()==64&&h.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid managed history digest");
        }
        Ok(())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionBinding{
    pub profile_id:String,pub profile_revision:u64,pub executable_sha256:String,
    /// No raw adapter/receipt path is saved or rehydrated. Native legacy
    /// histories without auxiliary inputs remain eligible for restore.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub auxiliary_fingerprint:Option<String>,
    /// Format-2 history: hash of original canonical cwd and native object
    /// identity. No raw directory path is imported or written to history.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub cwd_fingerprint:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub managed:Option<ManagedHistoryProof>,
}
fn valid_id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')}
impl SessionBinding{
    fn from_review(review:&AgentLaunchReview)->Self{
        Self{profile_id:review.profile().id.clone(),profile_revision:review.profile().revision,
            executable_sha256:review.sha256().into(),auxiliary_fingerprint:review.auxiliary_fingerprint(),cwd_fingerprint:review.cwd_fingerprint().map(str::to_owned),managed:None}
    }
    pub(crate) fn validate(&self)->Result<()>{
        ensure!(valid_id(&self.profile_id)&&self.profile_revision>0&&self.executable_sha256.len()==64&&self.executable_sha256.bytes().all(|b|b.is_ascii_hexdigit()),"invalid profile binding");
        ensure!(self.auxiliary_fingerprint.as_ref().is_none_or(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),"invalid auxiliary launch fingerprint");
        ensure!(self.cwd_fingerprint.as_ref().is_none_or(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),"invalid working directory fingerprint");
        if let Some(proof)=&self.managed{proof.validate()?;ensure!(self.cwd_fingerprint.is_none(),"managed history cannot claim fixed cwd");}
        Ok(())
    }
}
/// Globally stable across windows and process restarts, unlike a UI sequence number.
pub fn new_conversation_id()->String{uuid::Uuid::new_v4().to_string()}
const HISTORY_FORMAT:u32=2;
const MANAGED_HISTORY_FORMAT:u32=3;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum HistoryRestoreBlock{Legacy,Profile,Temporary,DirectoryChanged,Managed}
impl std::fmt::Display for HistoryRestoreBlock{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.write_str(match self{
            Self::Legacy=>"Legacy history has no original working-directory proof; local export only",
            Self::Profile=>"Saved conversation profile changed; explicit new session required",
            Self::Temporary=>"Remote history restore requires the originally configured stable working directory; this temporary-workspace history remains exportable",
            Self::DirectoryChanged=>"Saved conversation working-directory identity changed; local history remains exportable",
            Self::Managed=>"Managed history requires exact original private workspace and native approval",
        })
    }
}
impl std::error::Error for HistoryRestoreBlock{}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTurn{pub turn:u64,pub user_text:String,pub result:PromptResult}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedConversation{
    pub format:u32,pub local_id:String,pub binding:SessionBinding,pub remote_id:String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub project_scope:Option<TranscriptScope>,
    pub truncated:bool,pub turns:Vec<SavedTurn>,
}
impl SavedConversation{
    /// A portable file is never tool authority. Legacy unfiled and task
    /// records remain readable/exportable, not resumable in an ordinary chat.
    pub fn can_resume_in_project(&self,project:&str)->bool{
        self.project_scope.as_ref().is_some_and(|s|s.project_id.as_deref()==Some(project)&&s.task_id.is_none())
    }
    fn validate(&self)->Result<()>{
        self.binding.validate()?;if let Some(scope)=&self.project_scope{scope.validate()?;}
        ensure!(matches!(self.format,1|HISTORY_FORMAT|MANAGED_HISTORY_FORMAT)&&valid_id(&self.local_id)&&!self.remote_id.is_empty()&&self.remote_id.len()<=1024&&!self.remote_id.chars().any(char::is_control),"invalid saved conversation");
        // Legacy files may be read/re-exported, but cannot invent v2 proof.
        ensure!(self.format!=1||self.binding.cwd_fingerprint.is_none(),"invalid legacy working directory proof");
        ensure!((self.format==MANAGED_HISTORY_FORMAT)==self.binding.managed.is_some(),"invalid managed history version");
        ensure!(self.turns.len()<=256&&self.turns.iter().all(|t|t.turn>0&&!t.user_text.trim().is_empty()&&t.user_text.len()<=MAX_PROMPT)&&self.turns.windows(2).all(|w|w[0].turn<w[1].turn),"invalid saved turn history");
        ensure!(serde_json::to_vec(self)?.len()<=MAX_HISTORY,"saved conversation too large");Ok(())
    }
    /// A local saved conversation is not authorization; callers still must
    /// review the executable, current profile and exact directory and approve.
    /// Never restore a directory selected by or reconstructed from history.
    pub fn check_restore_binding(&self,review:&AgentLaunchReview)->std::result::Result<(),HistoryRestoreBlock>{
        if self.format==MANAGED_HISTORY_FORMAT{return Err(HistoryRestoreBlock::Managed);}
        if self.format!=HISTORY_FORMAT{return Err(HistoryRestoreBlock::Legacy);}
        let current=SessionBinding::from_review(review);
        if self.binding.profile_id!=current.profile_id||self.binding.profile_revision!=current.profile_revision||self.binding.executable_sha256!=current.executable_sha256||self.binding.auxiliary_fingerprint!=current.auxiliary_fingerprint{return Err(HistoryRestoreBlock::Profile);}
        let Some(original)=self.binding.cwd_fingerprint.as_deref() else{return Err(HistoryRestoreBlock::Temporary);};
        let Some(now)=current.cwd_fingerprint.as_deref() else{return Err(HistoryRestoreBlock::DirectoryChanged);};
        if original!=now{return Err(HistoryRestoreBlock::DirectoryChanged);}
        Ok(())
    }
    /// Verify profile provenance only. Workspace+remote proof is independently
    /// matched to a local committed binding before approval and before spawn.
    #[cfg(target_os="linux")]
    pub fn preview_managed_restore(&self,root:&Path,library:&Path,review:AgentLaunchReview)->Result<crate::managed_workspace::ManagedRestorePreview>{
        self.validate()?;
        ensure!(self.format==MANAGED_HISTORY_FORMAT,"managed history v3 required");
        ensure!(review.cwd().is_none()&&self.binding.profile_id==review.profile().id
            &&self.binding.profile_revision==review.profile().revision&&self.binding.executable_sha256==review.sha256()&&self.binding.auxiliary_fingerprint==review.auxiliary_fingerprint(),"managed history profile changed");
        crate::managed_workspace::ManagedRestorePreview::inspect(root,library,review,self.binding.managed.clone().context("managed proof missing")?,self.remote_id.clone())
    }
    pub fn read(path:&Path)->Result<Self>{
        let metadata=fs::symlink_metadata(path)?;
        ensure!(metadata.is_file()&&!metadata.file_type().is_symlink()&&metadata.len()<=MAX_HISTORY as u64,"invalid conversation history file");
        let mut bytes=Vec::new();fs::File::open(path)?.take(MAX_HISTORY as u64+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len()<=MAX_HISTORY,"history exceeds bound");
        let h:Self=serde_json::from_slice(&bytes)?;h.validate()?;Ok(h)
    }
    /// Explicit local export only. No config, executable arguments, environment,
    /// auth state or hidden reasoning are stored. User text/output may be sensitive.
    pub fn save_new(&self,path:&Path,explicit_save_approved:bool)->Result<()>{
        ensure!(explicit_save_approved,"explicit conversation history export required");
        self.validate()?;
        let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).context("history needs explicit parent")?;
        let mut file=tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(),self)?;file.as_file_mut().flush()?;file.as_file().sync_all()?;
        file.persist_noclobber(path).map_err(|_|anyhow::anyhow!("history destination already exists or unavailable"))?;Ok(())
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SessionPhase{Opening,Ready,Running,Closing,Closed,Failed}
/// Bounded decision data derived from a successful live handshake. It is
/// not a grant or persistent claim, and contains no raw capabilities or auth credentials.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct AgentOptionView {
    pub id:String,
    pub legacy:Option<LegacySelector>,
    pub label:String,
    pub category:Option<String>,
    pub description:Option<String>,
    pub current:ConfigValue,
    pub values:Vec<(ConfigValue,String)>,
    research_control_allowed:bool,
}
pub use crate::research_controls::ModelCapacityControl;
impl AgentOptionView {
    /// A genuine currently parsed provider selection, neither measured
    /// usage nor a guessed catalog model limit. Other options keep their
    /// existing generic presentation; legacy/read-only values do not qualify.
    pub fn model_capacity_control(&self)->Option<ModelCapacityControl>{
        if !self.research_control_allowed||self.legacy.is_some()||!matches!(&self.current,ConfigValue::Select(_)){return None;}
        crate::research_controls::capacity_control(self.category.as_deref(),&self.id)
    }
    /// Explicit composer policy, including original grouped metadata.
    /// Provider option display is not a host authorization.
    pub fn research_control_allowed(&self)->bool{self.research_control_allowed}
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct NegotiatedCapabilities {
    pub protocol_version:u32,
    pub native_research:bool,
    pub prompt_capabilities:PromptCapabilities,
    /// Advertised new-session instruction carrier (standard or actual AGY
    /// append extension). Not a load/resume grant or acceptance receipt.
    pub system_prompt:bool,
    pub load:bool,
    pub resume:bool,
    pub option_defaults:bool,
    pub auth_method_count:usize,
    pub options:Vec<AgentOptionView>,
    pub current_model:Option<String>,
    pub current_mode:Option<String>,
    /// A historical legacy value may remain as a read-only label after
    /// config-option replacement. Only a fresh report can identify the
    /// current model for model-specific reference metadata.
    current_model_reported:bool,
}
fn bounded_label(v:&Value)->Option<String>{
    v.as_str().filter(|s|!s.is_empty()&&s.len()<=256&&!s.chars().any(char::is_control)).map(str::to_owned)
}
fn bounded_description(v:&Value)->Option<String>{
    v.as_str().filter(|s|!s.is_empty()&&s.len()<=1024&&!s.chars().any(char::is_control)).map(str::to_owned)
}
fn flat_select_values(v:&Value,out:&mut Vec<(ConfigValue,String)>)->Option<()>{
    for row in v.as_array()?{
        // ACP v1 allows a flat array OR one layer of named groups,
        // never mixed values/groups or recursively nested groups.
        if row.get("options").is_some(){return None;}
        let value=ConfigValue::Select(bounded_label(&row["value"])?);
        let name=bounded_label(&row["name"])?;
        if out.len()>=64||out.iter().any(|(v,_)|v==&value){return None;}
        out.push((value,name));
    }
    Some(())
}
fn select_values(v:&Value)->Option<Vec<(ConfigValue,String)>>{
    let rows=v.as_array()?;
    if rows.is_empty()||rows.len()>64{return None;}
    let grouped=rows.iter().any(|row|row.get("options").is_some());
    let mut out=Vec::new();
    if grouped {
        let mut seen=std::collections::BTreeSet::new();
        for group in rows{
            if group.get("value").is_some()||!seen.insert(bounded_label(&group["group"])?) {return None;}
            bounded_label(&group["name"])?;
            flat_select_values(group.get("options")?,&mut out)?;
        }
    }else{flat_select_values(v,&mut out)?;}
    (!out.is_empty()).then_some(out)
}
fn parse_config_options(value:&Value)->Vec<AgentOptionView>{
    let Some(rows)=value.as_array().filter(|rows|rows.len()<=32)else{return vec![];};
    let mut options=Vec::new();
    for row in rows{
        let Some(id)=bounded_label(&row["id"])else{continue};
        // Ambiguous IDs never provide editable options.
        if rows.iter().filter(|r|r["id"].as_str()==Some(id.as_str())).count()!=1{continue;}
        let Some(label)=bounded_label(&row["name"])else{continue};
        let (current,values)=match row["type"].as_str(){
            Some("select")=>{
                let Some(value)=bounded_label(&row["currentValue"])else{continue};
                let current=ConfigValue::Select(value);
                let Some(values)=select_values(&row["options"])else{continue};
                if !values.iter().any(|(v,_)|v==&current){continue;}
                (current,values)
            }
            Some("boolean")=>{
                let Some(cur)=row["currentValue"].as_bool()else{continue};
                if row.get("options").is_some(){continue;}
                (ConfigValue::Boolean(cur),vec![(ConfigValue::Boolean(false),"false".into()),(ConfigValue::Boolean(true),"true".into())])
            }
            // An unknown kind is simply not a client-editable option, as
            // required by ACP. No fabricated values or inferred categories.
            _=>continue
        };
        options.push(AgentOptionView{id,legacy:None,label,category:bounded_label(&row["category"]),
            description:bounded_description(&row["description"]),current,values,
            research_control_allowed:crate::research_controls::raw_option_allowed(row)});
    }
    options
}
impl NegotiatedCapabilities {
    pub(crate) fn from_attach(caps:&Value,state:&Value,auth_method_count:usize)->Self{
        let enabled=|path:&str|caps.pointer(path).is_some_and(|x|x.is_object()||x==true);
        let mut out=Self{protocol_version:1,prompt_capabilities:PromptCapabilities::from_agent(caps),
            native_research:caps.get("_meta").and_then(|m|m.get(crate::acp::RESEARCH_EXTENSION))==Some(&serde_json::json!({"version":1})),
            system_prompt:crate::agy_session::supports_new_session_instructions(caps),
            load:enabled("/loadSession"),resume:enabled("/sessionCapabilities/resume"),
            option_defaults:enabled("/sessionCapabilities/options"),auth_method_count,
            options:parse_config_options(&state["configOptions"]),
            current_model:bounded_label(&state["models"]["currentModelId"]),
            current_mode:bounded_label(&state["modes"]["currentModeId"]),
            current_model_reported:bounded_label(&state["models"]["currentModelId"]).is_some()};
        out.project_legacy(state);
        out.suppress_duplicate_legacy();
        out
    }
    pub(crate) fn reported_current_model(&self)->Option<&str>{
        self.current_model_reported.then_some(self.current_model.as_deref()).flatten()
    }
    /// A stale historical legacy label is not a current reader model.
    pub fn reviewed_reader_model(&self)->Option<&str>{
        let mut models=self.options.iter().filter(|o|o.category.as_deref()==Some("model")||o.legacy==Some(LegacySelector::Model));
        if let Some(first)=models.next(){if models.next().is_some(){return None;}if let ConfigValue::Select(id)=&first.current{return Some(id);}return None;}
        self.reported_current_model()
    }
    pub fn reviewed_reader_accepts_choices(&self,choices:&[crate::agent_profiles::ProfileChoice])->bool{
        choices.iter().all(|choice|{
            let mut matches=self.options.iter().filter(|o|o.id==choice.id);
            matches.next().is_some_and(|o|o.current==choice.value)&&matches.next().is_none()
        })
    }
    fn project_legacy(&mut self,state:&Value){
        for selector in [LegacySelector::Model,LegacySelector::Mode]{
            if let Some((current,choices))=crate::acp::legacy_selection(state,selector){
                self.options.push(AgentOptionView{
                    id:selector.local_id().into(),legacy:Some(selector),
                    label:match selector{LegacySelector::Model=>"Model",LegacySelector::Mode=>"Mode"}.into(),
                    category:Some(selector.category().into()),description:None,
                    research_control_allowed:selector==LegacySelector::Model&&choices.iter().all(|(id,label)|crate::research_controls::option_value_allowed(id,label)),
                    current:ConfigValue::Select(current),
                    values:choices.into_iter().map(|(id,label)|(ConfigValue::Select(id),label)).collect(),
                });
            }
        }
    }
    fn with_legacy_state(&self,state:&Value)->Self{
        let mut next=self.clone();
        next.options=parse_config_options(&state["configOptions"]);
        next.current_model=bounded_label(&state["models"]["currentModelId"]);
        next.current_model_reported=next.current_model.is_some();
        next.current_mode=bounded_label(&state["modes"]["currentModeId"]);
        next.project_legacy(state);
        next.suppress_duplicate_legacy();
        next
    }
    fn with_mode(&self,mode_id:&str)->Self{
        let mut next=self.clone();
        let Some(id)=bounded_label(&Value::String(mode_id.to_owned()))else{return next;};
        if let Some(index)=next.options.iter().position(|o|o.legacy==Some(LegacySelector::Mode)){
            let value=ConfigValue::Select(id.clone());
            if next.options[index].values.iter().any(|(v,_)|v==&value){
                next.options[index].current=value;
            }else{
                next.options.remove(index);
                next.current_mode=Some(id);
            }
        }else if !next.options.iter().any(|o|o.category.as_deref()==Some("mode")){
            next.current_mode=Some(id);
        }
        next
    }
    fn suppress_duplicate_legacy(&mut self){
        // Display each actual selection once; legacy choices are explicitly
        // typed and never forwarded as modern config IDs.
        if self.options.iter().any(|o|o.category.as_deref()==Some("model")){self.current_model=None;self.current_model_reported=false;}
        if self.options.iter().any(|o|o.category.as_deref()==Some("mode")){self.current_mode=None;}
    }
    fn with_options(&self,options:&Value)->Self{
        let mut next=self.clone();
        // The notification contains only the new option list. It does not
        // report a fresh legacy model ID, even if the old label survives.
        next.current_model_reported=false;
        // Remember read-only last reported legacy selection when the
        // provider supersedes the legacy list with modern options.
        for option in &self.options{
            if let ConfigValue::Select(id)=&option.current{
                match option.legacy{
                    Some(LegacySelector::Model)=>next.current_model=Some(id.clone()),
                    Some(LegacySelector::Mode)=>next.current_mode=Some(id.clone()),
                    None=>{},
                }
            }
        }
        next.options=parse_config_options(options);
        next.suppress_duplicate_legacy();
        next
    }
}
/// Actual provider-reported telemetry, connection/session local only.
/// These values are never persisted in SavedConversation or added to a
/// user prompt. No estimated quota, token count, or accumulated billing.
#[derive(Clone,Debug,Default)]
pub struct SessionUsageSnapshot{
    pub context:Option<ContextUsage>,
    pub model_call:Option<ModelCallUsage>,
    pub turn:Option<TurnUsage>,
    pub account_quota:Option<AccountQuota>,
}
#[derive(Clone,Debug)]
pub struct SessionStatus{
    pub local_id:String,
    /// Opaque device-local actor generation, never a provider ID. Reopening
    /// the same conversation ID creates a new epoch.
    pub session_epoch:String,
    pub binding:SessionBinding,pub phase:SessionPhase,
    pub active_turn:Option<u64>,pub completed_turn:Option<u64>,
    /// Count of ACP prompt rounds admitted to this conversation (including
    /// tool continuations). Turn IDs are identities, not a count; a truncated
    /// restored history cannot establish an exact lifetime count.
    pub started_turn_count:Option<u64>,
    /// Accumulated distinct observed tool invocations in this exact actor,
    /// including the current physical turn and individually claimed XML
    /// calls. None if historical or cross-channel identity is unprovable.
    pub cumulative_tool_calls:Option<u64>,
    pub remote_id:Option<String>,
    pub error:Option<String>,
    pub connection_failure:Option<AcpConnectFailure>,pub updates_truncated:bool,pub negotiated:Option<Arc<NegotiatedCapabilities>>,
    /// Observed at actual initialize, even if provider authentication/attach fails.
    pub transport_observation:Option<crate::transport_probe::ObservedToolCapabilities>,
    /// Compare-and-set revision of the provider's full editable config state.
    pub config_revision:u64,
    /// Owner-only advisory for a positively observed changed model/setting.
    /// Not a provider cache statistic or a permission. Cleared only by
    /// evidence of a prompt actually beginning with this change revision.
    pub cache_reuse_warning_revision:Option<u64>,
    /// Any runtime data change, including telemetry on an idle session.
    pub runtime_revision:u64,
    pub config_pending:bool,pub quota_pending:bool,
    pub supports_account_quota:bool,
    pub usage:Arc<SessionUsageSnapshot>,
    pub host_context_budget:crate::agent_runtime_options::ContextBudget,
    /// Current observed turn statistics and last exact device-local receipt.
    pub turn_statistics:Option<Arc<TurnStatistics>>,
    pub last_turn_telemetry:Option<Arc<TurnTelemetryRecord>>,
    pub telemetry_persist_failed:bool,
    pub transcript_persist_failed:bool,
    /// Recoverable provider/configuration refusal; no arbitrary raw child error.
    pub runtime_error:Option<String>,
}
/// Read-only projection of the actor's queue resume admission. A failed
/// logical attempt stays failed; the owner may send a new reviewed message.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum QueueResumeReadiness{Running,Completed,NeedsNewCompletedTurn,Unavailable}
#[derive(Clone,Debug)]
pub struct SessionUpdate{pub local_id:String,pub turn:Option<u64>,pub event:AcpEvent}
// Stable final observation, available only after the actual owned worker
// returned but before its handle/entry is joined and removed. No grant.
pub struct ReturnedOwnedWorkerObservation{
    pub status:SessionStatus,pub updates:Vec<SessionUpdate>,pub last_turn:Option<SavedTurn>,
}
#[path="session_logical.rs"] mod session_logical;
#[cfg(any(test,feature="interactive-test-lane"))]
#[path="session_interactive_fixture.rs"] mod interactive_fixture;
use session_logical::SessionLoop;
pub use session_logical::XmlExecution;
#[cfg(feature="interactive-test-lane")]
pub use interactive_fixture::{ControlledInteractiveReady,ControlledPreparedOwnerInput,ControlledWriterObservation,ControlledWriterReceipt,ControlledCompletedTurn,CONTROLLED_MAX_ROUNDS,CONTROLLED_MAX_CALLS,CONTROLLED_MAX_BYTES};
use crate::agent_loop::{LoopEvent,LoopEffect,LoopPermit,LoopPhase,ProviderEnd,ToolResult,TerminalReason};
use crate::research_xml::XmlToolCall;
/// Host-owned turn metadata; never an ACP tool, model profile, system prompt or archive entry.
/// Implementations must only project small in-memory observations on the admission lane.
pub trait TurnEnvironment: Send + Sync {
    fn prepare(&self, usage: &SessionUsageSnapshot) -> Result<EnvironmentDelivery>;
}
pub struct EnvironmentDelivery {
    pub data: String,
    pub acknowledge: Box<dyn FnOnce() + Send>,
}
struct State{
    result_guard:crate::execution_result_guard::ResultGuard,
    lazy_view:Option<Arc<dyn crate::acp::LazyNativeView>>,
    environment: Option<Arc<dyn TurnEnvironment>>,
    reader_history_actor:Option<String>,
    quick_assistant_actor:Option<String>,
    logical:SessionLoop,
    #[cfg(feature="interactive-test-lane")]
    controlled_interactive:Option<interactive_fixture::ControlledInteractiveState>,
    status:SessionStatus,cancel:Option<CancelHandle>,cancel_requested:bool,next_turn:u64,
    queue:Option<QueueStore>,turn_observer:Option<TurnAccumulator>,
    // Only finalized physical turns and individually admitted XML tools.
    // The active observation is projected from scratch, not incremented on
    // status updates/receipts. Never persisted as an unverified history count.
    completed_tool_calls:Option<u64>,
    transcript_scope:Option<TranscriptScope>,transcript_scope_frozen:bool,
    // Only in-memory, not included in SessionStatus, saved history or updates.
    fallback_prompt:Option<String>,
    // Owner-reviewed compacted context, not an automatically dispatched turn.
    // Keep it as ancestry for the next explicit compaction, even after the
    // first owner message consumes the one-shot continuation.
    compacted_context:Option<String>,compacted_pending:bool,
    history:VecDeque<SavedTurn>,history_truncated:bool,last_turn:Option<SavedTurn>,
    updates:VecDeque<SessionUpdate>,update_bytes:usize,
    #[cfg(target_os="linux")] verification_job:Option<Arc<VerificationJobState>>,
}
// A label, candidate-list replacement or disappearance of an unsupported
// descriptor is not evidence of an actual effective selection change. Only
// compare positive, previously and currently reported selections; the more
// conservative existing telemetry invalidation remains separate.
fn cache_selection_changed(previous:&NegotiatedCapabilities,next:&NegotiatedCapabilities)->bool{
    let model_changed=previous.reviewed_reader_model().zip(next.reviewed_reader_model())
        .is_some_and(|(old,new)|old!=new);
    model_changed||previous.options.iter().filter(|o|o.research_control_allowed()).any(|old|
        next.options.iter().any(|new|new.research_control_allowed()&&new.id==old.id
            &&new.legacy==old.legacy&&new.current!=old.current))
}
impl State{
    fn cache_reuse_started(&mut self,revision:Option<u64>){
        if revision.is_some()&&self.status.cache_reuse_warning_revision==revision{
            self.status.cache_reuse_warning_revision=None;self.runtime_changed();
        }
    }
    fn queue_owner(&self,scope:QueueScope)->Result<QueueOwner>{
        Ok(QueueOwner{local_id:self.status.local_id.clone(),session_epoch:self.status.session_epoch.clone(),
            remote_sha256:format!("{:x}",Sha256::digest(self.status.remote_id.as_ref().context("session not attached")?.as_bytes())),
            binding:self.status.binding.clone(),scope,config_revision:self.status.config_revision})
    }
    fn queue_resume_boundary(&self)->(QueueResumeReadiness,Option<u64>){
        use QueueResumeReadiness::*;
        let Some(q)=&self.queue else{return (Unavailable,None)};
        if !self.logical.authorized()||!self.queue_owner(q.scope().clone()).is_ok_and(|o|q.may_resume(&o)){
            return (Unavailable,None);
        }
        #[cfg(target_os="linux")] if self.verification_job.is_some(){return (Unavailable,None);}
        if self.status.phase==SessionPhase::Running&&!self.cancel_requested{
            return self.status.active_turn.map_or((Unavailable,None),|turn|(Running,Some(turn)));
        }
        if !self.runtime_idle(){return (Unavailable,None);}
        let completed=self.last_turn.as_ref().filter(|t|
            !self.cancel_requested&&t.result.stop_reason=="end_turn"&&self.status.completed_turn==Some(t.turn)&&self.logical.can_advance(t.turn));
        if let Some(t)=completed{return (Completed,Some(t.turn));}
        if self.logical.permits_new_attempt(){(NeedsNewCompletedTurn,None)}else{(Unavailable,None)}
    }
    fn queue_pause(&mut self,reason:&str){
        if let Some(q)=self.queue.as_mut(){if q.pause(reason).is_err(){self.status.runtime_error=Some("Queue persistence failed; automatic dispatch disabled".into());}self.runtime_changed();}
    }
    fn publish_logical(&mut self){
        if let Some(r)=self.logical.take_receipt(){
            let Some((first,last))=r.initial_turn.zip(r.final_turn)else{return;};
            let ok=r.queue_may_advance && !self.cancel_requested && !self.status.transcript_persist_failed && self.logical.authorized()
                && self.logical.config_current(self.status.config_revision);
            self.logical.boundary=ok.then_some(last);
            let state=if ok{QueueEntryState::Completed{turn:last}}else if matches!(r.reason,TerminalReason::Interrupted){QueueEntryState::Uncertain{turn:last}}else{QueueEntryState::Stopped{turn:last}};
            if let Some(q)=self.queue.as_mut(){if q.finish_logical(first,last,state,ok).is_err(){self.status.runtime_error=Some("Logical queue receipt unavailable".into());}}
            self.runtime_changed();
        }
    }
    fn queue_finish(&mut self,turn:u64,state:QueueEntryState,normal:bool){
        if let Some(q)=self.queue.as_mut(){if q.finish(turn,state,normal).is_err(){self.status.runtime_error=Some("Queue receipt persistence failed; automatic dispatch disabled".into());}self.runtime_changed();}
    }
    fn runtime_changed(&mut self){
        self.status.runtime_revision=self.status.runtime_revision.saturating_add(1);
    }
    fn config_changed(&mut self,next:NegotiatedCapabilities){
        if self.status.negotiated.as_deref()==Some(&next){return;}
        let cache_changed=self.status.negotiated.as_deref().is_some_and(|previous|cache_selection_changed(previous,&next));
        let selection_changed=self.status.negotiated.as_deref().is_none_or(|previous|{
            previous.current_model!=next.current_model||previous.current_model_reported!=next.current_model_reported||previous.current_mode!=next.current_mode
                ||previous.options.len()!=next.options.len()
                ||previous.options.iter().any(|old|!next.options.iter().any(|new|new.id==old.id&&new.current==old.current&&new.legacy==old.legacy))
        });
        self.status.negotiated=Some(Arc::new(next));
        self.status.config_revision=self.status.config_revision.saturating_add(1);
        if cache_changed{self.status.cache_reuse_warning_revision=Some(self.status.config_revision);}
        self.logical.revoke();self.publish_logical();
        // Merely changing a display label or available list still invalidates
        // stale menus. An actual selection change additionally invalidates
        // measurements tied to the earlier model/config. Last completed turn
        // usage is historical; a new prompt resets it separately.
        if selection_changed{
            let usage=Arc::make_mut(&mut self.status.usage);
            usage.context=None;usage.model_call=None;usage.account_quota=None;
        }
        self.runtime_changed();
    }
    fn replace_config_options(&mut self,options:&Value){
        if let Some(current)=self.status.negotiated.as_deref(){
            self.config_changed(current.with_options(options));
        }
    }
    fn accept_runtime_event(&mut self,event:&AcpEvent)->bool{
        match event{
            AcpEvent::ConfigOptions{options}=>self.replace_config_options(options),
            AcpEvent::Mode{mode_id}=>{
                if let Some(current)=self.status.negotiated.as_deref(){
                    self.config_changed(current.with_mode(mode_id));
                }
            }
            AcpEvent::Telemetry{update}=>{
                let usage=Arc::make_mut(&mut self.status.usage);
                match update{
                    TelemetryUpdate::Context(context)=>{
                        let mut context=context.clone();
                        if matches!(&context.cumulative,CumulativeUsage::Unchanged){
                            if let Some(previous)=&usage.context{context.cumulative=previous.cumulative.clone();}
                        }
                        usage.context=Some(context);
                    }
                    TelemetryUpdate::ModelCall(value)=>usage.model_call=Some(value.clone()),
                    TelemetryUpdate::Turn(value)=>usage.turn=Some(value.clone()),
                    TelemetryUpdate::AccountQuota(value)=>usage.account_quota=value.clone(),
                }
                self.runtime_changed();
            }
            _=>return false,
        }
        true
    }
    fn runtime_idle(&self)->bool{
        self.status.phase==SessionPhase::Ready&&self.status.active_turn.is_none()
            &&!self.status.config_pending&&!self.status.quota_pending
    }
    fn event(&mut self,turn:Option<u64>,event:AcpEvent){
        // Only actual prompt events feed statistics; idle telemetry remains
        // session-local and cannot be counted as a new prompt.
        if turn.is_some()&&turn==self.status.active_turn&&matches!(&event,AcpEvent::Telemetry{..}|AcpEvent::ToolStatus{..}|AcpEvent::NativeResearchTool{..}|AcpEvent::NativeResearchReceipt{..}|AcpEvent::NativeLifecycleReport{..}){
            if let Some(observer)=self.turn_observer.as_mut(){
                observer.observe(&event);
                let stats=observer.statistics();
                self.status.cumulative_tool_calls=self.completed_tool_calls.and_then(|total|
                    stats.tools.exact_observed_calls().and_then(|n|total.checked_add(n)));
                self.status.turn_statistics=Some(Arc::new(stats));
                self.runtime_changed();
            }
        }
        // Runtime configuration/usage is bounded typed state, not transcript
        // text, raw JSON update backlog, or persistent conversation history.
        if self.accept_runtime_event(&event){return;}
        let size=serde_json::to_vec(&event).map(|b|b.len()).unwrap_or(usize::MAX);
        if self.updates.len()>=MAX_EVENTS||size>MAX_EVENT_BYTES.saturating_sub(self.update_bytes){self.status.updates_truncated=true;return;}
        self.update_bytes+=size;
        self.updates.push_back(SessionUpdate{local_id:self.status.local_id.clone(),turn,event});
    }
    fn start_observer(&mut self,turn:u64){
        self.status.telemetry_persist_failed=false;
        self.status.turn_statistics=None;
        match TurnAccumulator::start_with_epoch(&self.status,turn,&self.status.session_epoch){
            Ok(observer)=>{self.status.turn_statistics=Some(Arc::new(observer.statistics()));self.turn_observer=Some(observer);}
            Err(_)=>{
                self.status.telemetry_persist_failed=true;
                // The prompt path may still run despite unavailable
                // instrumentation. Its cumulative count is no longer proven.
                self.completed_tool_calls=None;
                self.status.cumulative_tool_calls=None;
            }
        }
        self.runtime_changed();
    }
    fn finish_observer(&mut self,outcome:TurnOutcome)->Option<Arc<TurnTelemetryRecord>>{
        let observer=self.turn_observer.take()?;
        let record=Arc::new(observer.finish(&self.status,outcome));
        self.completed_tool_calls=self.completed_tool_calls.and_then(|total|
            record.statistics.tools.exact_observed_calls().and_then(|n|total.checked_add(n)));
        self.status.cumulative_tool_calls=self.completed_tool_calls;
        self.status.turn_statistics=Some(Arc::new(record.statistics.clone()));
        self.runtime_changed();
        Some(record)
    }
    /// Called once after the exact owner-reviewed XML execution permit was
    /// claimed. XML runs between physical turns and is not reported as a
    /// native/provider call by TurnAccumulator. A result or acknowledgement
    /// must not count it again.
    fn xml_tool_admitted(&mut self){
        self.completed_tool_calls=self.completed_tool_calls.and_then(|n|n.checked_add(1));
        self.status.cumulative_tool_calls=self.completed_tool_calls;
        self.runtime_changed();
    }
    fn receipt_published(&mut self,record:Arc<TurnTelemetryRecord>,persisted:bool){
        self.status.last_turn_telemetry=Some(record);
        self.status.telemetry_persist_failed=!persisted;
        self.runtime_changed();
    }
    fn finish(&mut self,turn:u64,text:String,result:PromptResult){
        let value=SavedTurn{turn,user_text:text,result};self.status.completed_turn=Some(turn);self.last_turn=Some(value.clone());self.history.push_back(value);
        while self.history.len()>256||self.history.iter().map(|t|serde_json::to_vec(t).map(|v|v.len()).unwrap_or(MAX_HISTORY)).sum::<usize>()>MAX_HISTORY-4096{
            self.history.pop_front();self.history_truncated=true;
        }
    }
}
// Hold the non-clonable lease until the worker and its ACP child are gone.
#[derive(Default)]
struct LaunchGuard {
    #[cfg(target_os="linux")]
    managed:Option<(crate::managed_workspace::ManagedLease,AgentLaunchReview)>,
    #[cfg(target_os="linux")]
    proof:Mutex<Option<(ManagedHistoryProof,String)>>,
}
impl LaunchGuard {
    fn has_managed_lease(&self)->bool{
        #[cfg(target_os="linux")] {self.managed.is_some()}
        #[cfg(not(target_os="linux"))] {false}
    }
    fn verify(&self,review:&AgentLaunchReview)->Result<()> {
        #[cfg(target_os="linux")]
        if let Some((lease,original))=&self.managed{
            lease.verify(original)?;
            if let Some((proof,remote))=self.proof.lock().unwrap().as_ref(){lease.verify_history(original,proof,remote)?;}
        }
        review.reverify_cwd()
    }
    fn bind_after_attach(&self,remote:&str)->Result<Option<ManagedHistoryProof>>{
        #[cfg(target_os="linux")]
        if let Some((lease,original))=&self.managed{
            let mut proof=self.proof.lock().unwrap();
            if let Some((existing,expected))=proof.as_ref(){
                ensure!(remote==expected,"managed remote session differs");
                lease.verify_history(original,existing,remote)?;
                return Ok(Some(existing.clone()));
            }
            let committed=lease.commit_history(original,remote)?;
            *proof=Some((committed.clone(),remote.to_owned()));
            return Ok(Some(committed));
        }
        let _=remote;Ok(None)
    }
}
/// Construct the explicitly approved compatibility payload once. JSON escaping
/// keeps user/source content distinct from the native host instructions.
fn fallback_wire(prompt:&str,text:&str)->Result<String>{
    let wire=serde_json::to_string(&serde_json::json!({
        "litshop_host_instructions":prompt,
        "explicit_user_request":text
    }))?;
    ensure!(wire.len()<=MAX_PROMPT,"approved prompt plus host instructions exceeds ACP limit");
    Ok(wire)
}
#[cfg(target_os="linux")]
#[derive(Default)]
struct VerificationJobState(std::sync::atomic::AtomicU8);
#[cfg(target_os="linux")]
impl VerificationJobState {
    fn cancel(&self){let _=self.0.compare_exchange(0,1,std::sync::atomic::Ordering::AcqRel,std::sync::atomic::Ordering::Acquire);}
    fn begin_commit(&self)->Result<()> {
        ensure!(self.0.compare_exchange(0,2,std::sync::atomic::Ordering::AcqRel,std::sync::atomic::Ordering::Acquire).is_ok(),"verification cancelled");
        Ok(())
    }
    fn live(&self)->bool {self.0.load(std::sync::atomic::Ordering::Acquire)!=1}
}
/// Dropping the receiver cancels a queued or in-progress review before
/// publication. Once an explicitly approved commit starts it is not undone.
#[cfg(target_os="linux")]
pub struct VerificationJob<T>{state:Arc<VerificationJobState>,receiver:mpsc::Receiver<Result<T>>}
#[cfg(target_os="linux")]
impl<T> VerificationJob<T>{
    pub fn try_recv(&self)->std::result::Result<Result<T>,mpsc::TryRecvError>{self.receiver.try_recv()}
}
#[cfg(target_os="linux")]
impl<T> Drop for VerificationJob<T>{fn drop(&mut self){self.state.cancel();}}
#[cfg(target_os="linux")]
type VerificationCommand=Box<dyn FnOnce(&LaunchGuard,&Arc<Mutex<State>>)+Send>;
/// Host-only proof for an already reviewed, exact tool-free research
/// evidence turn. The cheap scope check is allowed before queue admission
/// and before journaling. If the turn reaches writer admission, the full original-source proof runs
/// exactly once after frame encoding (not physical OS-pipe write).
/// Neither callback creates scope; the caller must have reviewed the evidence.
pub struct ReviewedTaskEvidenceGuard{
    before_journal:crate::acp::OwnedTurnGuard,
    before_writer:crate::acp::OwnedTurnGuard,
}
impl ReviewedTaskEvidenceGuard{
    pub fn new(before_journal:crate::acp::OwnedTurnGuard,before_writer:crate::acp::OwnedTurnGuard)->Self{
        Self{before_journal,before_writer}
    }
}
/// Owner-held original/record identity and same complete-wire guard. Only
/// the reader's one new first turn consumes this release proof.
pub struct ReviewedReaderHistoryGuard{expected_turn:u64,expected_config_revision:u64,expected_model:String,current:crate::acp::OwnedTurnGuard}
impl ReviewedReaderHistoryGuard{
    pub fn new(expected_config_revision:u64,expected_model:String,current:crate::acp::OwnedTurnGuard)->Result<Self>{
        Self::for_turn(1,expected_config_revision,expected_model,current)
    }
    /// The resumed reader pins the exact first accepted configuration on
    /// every following owner-reviewed turn without resending its history.
    pub fn for_turn(expected_turn:u64,expected_config_revision:u64,expected_model:String,current:crate::acp::OwnedTurnGuard)->Result<Self>{
        ensure!(expected_turn>0&&expected_turn<u64::MAX&&expected_config_revision>0&&expected_config_revision<u64::MAX&&!expected_model.trim().is_empty()&&expected_model.len()<=256&&!expected_model.chars().any(char::is_control),"Invalid exact reader turn/model/config review");
        Ok(Self{expected_turn,expected_config_revision,expected_model,current})
    }
    fn config_current(&self,s:&State)->bool{
        s.status.config_revision==self.expected_config_revision&&!s.status.config_pending
            &&s.status.negotiated.as_ref().and_then(|c|c.reviewed_reader_model())==Some(self.expected_model.as_str())
    }
    fn admitted_current(&self,s:&State,turn:u64)->bool{
        s.reader_history_actor.as_deref()==Some(s.status.local_id.as_str())&&turn==self.expected_turn&&s.next_turn==turn+1&&s.status.active_turn==Some(turn)&&s.status.phase==SessionPhase::Running&&!s.cancel_requested&&self.config_current(s)
    }
}
/// Exact host-reviewed material release held for one actual Quick actor.
/// The source callback is never evaluated while holding actor State.
pub struct ReviewedQuickMaterialGuard{
    id:String,epoch:String,binding:SessionBinding,remote:String,config:u64,model:Option<String>,
    completed:Option<u64>,started:u64,turn:u64,current:crate::acp::OwnedTurnGuard,
}
impl ReviewedQuickMaterialGuard{
    pub fn new(status:&SessionStatus,current:crate::acp::OwnedTurnGuard)->Result<Self>{
        let started=status.started_turn_count.context("Quick Assistant exact turn count unavailable")?;
        let turn=started.checked_add(1).filter(|n|*n<u64::MAX).context("Quick Assistant turn limit")?;
        ensure!(status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending
            &&!status.transcript_persist_failed&&status.completed_turn==Some(started).filter(|n|*n>0),"Quick Assistant exact idle turn unavailable");
        Ok(Self{id:status.local_id.clone(),epoch:status.session_epoch.clone(),binding:status.binding.clone(),
            remote:status.remote_id.clone().context("Quick Assistant remote actor unavailable")?,config:status.config_revision,
            model:status.negotiated.as_ref().and_then(|c|c.reviewed_reader_model()).map(str::to_owned),
            completed:status.completed_turn,started,turn,current})
    }
    fn current_actor(&self,s:&State)->bool{
        s.quick_assistant_actor.as_deref()==Some(self.id.as_str())&&s.status.local_id==self.id&&s.status.session_epoch==self.epoch
            &&s.status.binding==self.binding&&s.status.remote_id.as_deref()==Some(self.remote.as_str())&&s.status.config_revision==self.config
            &&!s.status.config_pending&&!s.status.transcript_persist_failed
            &&s.status.negotiated.as_ref().and_then(|c|c.reviewed_reader_model())==self.model.as_deref()
            &&s.status.completed_turn==self.completed&&s.transcript_scope.is_none()&&s.queue.is_none()&&s.environment.is_none()
            &&s.reader_history_actor.is_none()&&!s.logical.enabled()&&s.fallback_prompt.is_none()&&!s.compacted_pending&&s.compacted_context.is_none()
    }
    fn idle_current(&self,s:&State)->bool{
        self.current_actor(s)&&s.runtime_idle()&&s.next_turn==self.turn&&s.status.started_turn_count==Some(self.started)
    }
    fn admitted_current(&self,s:&State,turn:u64)->bool{
        self.current_actor(s)&&turn==self.turn&&s.next_turn==turn+1&&s.status.started_turn_count==Some(self.started+1)
            &&s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn)&&!s.cancel_requested
    }
}
enum TurnRelease{
    XmlRead(crate::acp::OwnedTurnGuard),
    ExactTaskEvidence(ReviewedTaskEvidenceGuard),
    ReaderHistory(ReviewedReaderHistoryGuard),
    QuickMaterial(ReviewedQuickMaterialGuard),
    #[cfg(any(test,feature="interactive-test-lane"))] InteractiveFixture(interactive_fixture::FixtureRelease),
}
impl TurnRelease{
    fn before_journal(&self)->&crate::acp::OwnedTurnGuard{match self{
        Self::XmlRead(g)=>g,Self::ExactTaskEvidence(g)=>&g.before_journal,Self::ReaderHistory(g)=>&g.current,Self::QuickMaterial(g)=>&g.current,
        #[cfg(any(test,feature="interactive-test-lane"))] Self::InteractiveFixture(r)=>&r.before_journal,
    }}
    fn before_writer(&self)->&crate::acp::OwnedTurnGuard{match self{
        Self::XmlRead(g)=>g,Self::ExactTaskEvidence(g)=>&g.before_writer,Self::ReaderHistory(g)=>&g.current,Self::QuickMaterial(g)=>&g.current,
        #[cfg(any(test,feature="interactive-test-lane"))] Self::InteractiveFixture(r)=>&r.before_writer,
    }}
}
enum Command{Turn{environment:Option<EnvironmentDelivery>,turn:u64,text:String,visible:String,wire:Option<String>,attachments:Vec<PromptAttachment>,queue_claim:Option<String>,release:Option<TurnRelease>},Close,
    SetConfig{expected_revision:u64,choice:AcpConfigChoice,legacy:Option<LegacySelector>},
    RefreshQuota,
    #[cfg(target_os="linux")] Verification(VerificationCommand),
}
struct Entry{shared:Arc<Mutex<State>>,tx:mpsc::SyncSender<Command>,worker:thread::JoinHandle<()>,
    // Nonowning host worker lifetime; even a panic cannot leave a captured
    // Ready state usable after the worker thread has exited.
    worker_liveness:std::sync::Weak<()>,
    #[cfg(target_os="linux")] guard:std::sync::Weak<LaunchGuard>,
}
/// Host-only observed source identity for the future independent compaction
/// owner lane. Not an accepted summary, launch review or turn authority.
/// No raw binding/remote/profile data is serialized or exposed to a model.
#[derive(Clone,PartialEq,Eq)]
pub struct IndependentCompactionSource {
    local:String,epoch:String,through:u64,config_revision:u64,binding:SessionBinding,
    remote:String,negotiated:Arc<NegotiatedCapabilities>,
}
impl IndependentCompactionSource {
    pub fn chat_id(&self)->&str{&self.local}
    pub fn epoch(&self)->&str{&self.epoch}
    pub fn through_turn(&self)->u64{self.through}
}
/// Move-only host preview of the *actual* continuation setup including any
/// restored schemas. It cannot open a provider session or execute a tool.
pub struct PreparedCompactionSetup{
    setup:AcpSessionSetup,receipt:String,source:crate::context_compaction::ManualCompactionPlan,
    source_binding:SessionBinding,source_caps:Arc<NegotiatedCapabilities>,digest:String,
    reviewed_launch:AgentLaunchReview,
}
impl PreparedCompactionSetup{
    pub fn prompt(&self)->Option<&str>{self.setup.compaction_prompt()}
    pub fn digest(&self)->&str{&self.digest}
}
/// Host-private staged continuation. No public send/config/queue methods: the
/// fresh child may initialize, but cannot execute a task or replay old turns.
/// Dropping it closes only the candidate. Owner commits the exact live epoch.
pub struct CompactionContinuation{
    staged:SessionManager,
    source:crate::context_compaction::ManualCompactionPlan,
    receipt:String,
    source_binding:SessionBinding,
    source_caps:Arc<NegotiatedCapabilities>,
    context:String,
}
impl CompactionContinuation{
    pub fn status(&self)->Option<SessionStatus>{self.staged.status(self.source.source_actor().0)}
    pub fn receipt(&self)->&str{&self.receipt}
    /// Bind a fresh environment to the private candidate, not the old actor.
    /// No model message or tool authority is created by this registration.
    pub fn bind_environment(&self,environment:Arc<dyn TurnEnvironment>)->Result<()>{
        let local=self.source.source_actor().0;
        let status=self.status().context("Missing continuation actor")?;
        self.staged.bind_turn_environment(local,&status.session_epoch,self.source.scope(),environment)
    }
}
fn compaction_model(c:&NegotiatedCapabilities)->Option<&str>{
    let mut models=c.options.iter().filter(|o|o.category.as_deref()==Some("model"));
    if let Some(first)=models.next(){
        if models.next().is_some(){return None;}
        let ConfigValue::Select(id)=&first.current else{return None;};
        return Some(id);
    }
    c.reported_current_model()
}
fn same_compaction_selection(old:&NegotiatedCapabilities,new:&NegotiatedCapabilities)->bool{
    compaction_model(old).is_some()&&compaction_model(old)==compaction_model(new)
        &&old.current_mode==new.current_mode&&old.options.len()==new.options.len()
        &&old.options.iter().all(|o|new.options.iter().any(|n|o.id==n.id&&o.legacy==n.legacy&&o.current==n.current))
}
fn compaction_source_current(s:&State,p:&crate::context_compaction::ManualCompactionPlan)->bool{
    let (local,epoch)=p.source_actor();
    s.runtime_idle()&&s.status.local_id==local&&s.status.session_epoch==epoch&&s.transcript_scope.as_ref()==Some(p.scope())
        &&p.scope().project_id.is_some()&&p.scope().task_id.is_none()&&p.scope().task_attempt_id.is_none()
        &&s.status.binding.managed.is_none()&&s.status.config_revision==p.config_revision
        &&s.status.completed_turn==Some(p.through_turn())&&s.next_turn==p.through_turn()+1&&!s.status.transcript_persist_failed
        &&s.queue.as_ref().is_none_or(|q|q.snapshot().entries.is_empty()&&q.permits_manual())&&!s.compacted_pending&&s.logical.permits_new_attempt()
        &&{#[cfg(target_os="linux")] {s.verification_job.is_none()} #[cfg(not(target_os="linux"))] {true}}
}
#[derive(Default)]
pub struct SessionManager{entries:BTreeMap<String,Entry>,result_guard:crate::execution_result_guard::ResultGuard}
impl SessionManager{
    pub fn new()->Self{Self::default()}
    /// Install the owner-held guard before opening sessions. Its shared
    /// matcher may then rotate without replacing the guard or an actor.
    pub fn set_result_guard(&mut self,guard:crate::execution_result_guard::ResultGuard)->Result<()> {
        ensure!(self.entries.is_empty(),"Set the execution guard before opening sessions");self.result_guard=guard;Ok(())
    }
    pub fn result_guard(&self)->crate::execution_result_guard::ResultGuard{self.result_guard.clone()}
    pub fn open_new(&mut self,local_id:String,review:AgentLaunchReview,choices:Vec<AcpConfigChoice>,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        self.open_new_with_setup(local_id,review,choices,AcpSessionSetup::default(),approved,auth)
    }
    /// The setup contains only the fresh, explicitly reviewed session access
    /// and approved host prompt. The caller owns its revocable tool lease.
    pub fn open_new_with_setup(&mut self,local_id:String,review:AgentLaunchReview,choices:Vec<AcpConfigChoice>,setup:AcpSessionSetup,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        let binding=SessionBinding::from_review(&review);
        self.open(local_id,binding,review,AcpAttach::New{choices},None,setup,approved,auth,LaunchGuard::default())
    }
    /// Linux-only explicit opt-in. A local v3 proof is committed only after
    /// successful native attach, before the conversation can become ready.
    #[cfg(target_os="linux")]
    pub fn open_new_managed(&mut self,local_id:String,original:AgentLaunchReview,
        preview:crate::managed_workspace::WorkspacePreview,choices:Vec<AcpConfigChoice>,approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()> {
        self.open_new_managed_with_setup(local_id,original,preview,choices,AcpSessionSetup::default(),approved,auth)
    }
    #[cfg(target_os="linux")]
    pub fn open_new_managed_with_setup(&mut self,local_id:String,original:AgentLaunchReview,
        preview:crate::managed_workspace::WorkspacePreview,choices:Vec<AcpConfigChoice>,setup:AcpSessionSetup,approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        ensure!(approved&&original.cwd().is_none(),"explicit managed launch approval required");
        ensure!(valid_id(&local_id)&&self.entries.len()<MAX_SESSIONS&&!self.entries.contains_key(&local_id),"conversation ID or capacity invalid");
        original.reverify()?;
        let binding=SessionBinding::from_review(&original);
        let lease=preview.approve(approved)?;
        lease.verify(&original)?;
        let mut fixed=original.profile().clone();
        fixed.cwd=Some(lease.path().to_owned());
        let launch=fixed.review()?;
        ensure!(launch.program()==original.program()&&launch.sha256()==original.sha256()&&launch.auxiliary_hashes()==original.auxiliary_hashes()&&launch.cwd()==Some(lease.path()),"managed launch differs from reviewed executable or proposed directory");
        self.open(local_id,binding,launch,AcpAttach::New{choices},None,setup,approved,auth,LaunchGuard{managed:Some((lease,original)),proof:Mutex::new(None)})
    }
    /// Restore local history and explicitly attach the same bound profile.
    /// No previous user messages or source data are re-sent to the agent.
    pub fn open_saved(&mut self,history:SavedConversation,review:AgentLaunchReview,resume:bool,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        self.open_saved_with_setup(history,review,resume,AcpSessionSetup::default(),approved,auth)
    }
    /// Stored history contains no access grant. Any tool access on reattach
    /// must be supplied anew by the trusted, currently reviewed host.
    pub fn open_saved_with_setup(&mut self,history:SavedConversation,review:AgentLaunchReview,resume:bool,setup:AcpSessionSetup,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        let binding=SessionBinding::from_review(&review);
        history.validate()?;
        // ACP v1 restores only the original cwd, not the current target of a
        // replaced directory or symlink. Legacy and temp histories stay
        // readable/exportable without starting any remote session.
        history.check_restore_binding(&review)?;
        review.reverify_cwd().map_err(|_|HistoryRestoreBlock::DirectoryChanged)?;
        let attach=if resume{AcpAttach::Resume{session_id:history.remote_id.clone()}}else{AcpAttach::Load{session_id:history.remote_id.clone()}};
        self.open(history.local_id.clone(),binding,review,attach,Some(history),setup,approved,auth,LaunchGuard::default())
    }
    #[cfg(target_os="linux")]
    pub fn open_saved_managed(&mut self,history:SavedConversation,original:AgentLaunchReview,
        preview:crate::managed_workspace::ManagedRestorePreview,resume:bool,approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        self.open_saved_managed_with_setup(history,original,preview,resume,AcpSessionSetup::default(),approved,auth)
    }
    #[cfg(target_os="linux")]
    pub fn open_saved_managed_with_setup(&mut self,history:SavedConversation,original:AgentLaunchReview,
        preview:crate::managed_workspace::ManagedRestorePreview,resume:bool,setup:AcpSessionSetup,approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        history.validate()?;
        ensure!(approved&&history.format==MANAGED_HISTORY_FORMAT&&original.cwd().is_none(),"explicit managed history approval required");
        ensure!(valid_id(&history.local_id)&&self.entries.len()<MAX_SESSIONS&&!self.entries.contains_key(&history.local_id),"conversation ID or capacity invalid");
        ensure!(history.binding.profile_id==original.profile().id&&history.binding.profile_revision==original.profile().revision
            &&history.binding.executable_sha256==original.sha256()&&history.binding.auxiliary_fingerprint==original.auxiliary_fingerprint(),"managed history profile changed");
        let proof=history.binding.managed.clone().context("managed proof missing")?;
        let remote=history.remote_id.clone();
        let lease=preview.approve(&original,&proof,&remote,approved)?;
        let mut fixed=original.profile().clone();fixed.cwd=Some(lease.path().to_owned());
        let launch=fixed.review()?;
        ensure!(launch.program()==original.program()&&launch.sha256()==original.sha256()&&launch.auxiliary_hashes()==original.auxiliary_hashes()&&launch.cwd()==Some(lease.path()),"managed launch differs from reviewed executable or directory");
        let attach=if resume{AcpAttach::Resume{session_id:remote.clone()}}else{AcpAttach::Load{session_id:remote.clone()}};
        self.open(history.local_id.clone(),history.binding.clone(),launch,attach,Some(history),setup,approved,auth,LaunchGuard{managed:Some((lease,original)),proof:Mutex::new(Some((proof,remote)))})
    }
    fn open(&mut self,local_id:String,binding:SessionBinding,review:AgentLaunchReview,attach:AcpAttach,saved:Option<SavedConversation>,mut setup:AcpSessionSetup,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static,guard:LaunchGuard)->Result<()>{
        ensure!(approved,"explicit native trust and session approval required");
        binding.validate()?;ensure!(valid_id(&local_id)&&self.entries.len()<MAX_SESSIONS&&!self.entries.contains_key(&local_id),"conversation ID or capacity invalid");
        // Reject the entire forged research ceiling before the ACP child
        // opens or a lazy discovery response reaches the model.
        setup.validate_workload_catalog()?;
        if setup.quick_assistant_actor.is_some(){ensure!(saved.is_none()&&matches!(&attach,AcpAttach::New{..})&&review.cwd().is_none()&&review.profile().allows_role(crate::agent_profiles::AgentRoleKind::Assistant),"Quick Assistant requires a fresh text-only owner session without workspace");}
        if setup.reader_history_actor.is_some(){ensure!(saved.is_none()&&matches!(&attach,AcpAttach::New{..})&&setup.xml_guard().is_some(),"Reader history requires a fresh owner-bound session");}
        if setup.has_tool_catalog(){setup=setup.with_effective_tool_transport(review.effective_tool_transport()?)?;}
        ensure!(setup.manager_workspace_binding_current(&local_id),
            "Workspace or XML main Coordinator requires exact project or independent conversation binding");
        let mut project_launch=setup.project_launch.clone();
        if let Some(attempt)=&setup.task_attempt {
            ensure!(attempt.run_id==local_id,"Task launch does not match attempt");
            if let Some(scope)=&mut project_launch{
                scope.task_id=Some(attempt.task_id.clone());scope.task_attempt_id=Some(attempt.run_id.clone());scope.validate()?;
            }
        }
        // The host's per-attempt alert channel follows exactly this owned
        // session, never the manager-wide shared credential policy.
        let result_guard=if let Some(channel)=setup.security_alerts.clone(){
            let scope=channel.scope();
            ensure!(scope.attempt_id()==local_id,"Security observation attempt mismatch");
            let launch_scope=project_launch.as_mut().context("Security observation project missing")?;
            ensure!(launch_scope.project_id.as_deref()==Some(scope.project_id())
                &&launch_scope.project_revision==Some(scope.generation())
                &&launch_scope.task_id.as_deref().is_none_or(|id|id==scope.task_id())
                &&launch_scope.task_attempt_id.as_deref().is_none_or(|id|id==scope.attempt_id()),
                "Security observation launch scope mismatch");
            launch_scope.task_id=Some(scope.task_id().into());
            launch_scope.task_attempt_id=Some(scope.attempt_id().into());
            ensure!(crate::execution_security_signal::SecurityAlertScope::from_transcript(launch_scope)?==*scope,
                "Security observation launch scope mismatch");
            self.result_guard.for_attempt(channel)?
        }else{self.result_guard.clone()};
        if setup.has_reviewed_task_setup(){
            ensure!(saved.is_none()&&matches!(&attach,AcpAttach::New{..}),"Sealed reviewed task requires a fresh owned session");
            setup.check_reviewed_task_setup(&result_guard)?;
        }
        ensure!((project_launch.is_none()&&!review.profile().is_agy())||review.cwd().is_none()||guard.has_managed_lease(),
            "Project and AGY sessions require private temporary or reviewed managed workspace; fixed profile working directory was not disclosed");
        let history=saved.as_ref().map(|h|h.turns.clone()).unwrap_or_default();
        // Legacy saved histories contain terminal text, but no complete
        // admitted/attempt receipt chain or exact tool counts (failed starts
        // may be absent even when transcript text was not truncated).
        // Never guess conversation-lifetime totals on load/resume.
        let started_turn_count=saved.is_none().then_some(0u64);
        let cumulative_tool_calls=saved.is_none().then_some(0u64);
        let next_turn=history.last().map_or(1,|t|t.turn.saturating_add(1));
        ensure!(next_turn<u64::MAX,"conversation turn limit");
        let logical=SessionLoop::new(setup.xml_catalog.clone(),setup.native_loop_names(),setup.task_attempt.clone(),setup.independent_workspace_id.clone(),setup.xml_guard());
        #[cfg(feature="interactive-test-lane")]
        let mut logical=logical;
        #[cfg(feature="interactive-test-lane")]
        let controlled_interactive=if let Some(lifetime)=setup.controlled_interactive_lifetime{
            let seal=setup.reviewed_task_setup_digest().context("Controlled interactive launch requires exact sealed setup")?.to_owned();
            logical.enable_controlled_interactive_fixture(lifetime)?;
            Some(interactive_fixture::ControlledInteractiveState::new(seal))
        }else{None};
        let shared=Arc::new(Mutex::new(State{result_guard:result_guard.clone(),lazy_view:setup.lazy_view(),environment:None,reader_history_actor:setup.reader_history_actor.clone(),quick_assistant_actor:setup.quick_assistant_actor.clone(),logical,
            #[cfg(feature="interactive-test-lane")] controlled_interactive,
            status:SessionStatus{local_id:local_id.clone(),session_epoch:uuid::Uuid::new_v4().to_string(),binding,phase:SessionPhase::Opening,active_turn:None,completed_turn:history.last().map(|t|t.turn),started_turn_count,cumulative_tool_calls,remote_id:None,error:None,connection_failure:None,updates_truncated:false,negotiated:None,transport_observation:None,config_revision:0,cache_reuse_warning_revision:None,runtime_revision:0,config_pending:false,quota_pending:false,
            supports_account_quota:false,host_context_budget:review.profile().context_budget,usage:Arc::new(SessionUsageSnapshot::default()),turn_statistics:None,last_turn_telemetry:None,telemetry_persist_failed:false,transcript_persist_failed:false,runtime_error:None},cancel:None,cancel_requested:false,next_turn,queue:None,turn_observer:None,completed_tool_calls:cumulative_tool_calls,transcript_scope:project_launch,transcript_scope_frozen:false,fallback_prompt:None,compacted_context:None,compacted_pending:false,last_turn:history.last().cloned(),history:history.into(),history_truncated:saved.as_ref().is_some_and(|h|h.truncated),updates:VecDeque::new(),update_bytes:0,#[cfg(target_os="linux")] verification_job:None}));
        if setup.native_loop_names().is_some(){setup.native_loop=Some(Arc::new(session_logical::NativeHost(Arc::downgrade(&shared))));}
        let (tx,rx)=mpsc::sync_channel(1);
        let worker_state=shared.clone();
        let guard=Arc::new(guard);
        #[cfg(target_os="linux")] let weak_guard=Arc::downgrade(&guard);
        let liveness=Arc::new(());
        let worker_liveness=Arc::downgrade(&liveness);
        let worker=thread::Builder::new().name("lit-acp-conversation".into()).spawn(move||{
            // This is the only strong token; captured observers must not
            // prolong it. Dropped on normal return and unwinding.
            let _liveness=liveness;
            let work=(||->Result<()>{
                guard.verify(&review)?;
                ensure!(setup.session_authorized(),"Reviewed research session authority unavailable");
                if worker_state.lock().unwrap().status.phase==SessionPhase::Closing{return Ok(())}
                let mut client=AcpClient::spawn_reviewed(&review,approved).context(AcpConnectFailure::Launch)?;
                client.set_result_guard(result_guard.clone());
                client.restrict_to_research_controls();
                {let mut s=worker_state.lock().unwrap();if s.status.phase==SessionPhase::Closing{return Ok(())}s.cancel=Some(client.cancel_handle());}
                client.initialize().context(AcpConnectFailure::Handshake)?;
                guard.verify(&review)?;
                let witness=crate::transport_probe::TransportProbeWitness::observed(&review,client.agent_capabilities())?;
                {let mut s=worker_state.lock().unwrap();s.status.transport_observation=Some(witness.capabilities());s.runtime_changed();}
                // Advisory capability cache only. The freshly initialized
                // connection still checks the original frozen mode before
                // session/new. An unavailable cache never grants a tool.
                let _=crate::transport_probe::remember(&review,&witness);
                // Direct native calls are permitted only while this exact reviewed
                // conversation has a currently approved prompt, never during
                // attach/replay or following cancellation. Do not hold the
                // session mutex across identity verification or native work.
                let call_state=worker_state.clone();
                let call_guard=guard.clone();
                let call_review=review.clone();
                client.set_session_setup(setup.with_authority_guard(move||{
                    let active=call_state.lock().map(|s|
                        s.status.phase==SessionPhase::Running && s.status.active_turn.is_some()
                            && s.status.remote_id.is_some()&&!s.cancel_requested
                    ).unwrap_or(false);
                    active&&call_guard.verify(&call_review).is_ok()
                }))?;
                if worker_state.lock().unwrap().status.phase==SessionPhase::Closing{return Ok(())}
                guard.verify(&review)?;
                let auth_state=worker_state.clone();
                let auth_review=review.clone();
                let auth_guard=guard.clone();
                let attached=client.attach_with_native_consent(attach,move |methods|{
                    if auth_state.lock().unwrap().status.phase==SessionPhase::Closing{return None;}
                    // Host callback must be bounded and deny on window close.
                    let selected=auth(methods);
                    if auth_state.lock().unwrap().status.phase==SessionPhase::Closing||auth_guard.verify(&auth_review).is_err(){return None;}
                    selected
                })?;
                guard.verify(&review)?;
                let negotiated=Arc::new(NegotiatedCapabilities::from_attach(client.agent_capabilities(),&attached.state,client.auth_methods().len()));
                let id=attached.session_id;
                let fallback=client.fallback_system_prompt().map(str::to_owned);
                let managed=guard.bind_after_attach(&id)?;
                {let mut s=worker_state.lock().unwrap();s.status.binding.managed=managed;if s.status.phase==SessionPhase::Closing{return Ok(())}s.status.remote_id=Some(id.clone());s.status.negotiated=Some(negotiated);s.fallback_prompt=fallback;s.status.phase=SessionPhase::Ready;s.cancel=Some(client.cancel_handle());
                    s.status.config_revision=1;s.status.supports_account_quota=client.supports_account_quota();
                    let omitted=client.ignored_saved_config_choices();
                    if omitted>0{s.status.runtime_error=Some(format!("Ignored {omitted} disallowed or unavailable saved configuration choice(s); no mode or approval switch was sent."));}
                    Arc::make_mut(&mut s.status.usage).account_quota=client.account_quota().cloned();
                    s.runtime_changed();
                    if attached.replay_truncated{s.status.updates_truncated=true;}
                    // The successful attach response has final config
                    // precedence; never overwrite it with earlier replay.
                    for event in attached.replay{if !matches!(event,AcpEvent::ConfigOptions{..}|AcpEvent::Mode{..}){s.event(None,event);}}}
                let mut pending_command=None;
                let mut queued_drain_batches=0usize;
                loop{
                    let mut command=if pending_command.is_some(){pending_command.take()}else{
                        match rx.recv_timeout(std::time::Duration::from_millis(100)){
                            Ok(command)=>Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout)=>None,
                            Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                        }
                    };
                    let closing=worker_state.lock().unwrap().status.phase==SessionPhase::Closing;
                    // A locally admitted Turn must retain its user input and
                    // definite unsent terminal when Close wins before dispatch.
                    // A timeout receive can precede the owner's send+close.
                    // Check the already admitted channel once more under the
                    // observed closing boundary before discarding anything.
                    if closing&&command.is_none(){command=rx.try_recv().ok();}
                    if closing&&!matches!(&command,Some(Command::Turn{..})){break;}
                    {let mut s=worker_state.lock().unwrap();s.logical.idle_tick();s.publish_logical();}
                    // Consume idle notifications before starting the next
                    // command. Never knowingly send a stale config selection
                    // or interpret queued idle text as the next prompt's text.
                    // A flooding peer cannot indefinitely stall an accepted
                    // command: bound successive drain batches and fail closed.
                    let cb=worker_state.clone();
                    let queue_empty=if closing{true}else{client.drain_idle_events_bounded(&id,move|event|{
                        let mut s=cb.lock().unwrap();
                        if s.status.phase!=SessionPhase::Closing{s.accept_runtime_event(&event);}
                    })?};
                    if !queue_empty{
                        if command.is_some(){
                            pending_command=command;
                            queued_drain_batches+=1;
                            ensure!(queued_drain_batches<=8,"ACP idle updates exceed queued-command budget");
                        }
                        continue;
                    }
                    queued_drain_batches=0;
                    let Some(command)=command else{continue;};
                    match command{
                        Command::Close=>break,
                        Command::SetConfig{expected_revision,choice,legacy}=>{
                            {
                                let mut s=worker_state.lock().unwrap();
                                if s.status.phase==SessionPhase::Closing{break;}
                                if !s.status.config_pending || s.status.phase!=SessionPhase::Ready
                                    || s.status.active_turn.is_some() || s.status.config_revision!=expected_revision{
                                    s.status.config_pending=false;
                                    s.status.runtime_error=Some("Session configuration changed; choose again".into());
                                    s.runtime_changed();continue;
                                }
                            }
                            guard.verify(&review)?;
                            let cb=worker_state.clone();
                            let requested_id=choice.config_id.clone();
                            let requested_value=choice.value.clone();
                            let callback=move|event|{
                                let mut s=cb.lock().unwrap();
                                // Valid notifications are independent
                                // provider updates and survive a remote
                                // rejection. While pending, no choices can
                                // be made. On success the complete response
                                // still supersedes interim config options.
                                if s.status.phase!=SessionPhase::Closing{
                                    s.accept_runtime_event(&event);
                                }
                            };
                            let result=if let Some(selector)=legacy{
                                client.set_legacy_selection_with_events(&id,selector,requested_value.as_str().context("Legacy selection needs a string")?,callback)
                            }else{client.set_config_option_with_events(&id,choice,callback)};
                            let mut s=worker_state.lock().unwrap();
                            s.cancel=Some(client.cancel_handle());
                            s.status.config_pending=false;
                            if s.status.phase==SessionPhase::Closing{break;}
                            match result{
                                Ok(response)=>{
                                    if legacy.is_some(){
                                        if let Some(caps)=s.status.negotiated.as_deref(){
                                            let next=caps.with_legacy_state(&response);s.config_changed(next);
                                        }
                                    }else{s.replace_config_options(&response["configOptions"]);}
                                    // The client cleared old quota before this RPC;
                                    // only a freshly reported connection snapshot
                                    // may have arrived during the request.
                                    if let Some(quota)=client.account_quota().cloned(){
                                        Arc::make_mut(&mut s.status.usage).account_quota=Some(quota);
                                    }
                                    let confirmed=s.status.negotiated.as_ref().is_some_and(|caps|caps.options.iter().any(|option|
                                        option.id==requested_id && option.legacy==legacy && serde_json::to_value(&option.current).ok().as_ref()==Some(&requested_value)));
                                    s.status.runtime_error=(!confirmed).then(||"Provider did not confirm the requested value; inspect current options".into());
                                }
                                Err(e) if e.is::<AcpRemoteError>()=>{
                                    if legacy.is_some(){
                                        if let (Some(caps),Some(state))=(s.status.negotiated.as_deref(),client.session_state(&id)){
                                            let next=caps.with_legacy_state(state);s.config_changed(next);
                                        }
                                    }
                                    s.status.runtime_error=Some("Provider rejected session configuration".into());
                                }
                                Err(_)=>{
                                    s.status.runtime_error=Some("Session configuration failed; reconnect explicitly".into());
                                    s.status.error=s.status.runtime_error.clone();s.status.phase=SessionPhase::Failed;
                                    s.runtime_changed();break;
                                }
                            }
                            s.runtime_changed();
                        }
                        Command::RefreshQuota=>{
                            {
                                let mut s=worker_state.lock().unwrap();
                                if s.status.phase==SessionPhase::Closing{break;}
                                if !s.status.quota_pending||s.status.phase!=SessionPhase::Ready||s.status.active_turn.is_some()||!s.status.supports_account_quota{
                                    s.status.quota_pending=false;s.runtime_changed();continue;
                                }
                            }
                            guard.verify(&review)?;
                            let cb=worker_state.clone();
                            let result=client.quota_status_with_events(&id,move|event|{
                                let mut s=cb.lock().unwrap();
                                if s.status.phase!=SessionPhase::Closing{s.accept_runtime_event(&event);}
                            });
                            let mut s=worker_state.lock().unwrap();
                            s.cancel=Some(client.cancel_handle());s.status.quota_pending=false;
                            if s.status.phase==SessionPhase::Closing{break;}
                            match result{
                                Ok(_)=>{Arc::make_mut(&mut s.status.usage).account_quota=client.account_quota().cloned();s.status.runtime_error=None;}
                                // A rejected or malformed optional quota
                                // *read* can leave the ACP session valid.
                                // Preserve the conversation, never stale quota.
                                Err(_) if client.session_state(&id).is_some()=>{
                                    Arc::make_mut(&mut s.status.usage).account_quota=None;
                                    s.status.runtime_error=Some("Provider quota unavailable".into());
                                }
                                Err(_)=>{
                                    Arc::make_mut(&mut s.status.usage).account_quota=None;
                                    s.status.runtime_error=Some("Quota request failed; reconnect explicitly".into());
                                    s.status.error=s.status.runtime_error.clone();s.status.phase=SessionPhase::Failed;
                                    s.runtime_changed();break;
                                }
                            }
                            s.runtime_changed();
                        }
                        #[cfg(target_os="linux")] Command::Verification(job)=>{job(&guard,&worker_state);if worker_state.lock().unwrap().status.phase==SessionPhase::Closing{break;}},
                        Command::Turn{environment,turn,text,visible,wire,attachments,queue_claim,release}=>{
                            #[cfg(any(test,feature="interactive-test-lane"))]
                            let mut release=release;
                            // The exact claim was persisted before command
                            // admission. Recheck after idle provider updates,
                            // immediately before any prompt can cross the wire.
                            if let Some(entry_id)=queue_claim.as_ref(){
                                let mut s=worker_state.lock().unwrap();
                                let valid=s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn)&&!s.cancel_requested&&
                                    s.queue.as_ref().is_some_and(|q|s.queue_owner(q.scope().clone()).is_ok_and(|o|q.valid_claim(entry_id,turn,&o)));
                                let explicitly_stopped=s.status.active_turn==Some(turn)&&s.cancel_requested&&matches!(s.status.phase,SessionPhase::Running|SessionPhase::Closing);
                                if !valid&&!explicitly_stopped{
                                    if s.logical.enabled(){s.logical.session_ended();s.publish_logical();}
                                    else{s.queue_finish(turn,QueueEntryState::Stopped{turn},false);}
                                    s.status.active_turn=None;
                                    if s.status.phase==SessionPhase::Closing{break;}
                                    s.status.phase=SessionPhase::Ready;
                                    s.status.runtime_error=Some("Queued dispatch was stopped before sending; review remaining entries".into());
                                    s.runtime_changed();continue;
                                }
                            }
                            let cb=worker_state.clone();
                            let environment_data=environment.as_ref().filter(|d|!d.data.is_empty()).map(|d|d.data.as_str());
                            let compatibility=environment_data.is_some()||wire.is_some()||!attachments.is_empty()||matches!(&release,Some(TurnRelease::QuickMaterial(_)));
                            let wire_text=wire.as_deref().unwrap_or(&text);
                            // The exact generation survives handle retirement.
                            // Writer admission is not a provider acknowledgement.
                            let dispatch=client.cancel_handle();
                            let mut archive=None;
                            let mut cache_reuse_revision=None;
                            let mut partial=String::new();
                            let mut partial_truncated=false;
                            let result=guard.verify(&review).and_then(|_|{
                                // Actual idle notifications have just been drained.
                                if let Some(TurnRelease::ReaderHistory(g))=&release{
                                    let s=worker_state.lock().map_err(|_|anyhow::anyhow!("Reader actor unavailable"))?;
                                    if s.cancel_requested{drop(s);return client.finish_unsent_cancel();}
                                    ensure!(g.admitted_current(&s,turn),"Reviewed reader model/config changed before journaling");
                                }
                                if let Some(TurnRelease::QuickMaterial(g))=&release{
                                    let s=worker_state.lock().map_err(|_|anyhow::anyhow!("Quick Assistant actor unavailable"))?;
                                    if s.cancel_requested{drop(s);return client.finish_unsent_cancel();}
                                    ensure!(g.admitted_current(&s,turn),"Reviewed Quick material actor changed before journaling");
                                }
                                // Recheck after queue claim and policy rotation, before
                                // the local transcript write or provider dispatch.
                                result_guard.check_bytes(visible.as_bytes())?;
                                result_guard.check_bytes(wire_text.as_bytes())?;
                                if let Some(data)=environment_data{result_guard.check_bytes(data.as_bytes())?;}
                                result_guard.check_json(&serde_json::to_value(&attachments)?)?;
                                // The optional exact disclosure fence is
                                // host-owned. It runs outside worker state locks.
                                ensure!(release.as_ref().is_none_or(|guard|(guard.before_journal())()),"Reviewed disclosure became stale before ACP prompt journaling");
                                // Publish the owner-facing request before any wire dispatch.
                                let (local,epoch,scope)={let s=worker_state.lock().unwrap();
                                    ensure!(matches!(s.status.phase,SessionPhase::Running|SessionPhase::Closing)&&s.status.active_turn==Some(turn),"Admitted turn identity changed before journaling");
                                    if let Some(TurnRelease::ReaderHistory(g))=&release{ensure!(g.admitted_current(&s,turn),"Reviewed reader model/config changed before journaling");}
                                    if let Some(TurnRelease::QuickMaterial(g))=&release{ensure!(g.admitted_current(&s,turn),"Reviewed Quick material actor changed before journaling");}
                                    (s.status.local_id.clone(),s.status.session_epoch.clone(),s.transcript_scope.clone().unwrap_or_default())};
                                let started=TurnTranscriptStore::default_device().and_then(|store|{
                                    let start=store.begin(local,epoch,turn,scope,visible.clone())?;Ok((store,start))
                                });
                                match started{
                                    Ok(v)=>archive=Some(v),
                                    Err(e)=>{let mut s=worker_state.lock().unwrap();s.status.transcript_persist_failed=true;s.runtime_changed();return Err(e);}
                                }
                                {let mut s=worker_state.lock().unwrap();
                                    ensure!(matches!(s.status.phase,SessionPhase::Running|SessionPhase::Closing)&&s.status.active_turn==Some(turn),"Admitted turn identity changed after journaling");
                                    s.start_observer(turn);
                                    if s.cancel_requested{drop(s);return client.finish_unsent_cancel();}
                                }
                                if client.lifecycle_completed(){
                                    // The prompt/queue claim came from an
                                    // explicit owner action and the previous
                                    // actual provider end_turn is verified by
                                    // both actor and transport. Never renew a
                                    // task-bound scheduler grant by queue.
                                    {
                                        let s=worker_state.lock().unwrap();
                                        if s.cancel_requested{drop(s);return client.finish_unsent_cancel();}
                                        ensure!(s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn)
                                            &&s.last_turn.as_ref().is_some_and(|t|t.result.stop_reason=="end_turn"),"previous lifecycle attempt is not normally completed");
                                        if queue_claim.is_some(){
                                            ensure!(s.queue.as_ref().is_some_and(|q|q.scope().task_id.is_none()),"task-bound queue requires a fresh reviewed attempt");
                                        }
                                    }
                                    client.renew_lifecycle_turn()?;
                                }
                                let bound=prompt_content::scoped_binding(wire_text,&attachments,client.prompt_capabilities(),environment_data)?;
                                {let s=worker_state.lock().unwrap();
                                    if s.cancel_requested{drop(s);return client.finish_unsent_cancel();}
                                    ensure!(s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn),"Admitted turn identity changed before provider claim");
                                    if let Some(TurnRelease::ReaderHistory(g))=&release{ensure!(g.admitted_current(&s,turn),"Reviewed reader model/config changed before provider claim");}
                                    if let Some(TurnRelease::QuickMaterial(g))=&release{ensure!(g.admitted_current(&s,turn),"Reviewed Quick material actor changed before provider claim");}
                                    s.logical.claim_provider(turn,&bound)?;
                                    // Pin before the actual writer call; a newer provider config
                                    // arriving during this prompt belongs to the NEXT turn.
                                    cache_reuse_revision=s.status.cache_reuse_warning_revision;
                                    #[cfg(any(test,feature="interactive-test-lane"))]
                                    if let Some(TurnRelease::InteractiveFixture(r))=release.as_mut(){
                                        // Bind actual worker generation only after its
                                        // exact logical payload permit was claimed.
                                        // No writer bit or admission is manufactured.
                                        r.bind_writer(&s,&dispatch,turn,&bound)?;
                                    }
                                }
                                // Source and credential I/O outside State lock; observed exact
                                // model/config fence rechecked at actual writer admission.
                                // Extract only the synchronous guards: the controlled fixture
                                // release also owns a one-shot, Send-only environment delivery.
                                // Writer callbacks must not borrow that wider release enum.
                                let reader_release=match &release{Some(TurnRelease::ReaderHistory(g))=>Some(g),_=>None};
                                let quick_release=match &release{Some(TurnRelease::QuickMaterial(g))=>Some(g),_=>None};
                                let reader_writer=||{if let Some(g)=reader_release{
                                    (g.current)()&&worker_state.lock().is_ok_and(|s|g.admitted_current(&s,turn))
                                }else{false}};
                                let quick_writer=||{if let Some(g)=quick_release{
                                    (g.current)()&&guard.verify(&review).is_ok()&&worker_state.lock().is_ok_and(|s|g.admitted_current(&s,turn))
                                }else{false}};
                                let original_release=match &release{
                                    Some(TurnRelease::ReaderHistory(_))=>Some(&reader_writer as &(dyn Fn()->bool+Send+Sync)),
                                    Some(TurnRelease::QuickMaterial(_))=>Some(&quick_writer as &(dyn Fn()->bool+Send+Sync)),
                                    _=>release.as_ref().map(|r|r.before_writer().as_ref()),
                                };
                                #[cfg(any(test,feature="interactive-test-lane"))]
                                let fixture_lifetime=worker_state.lock().unwrap().logical.fixture_lifetime();
                                #[cfg(any(test,feature="interactive-test-lane"))]
                                let timed_release=||{
                                    fixture_lifetime.as_ref().is_none_or(session_logical::FixtureLifetime::live)
                                        &&original_release.is_none_or(|guard|guard())
                                        &&fixture_lifetime.as_ref().is_none_or(session_logical::FixtureLifetime::live)
                                };
                                #[cfg(any(test,feature="interactive-test-lane"))]
                                let writer_release=if fixture_lifetime.is_some(){
                                    Some(&timed_release as &(dyn Fn()->bool+Send+Sync))
                                }else{original_release};
                                #[cfg(not(any(test,feature="interactive-test-lane")))]
                                let writer_release=original_release;
                                client.prompt_with_environment(&id,wire_text,&attachments,environment_data,writer_release,|event|{
                                if let AcpEvent::AgentText{text:chunk}=&event{
                                    if chunk.len()<=8*1024*1024-partial.len()&&!partial_truncated{partial.push_str(chunk);}else{partial_truncated=true;}
                                }
                                // The explicit user text already exists in the
                                // local transcript. Do not render an ACP echo
                                // of the compatibility envelope as user text.
                                if compatibility&&matches!(&event,AcpEvent::UserText{..}){return;}
                                let mut s=cb.lock().unwrap();if s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn){
                                    // Writer admission alone is insufficient. A real prompt-scoped
                                    // agent response or verified native call establishes progress;
                                    // never consume on user echoes, idle/config updates or quota.
                                    if dispatch.prompt_enqueued()&&matches!(&event,AcpEvent::AgentText{text} if !text.is_empty()){
                                        s.cache_reuse_started(cache_reuse_revision);
                                    }else if dispatch.prompt_enqueued()&&matches!(&event,AcpEvent::NativeResearchTool{..}|AcpEvent::NativeResearchReceipt{..}){
                                        s.cache_reuse_started(cache_reuse_revision);
                                    }
                                    s.event(Some(turn),event);
                                }
                            })});
                            let prompt_attempted=dispatch.prompt_enqueued();
                            let cancelled_before_dispatch=!prompt_attempted&&result.as_ref().is_ok_and(|r|r.stop_reason=="cancelled");
                            let result=result.map(|mut r|{if cancelled_before_dispatch{r.stop_reason="cancelled_before_dispatch".into();}r});
                            // Local admission, a cancellation (which can happen BEFORE any bytes)
                            // and a lost transport reply are not evidence of provider acceptance.
                            let mut env_receipt=environment_data.map(|d|crate::turn_telemetry::EnvironmentReceipt{
                                frame_sha256:format!("{:x}",Sha256::digest(d.as_bytes())),acknowledged:false});
                            if result.as_ref().is_ok_and(|r|r.stop_reason=="end_turn"){
                                if let Some(delivery)=environment{(delivery.acknowledge)();
                                    if let Some(r)=&mut env_receipt{r.acknowledged=true;}}
                            }
                            let mut s=worker_state.lock().unwrap();
                            s.cancel=Some(client.cancel_handle());
                            // Some successful providers report no text (e.g. a
                            // tool-only or empty response). A real accepted
                            // end-turn is sufficient; refusal, local cancel or
                            // transport failure without progress is not.
                            if prompt_attempted&&result.as_ref().is_ok_and(|r|matches!(r.stop_reason.as_str(),"end_turn"|"max_tokens"|"max_turn_requests")){
                                s.cache_reuse_started(cache_reuse_revision);
                            }
                            s.status.active_turn=None;
                            let normal=matches!(&result,Ok(r) if r.stop_reason=="end_turn")&&!s.cancel_requested&&s.status.phase!=SessionPhase::Closing;
                            let queue_outcome=match &result{Ok(_) if normal=>QueueEntryState::Completed{turn},Ok(_)=>QueueEntryState::Stopped{turn},Err(_) if !prompt_attempted=>QueueEntryState::Stopped{turn},Err(_)=>QueueEntryState::Uncertain{turn}};
                            // A physical transcript is finalized below BEFORE a logical
                            // queue receipt. XML intermediate turns are never queue completion.
                            let outcome=match &result{
                                Ok(_) if normal=>TurnOutcome::Completed,
                                Ok(_) if cancelled_before_dispatch=>TurnOutcome::CancelledBeforeDispatch,
                                Ok(r) if r.stop_reason=="cancelled"=>TurnOutcome::Cancelled,
                                Ok(r) if matches!(r.stop_reason.as_str(),"refusal")=>TurnOutcome::Failed,
                                Ok(_)=>TurnOutcome::Interrupted,
                                Err(_) if s.cancel_requested=>TurnOutcome::Interrupted,
                                Err(_)=>TurnOutcome::Failed,
                            };
                            let telemetry=s.finish_observer(outcome).map(|mut r|{Arc::make_mut(&mut r).set_environment_receipt(env_receipt);r});
                            drop(s);
                            let persisted=telemetry.as_ref().is_some_and(|record|TurnTelemetryStore::default_device().and_then(|store|store.append(record)).is_ok());
                            let receipt=telemetry.as_ref().filter(|_|persisted).map(|r|r.id.clone());
                            let archive_failed=archive.is_some_and(|(store,start)|{
                                let (answer,truncated)=match &result{Ok(r)=>(r.text.clone(),false),Err(_)=>(partial,partial_truncated)};
                                store.finish(&start,outcome,answer,truncated,receipt).is_err()
                            });
                            s=worker_state.lock().unwrap();
                            if let Some(record)=telemetry{s.receipt_published(record,persisted);}
                            if archive_failed{s.status.transcript_persist_failed=true;s.queue_pause("Conversation archive receipt failed; queue paused");s.runtime_changed();}

                            if s.logical.enabled()&&cancelled_before_dispatch&&!archive_failed{
                                s.logical.cancel_before_dispatch();s.publish_logical();
                            }else if s.logical.enabled(){
                                let end=match &result{
                                    Ok(r) if normal&&!archive_failed=>ProviderEnd::EndTurn{text:r.text.clone(),truncated:false},
                                    Ok(r) if r.stop_reason=="cancelled"=>ProviderEnd::Cancelled,
                                    Ok(r) if r.stop_reason=="refusal"=>ProviderEnd::Refusal,
                                    _=>ProviderEnd::Interrupted};
                                s.logical.provider_finished(turn,end);s.publish_logical();
                            }else{s.queue_finish(turn,if archive_failed{QueueEntryState::Uncertain{turn}}else{queue_outcome},normal&&!archive_failed);}
                            // Record the actual terminal (including a local
                            // unsent cancellation) even if Close races it.
                            let closing=s.status.phase==SessionPhase::Closing;
                            match result{
                                Ok(result)=>{
                                    let terminal=result.stop_reason=="reference_committed";
                                    s.finish(turn,if attachments.is_empty()&&!matches!(&release,Some(TurnRelease::QuickMaterial(_))){text}else{visible},result);
                                    if terminal{s.status.phase=SessionPhase::Closed;break;}
                                    if archive_failed&&!closing{s.status.error=Some("Conversation archive receipt failed; reconnect explicitly".into());s.status.phase=SessionPhase::Failed;break;}
                                },
                                Err(_)=>{if closing{break;}s.status.error=Some(if s.status.transcript_persist_failed{"Conversation archive unavailable; turn not sent or final receipt not saved"}else{"ACP turn failed; reconnect explicitly"}.into());s.status.phase=SessionPhase::Failed;break;}
                            }
                            if s.status.phase==SessionPhase::Closing{break;}s.status.phase=SessionPhase::Ready;s.runtime_changed();
                        }
                    }
                }
                Ok(())
            })();
            let mut s=worker_state.lock().unwrap();
            if let Some(record)=s.finish_observer(TurnOutcome::Interrupted){
                drop(s);let persisted=TurnTelemetryStore::default_device().and_then(|store|store.append(&record)).is_ok();
                s=worker_state.lock().unwrap();s.receipt_published(record,persisted);
            }
            if s.logical.enabled(){s.logical.session_ended();s.publish_logical();}
            else if let Some(turn)=s.status.active_turn{s.queue_finish(turn,QueueEntryState::Uncertain{turn},false);}
            s.queue_pause("Session closed; queued work cannot automatically resume");
            s.cancel=None;s.fallback_prompt=None;s.status.active_turn=None;
            s.status.config_pending=false;s.status.quota_pending=false;
            s.status.supports_account_quota=false;Arc::make_mut(&mut s.status.usage).account_quota=None;s.runtime_changed();
            if s.status.phase==SessionPhase::Closing{s.status.phase=SessionPhase::Closed;}
            else if let Err(error)=work{
                if s.status.remote_id.is_some(){s.status.error=Some("ACP session operation failed; reconnect explicitly".into());}
                else{let failure=AcpConnectFailure::from_error(&error);s.status.connection_failure=Some(failure);s.status.error=Some(failure.message().into());}
                s.status.phase=SessionPhase::Failed;
            }
            else if s.status.phase!=SessionPhase::Failed{s.status.phase=SessionPhase::Closed;}
        })?;
        self.entries.insert(local_id,Entry{shared,tx,worker,worker_liveness,#[cfg(target_os="linux")] guard:weak_guard});Ok(())
    }
    // Owner-only local verification. No RPC, no extra lease, no process
    // spawn. Holding the conversation state prevents another turn/close
    // during the bounded exact hash review. A dead worker cannot renew it.
    #[cfg(target_os="linux")]
    fn with_managed_verification<T>(&self,id:&str,op:impl FnOnce(&crate::managed_workspace::ManagedLease,&AgentLaunchReview)->Result<T>)->Result<T>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let state=entry.shared.lock().map_err(|_|anyhow::anyhow!("conversation lock unavailable"))?;
        ensure!(state.runtime_idle() && state.verification_job.is_none() && !entry.worker.is_finished(),"managed conversation not ready");
        let guard=entry.guard.upgrade().context("managed lease unavailable")?;
        let (lease,launch)=guard.managed.as_ref().context("managed workspace required")?;
        let proof=guard.proof.lock().map_err(|_|anyhow::anyhow!("managed registration lock unavailable"))?;
        let (proof,remote)=proof.as_ref().context("managed registration unavailable")?;
        ensure!(state.status.binding.managed.as_ref()==Some(proof)&&state.status.remote_id.as_ref()==Some(remote),"managed conversation registration changed");
        lease.verify_history(launch,proof,remote)?;
        let out=op(lease,launch)?;
        lease.verify_history(launch,proof,remote)?;
        Ok(out)
    }
    #[cfg(target_os="linux")]
    pub fn managed_verification_path(&self,id:&str)->Result<std::path::PathBuf>{
        // Path is display-only. The actual job verifies the lease, history
        // and executable on its existing session worker.
        let entry=self.entries.get(id).context("unknown conversation")?;
        let state=entry.shared.lock().unwrap();
        ensure!(state.runtime_idle()&&state.verification_job.is_none(),"managed conversation not ready");
        let guard=entry.guard.upgrade().context("managed lease unavailable")?;
        Ok(guard.managed.as_ref().context("managed workspace required")?.0.path().to_owned())
    }
    #[cfg(target_os="linux")]
    pub fn prepare_verification(&self,id:&str,selected:Vec<crate::research_verification::ArtifactSelection>,method:String)->Result<crate::research_verification::VerificationReview>{
        self.with_managed_verification(id,|lease,launch|crate::research_verification::VerificationReview::prepare(lease,launch,selected,method))
    }
    #[cfg(target_os="linux")]
    pub fn prepare_verification_reopen(&self,id:&str,selected:crate::research_verification::ReceiptSelection)->Result<crate::research_verification::VerificationReopenReview>{
        self.with_managed_verification(id,|lease,launch|crate::research_verification::VerificationReopenReview::prepare(lease,launch,selected))
    }
    #[cfg(target_os="linux")]
    pub fn approve_verification(&self,id:&str,review:crate::research_verification::VerificationReview,approved:bool)->Result<(crate::research_verification::VerificationSummary,String)>{
        self.with_managed_verification(id,|lease,launch|{
            let mut result=review.approve(lease,launch,approved)?;
            Ok((result.public_summary(lease,launch)?,result.receipt_sha256().to_owned()))
        })
    }
    #[cfg(target_os="linux")]
    pub fn approve_verification_reopen(&self,id:&str,review:crate::research_verification::VerificationReopenReview,approved:bool)->Result<(crate::research_verification::VerificationSummary,String)>{
        self.with_managed_verification(id,|lease,launch|{
            let mut result=review.approve(lease,launch,approved)?;
            Ok((result.public_summary(lease,launch)?,result.receipt_sha256().to_owned()))
        })
    }
    #[cfg(target_os="linux")]
    fn enqueue_verification<T:Send+'static>(&self,id:&str,op:impl FnOnce(&crate::managed_workspace::ManagedLease,&AgentLaunchReview,&Arc<Mutex<State>>,&Arc<VerificationJobState>)->Result<T>+Send+'static)->Result<VerificationJob<T>>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&s.status.binding.managed.is_some()&&s.verification_job.is_none()&&!entry.worker.is_finished(),"managed conversation not ready");
        let token=Arc::new(VerificationJobState::default());
        let task=token.clone();
        let (send,receiver)=mpsc::sync_channel(1);
        s.verification_job=Some(token.clone());
        let cmd=Command::Verification(Box::new(move|guard,state|{
            let current=||->Result<()> {
                let s=state.lock().unwrap();
                ensure!(task.live()&&s.status.phase==SessionPhase::Ready&&s.verification_job.as_ref().is_some_and(|j|Arc::ptr_eq(j,&task)),"verification cancelled or session changed");
                Ok(())
            };
            let result=(||{
                current()?;
                let (lease,launch)=guard.managed.as_ref().context("managed workspace required")?;
                let (proof,remote)=guard.proof.lock().unwrap().clone().context("managed registration unavailable")?;
                {let s=state.lock().unwrap();ensure!(s.status.binding.managed.as_ref()==Some(&proof)&&s.status.remote_id.as_ref()==Some(&remote),"managed conversation registration changed");}
                lease.verify_history(launch,&proof,&remote)?;
                current()?;
                let result=op(lease,launch,state,&task)?;
                lease.verify_history(launch,&proof,&remote)?;
                current()?;
                Ok(result)
            })();
            {let mut s=state.lock().unwrap();if s.verification_job.as_ref().is_some_and(|j|Arc::ptr_eq(j,&task)){s.verification_job=None;}}
            let _=send.try_send(result);
        }));
        if entry.tx.try_send(cmd).is_err(){s.verification_job=None;anyhow::bail!("verification worker unavailable");}
        Ok(VerificationJob{state:token,receiver})
    }
    #[cfg(target_os="linux")]
    pub fn prepare_verification_job(&self,id:&str,selected:Vec<crate::research_verification::ArtifactSelection>,method:String)->Result<VerificationJob<crate::research_verification::VerificationReview>> {
        self.enqueue_verification(id,move|lease,launch,_,_|crate::research_verification::VerificationReview::prepare(lease,launch,selected,method))
    }
    #[cfg(target_os="linux")]
    pub fn prepare_verification_reopen_job(&self,id:&str,selected:crate::research_verification::ReceiptSelection)->Result<VerificationJob<crate::research_verification::VerificationReopenReview>> {
        self.enqueue_verification(id,move|lease,launch,_,_|crate::research_verification::VerificationReopenReview::prepare(lease,launch,selected))
    }
    #[cfg(target_os="linux")]
    pub fn approve_verification_job(&self,id:&str,review:crate::research_verification::VerificationReview,approved:bool)->Result<VerificationJob<(crate::research_verification::VerificationSummary,String)>>{
        ensure!(approved,"explicit verification approval required");
        self.enqueue_verification(id,move|lease,launch,state,task|{
            let mut result=review.approve_with_gate(lease,launch,approved,|commit|{
                let s=state.lock().unwrap();
                ensure!(s.status.phase==SessionPhase::Ready&&s.verification_job.as_ref().is_some_and(|j|Arc::ptr_eq(j,task)),"verification session closed");
                task.begin_commit()?;
                commit()
            })?;
            Ok((result.public_summary(lease,launch)?,result.receipt_sha256().to_owned()))
        })
    }
    #[cfg(target_os="linux")]
    pub fn approve_verification_reopen_job(&self,id:&str,review:crate::research_verification::VerificationReopenReview,approved:bool)->Result<VerificationJob<(crate::research_verification::VerificationSummary,String)>>{
        ensure!(approved,"explicit verification approval required");
        self.enqueue_verification(id,move|lease,launch,_,_|{
            let mut result=review.approve(lease,launch,approved)?;
            Ok((result.public_summary(lease,launch)?,result.receipt_sha256().to_owned()))
        })
    }
    /// Explicit native UI selection on the exact current session. The
    /// provider's current advertised list, not a saved profile or guessed
    /// model name, is the sole value authority. No request is queued during a
    /// prompt, another config/quota operation, verification or closing.
    pub fn set_config_option(&self,id:&str,expected_config_revision:u64,option_id:&str,value:ConfigValue)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&!entry.worker.is_finished(),"conversation is not idle and ready");
        #[cfg(target_os="linux")] ensure!(s.verification_job.is_none(),"verification in progress");
        ensure!(s.status.config_revision==expected_config_revision&&expected_config_revision>0&&expected_config_revision<u64::MAX,"stale session configuration");
        let option=s.status.negotiated.as_ref().context("session capabilities unavailable")?.options.iter()
            .find(|o|o.id==option_id).context("config option not advertised")?;
        ensure!(option.research_control_allowed(),"Config option is not an allowed research control");
        ensure!(option.values.iter().any(|(v,_)|v==&value),"config value not advertised");
        if option.current==value{return Ok(());}
        let legacy=option.legacy;
        let (kind,value)=match value{
            ConfigValue::Select(s)=>(None,serde_json::json!(s)),
            ConfigValue::Boolean(b)=>(Some("boolean".into()),serde_json::json!(b)),
        };
        let choice=AcpConfigChoice{config_id:option_id.to_owned(),kind,value};
        s.status.config_pending=true;s.status.runtime_error=None;s.runtime_changed();
        if entry.tx.try_send(Command::SetConfig{expected_revision:expected_config_revision,choice,legacy}).is_err(){
            s.status.config_pending=false;s.runtime_changed();anyhow::bail!("conversation worker unavailable");
        }
        Ok(())
    }
    /// Account quotas are available only if the current provider explicitly
    /// negotiated the supported capability. Never poll or infer from tokens.
    pub fn refresh_account_quota(&self,id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&!entry.worker.is_finished(),"conversation is not idle and ready");
        #[cfg(target_os="linux")] ensure!(s.verification_job.is_none(),"verification in progress");
        ensure!(s.status.supports_account_quota,"provider account quota not advertised");
        s.status.quota_pending=true;s.status.runtime_error=None;s.runtime_changed();
        if entry.tx.try_send(Command::RefreshQuota).is_err(){
            s.status.quota_pending=false;s.runtime_changed();anyhow::bail!("conversation worker unavailable");
        }
        // No previous account snapshot is presented as the result of the
        // accepted refresh, even before the worker starts its request.
        Arc::make_mut(&mut s.status.usage).account_quota=None;
        Ok(())
    }
    /// Configure a private device-local queue for this exact attached
    /// conversation. Opening a previous generation preserves pending work
    /// as retained and claims as uncertain; never silently redispatches.
    pub fn configure_queue(&self,id:&str,root:&Path,scope:QueueScope)->Result<()>{
        scope.validate()?;
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(matches!(s.status.phase,SessionPhase::Ready|SessionPhase::Running),"session not attached");
        if let Some(t)=&s.transcript_scope{ensure!(t.task_attempt_id.is_none(),"A scheduler task requires its own reviewed attempt; ordinary conversation queue unavailable");ensure!(t.project_id==scope.project_id&&t.project_revision==scope.project_revision&&t.task_id==scope.task_id,"Queue and conversation project scopes differ");}
        let owner=s.queue_owner(scope)?;
        if let Some(q)=&s.queue{ensure!(q.current_owner(&owner),"queue authority changed");return Ok(());}
        s.queue=Some(QueueStore::open(root,owner)?);s.runtime_changed();Ok(())
    }
    pub fn queue_status(&self,id:&str)->Option<QueueSnapshot>{self.entries.get(id).and_then(|e|e.shared.lock().ok()?.queue.as_ref().map(QueueStore::snapshot))}
    pub fn attachment_capabilities(&self,id:&str)->Option<PromptCapabilities>{
        self.status(id)?.negotiated.map(|c|c.prompt_capabilities)
    }
    pub fn enqueue_after(&self,id:&str,expected_active_turn:u64,prompt:String,display:String,approved:bool)->Result<QueueEntry>{
        self.enqueue_with_attachments(id,expected_active_turn,prompt,display,vec![],approved)
    }
    pub fn enqueue_with_attachments(&self,id:&str,expected_active_turn:u64,prompt:String,display:String,attachments:Vec<PromptAttachment>,approved:bool)->Result<QueueEntry>{
        ensure!(approved,"explicit queue approval required");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(expected_active_turn)&&!s.cancel_requested,"active queue boundary changed");
        let scope=s.queue.as_ref().context("queue not configured")?.scope().clone();let owner=s.queue_owner(scope)?;
        if !attachments.is_empty(){prompt_content::blocks(&prompt,&attachments,s.status.negotiated.as_ref().context("Session capabilities unavailable")?.prompt_capabilities)?;}
        let project=s.transcript_scope.as_ref().and_then(|p|p.project_id.as_deref()).and_then(|id|uuid::Uuid::parse_str(id).ok());
        let prompt=s.result_guard.project_prompt_for_scope(&prompt,project)?;
        let display=s.result_guard.project_prompt_for_scope(&display,project)?;
        s.result_guard.check_json(&serde_json::to_value(&attachments)?)?;
        let result=s.queue.as_mut().unwrap().enqueue_with_attachments(owner,expected_active_turn,prompt,display,attachments);
        s.runtime_changed();result
    }
    pub fn remove_queued(&self,id:&str,entry_id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        let result=s.queue.as_mut().context("queue not configured")?.remove(entry_id);s.runtime_changed();result
    }
    pub fn pause_queue(&self,id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        let result=s.queue.as_mut().context("queue not configured")?.pause("Owner paused queued work");s.runtime_changed();result
    }
    pub fn queue_resume_readiness(&self,id:&str)->QueueResumeReadiness{
        self.entries.get(id).filter(|e|!e.worker.is_finished()).and_then(|e|e.shared.lock().ok()).map_or(QueueResumeReadiness::Unavailable,|s|s.queue_resume_boundary().0)
    }
    pub fn resume_queue(&self,id:&str,approved:bool)->Result<()>{
        ensure!(approved,"explicit queue resume required");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(!entry.worker.is_finished(),"queue worker unavailable");
        let (readiness,boundary)=s.queue_resume_boundary();
        ensure!(readiness!=QueueResumeReadiness::NeedsNewCompletedTurn,"Previous attempt did not complete. Send a new reviewed message, then resume the queue after it completes.");
        let boundary=boundary.context("Queue cannot resume: authority, configuration, or active work changed")?;
        let scope=s.queue.as_ref().context("queue not configured")?.scope().clone();let owner=s.queue_owner(scope)?;
        let result=s.queue.as_mut().unwrap().resume(&owner,boundary);s.runtime_changed();result
    }
    /// Called only after the presentation has integrated this exact terminal
    /// turn. This is an acknowledgement, not a new permission. No next-round
    /// injection is inferred from ACP streaming, since none was negotiated.
    pub fn can_dispatch_after(&self,id:&str,turn:u64)->bool{
        self.entries.get(id).and_then(|e|e.shared.lock().ok()).is_some_and(|s|s.runtime_idle()&&!s.cancel_requested&&s.logical.can_advance(turn)&&s.status.completed_turn==Some(turn)&&s.last_turn.as_ref().is_some_and(|t|t.turn==turn&&t.result.stop_reason=="end_turn"))
    }
    pub fn dispatch_queued_after(&self,id:&str,completed_turn:u64,scope:&QueueScope)->Result<Option<QueueDispatch>>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        if !s.logical.can_advance(completed_turn)||!s.runtime_idle()||s.cancel_requested||s.status.completed_turn!=Some(completed_turn)||s.last_turn.as_ref().is_none_or(|t|t.turn!=completed_turn||t.result.stop_reason!="end_turn"){return Ok(None);}
        #[cfg(target_os="linux")] if s.verification_job.is_some(){return Ok(None);}
        let owner=s.queue_owner(scope.clone())?;
        if s.queue.as_ref().is_none_or(|q|!q.has_pending()){return Ok(None);}
        if s.queue.as_ref().is_some_and(|q|!q.current_owner(&owner)){s.queue_pause("Reviewed queue authority changed");return Ok(None);}
        ensure!(s.fallback_prompt.is_none(),"queued turn cannot widen compatibility instructions");
        let turn=s.next_turn;ensure!(turn<u64::MAX&&turn>completed_turn,"queue turn limit");
        let claim=s.queue.as_mut().unwrap().claim_with_attachments(&owner,completed_turn,turn);s.runtime_changed();
        let Some((dispatch,prompt,attachments))=claim?else{return Ok(None);};
        if let Err(e)=Self::send_locked(entry,&mut s,prompt,dispatch.display.clone(),attachments,Some(dispatch.entry_id.clone()),None,true){
            s.queue_finish(turn,QueueEntryState::Stopped{turn},false);return Err(e);
        }
        Ok(Some(dispatch))
    }
    /// Send reviewed user text. A normal explicit send is never allowed to
    /// jump ahead of an unpaused completion queue.
    pub fn send(&self,id:&str,text:String,explicit_send_approved:bool)->Result<u64>{
        self.send_visible(id,text.clone(),text,explicit_send_approved)
    }
    /// Non-mutating preflight for a plain tool-free owner's exact text. The
    /// same projection, ACP content binding and host budget policy are run
    /// again at actual send admission. No turn, journal or provider call.
    pub fn preflight_plain_text_budget(&self,id:&str,text:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("conversation state unavailable"))?;
        ensure!(s.runtime_idle()&&s.transcript_scope.is_none()&&s.environment.is_none()&&s.queue.is_none()
            &&s.fallback_prompt.is_none()&&!s.compacted_pending,"Plain text budget preflight requires an idle unbound owner actor");
        let projected=s.result_guard.project_prompt_for_scope(text,None)?;
        ensure!(projected==text,"Reviewed plain text changed under disclosure policy");
        let caps=s.status.negotiated.as_ref().context("Session capabilities unavailable")?.prompt_capabilities;
        let bound=prompt_content::scoped_binding(&projected,&[],caps,None)?;
        s.result_guard.check_bytes(bound.as_bytes())?;
        let reported=s.status.usage.context.as_ref().map(|v|(v.used,v.size));
        s.status.host_context_budget.admit(reported,bound.len())
    }
    /// Capture owner-facing text without persisting compatibility envelopes or
    /// internal XML result payloads. Wire content still requires approval.
    pub fn send_visible(&self,id:&str,text:String,visible:String,explicit_send_approved:bool)->Result<u64>{
        self.send_with_attachments(id,text,visible,vec![],explicit_send_approved)
    }
    pub fn send_with_attachments(&self,id:&str,text:String,visible:String,attachments:Vec<PromptAttachment>,explicit_send_approved:bool)->Result<u64>{
        ensure!(explicit_send_approved&&(!text.trim().is_empty()||!attachments.is_empty())&&text.len()<=MAX_PROMPT&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT,"explicit bounded turn approval required");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.queue.as_ref().is_none_or(QueueStore::permits_manual),"queued research work is waiting; pause the queue before sending another prompt");
        Self::send_locked(entry,&mut s,text,visible,attachments,None,None,true)
    }
    /// A separate opaque native/claimed XML invocation supplies the effect
    /// proof. This host observation only checks its physical actor/turn scope.
    pub fn task_signal_origin_matches(&self,id:&str,epoch:&str,scope:&TranscriptScope,turn:u64,xml:bool)->bool{
        self.entries.get(id).is_some_and(|entry|entry.shared.lock().is_ok_and(|s|
            scope.project_id.is_some()&&scope.project_revision.is_some()&&scope.task_id.is_some()&&scope.task_attempt_id.as_deref()==Some(id)
            &&s.transcript_scope.as_ref()==Some(scope)&&s.status.session_epoch==epoch&&turn>0
            &&if xml{s.status.phase==SessionPhase::Ready&&s.status.completed_turn==Some(turn)}
              else{s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn)}))
    }
    /// Host-only exact first-turn scheduler actor fence. The journal owner
    /// checks its durable attempt independently. This is never a tool grant.
    pub fn task_handoff_ready(&self,id:&str,epoch:&str,scope:&TranscriptScope)->bool{
        self.entries.get(id).is_some_and(|entry|entry.shared.lock().is_ok_and(|s|
            scope.project_id.is_some()&&scope.project_revision.is_some()&&scope.task_id.is_some()&&scope.task_attempt_id.as_deref()==Some(id)
            &&s.transcript_scope.as_ref()==Some(scope)&&s.status.session_epoch==epoch
            &&s.runtime_idle()&&s.next_turn==1&&s.status.started_turn_count==Some(0)&&s.queue.is_none()))
    }
    /// Only the scheduler owner may call after consuming the durable claim.
    /// Atomically recheck the exact actor under the same lock as send admission.
    pub fn send_task_handoff_visible(&self,id:&str,epoch:&str,scope:&TranscriptScope,text:String,visible:String)->Result<u64>{
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT,"Invalid reviewed handoff prompt");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(scope.project_id.is_some()&&scope.project_revision.is_some()&&scope.task_id.is_some()&&scope.task_attempt_id.as_deref()==Some(id)
            &&s.transcript_scope.as_ref()==Some(scope)&&s.status.session_epoch==epoch
            &&s.runtime_idle()&&s.next_turn==1&&s.status.started_turn_count==Some(0)&&s.queue.is_none(),"Stale handoff actor");
        // Unlike ordinary pasted input, the approved immutable handoff must
        // not silently change its data after review.
        s.result_guard.check_bytes(text.as_bytes())?;
        Self::send_locked(entry,&mut s,text,visible,vec![],None,None,true)
    }
    /// Exact host admission watermark. A fast peer may have already returned;
    /// this does not assert delivery or successful completion.
    pub fn task_handoff_admitted(&self,id:&str,epoch:&str,scope:&TranscriptScope,turn:u64)->bool{
        self.entries.get(id).is_some_and(|entry|entry.shared.lock().is_ok_and(|s|
            turn==1&&scope.task_attempt_id.as_deref()==Some(id)&&s.transcript_scope.as_ref()==Some(scope)
            &&s.status.session_epoch==epoch&&s.next_turn==2&&s.status.started_turn_count==Some(1)))
    }
    /// A local archive label, never a tool grant. Explicitly frozen before
    /// the first send; no retroactive reclassification of old turns.
    pub fn bind_transcript_scope(&self,id:&str,scope:&TranscriptScope)->Result<()>{
        scope.validate()?;
        ensure!(scope.task_attempt_id.as_deref().is_none_or(|v|v==id),"task run does not match session");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.logical.permits_research_scope(scope),"Independent chat cannot bind a research transcript");
        if s.transcript_scope.as_ref()==Some(scope){return Ok(())}
        ensure!(!s.transcript_scope_frozen&&s.transcript_scope.as_ref().is_none_or(|p|p.project_id==scope.project_id&&p.project_revision==scope.project_revision&&p.task_id.is_none())&&matches!(s.status.phase,SessionPhase::Opening|SessionPhase::Ready),"transcript scope already bound");
        s.transcript_scope=Some(scope.clone());Ok(())
    }
    /// Freeze one host projection to an already bound actor. Never carry the binding
    /// to a second actor, a different project revision, or a saved transcript.
    pub fn bind_turn_environment(&self,id:&str,epoch:&str,scope:&TranscriptScope,environment:Arc<dyn TurnEnvironment>)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(scope.project_id.is_some() && s.transcript_scope.as_ref()==Some(scope) && s.status.session_epoch==epoch
            && s.environment.is_none() && !s.transcript_scope_frozen && matches!(s.status.phase,SessionPhase::Opening|SessionPhase::Ready),
            "stale turn environment");
        s.environment=Some(environment);Ok(())
    }
    /// Host-only reviewed evidence admission; an ordinary prompt may mask
    /// credentials, but a selected exact source cannot silently change.
    /// This is not a permission grant or a model wire method.
    pub fn send_exact_task_visible(&self,id:&str,epoch:&str,scope:&TranscriptScope,text:String,visible:String)->Result<u64>{
        self.send_exact_task_visible_inner(id,epoch,scope,text,visible,None)
    }
    /// Only the launch-bound, tool-free exact research task can use the
    /// staged evidence guard. This cannot enable a fresh turn in any other
    /// conversation, nor expand permissions/attachment/queue/compact scope.
    pub fn send_exact_task_visible_guarded(&self,id:&str,epoch:&str,scope:&TranscriptScope,text:String,visible:String,release:ReviewedTaskEvidenceGuard)->Result<u64>{
        self.send_exact_task_visible_inner(id,epoch,scope,text,visible,Some(release))
    }
    fn send_exact_task_visible_inner(&self,id:&str,epoch:&str,scope:&TranscriptScope,text:String,visible:String,release:Option<ReviewedTaskEvidenceGuard>)->Result<u64>{
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT,"Invalid reviewed evidence prompt");
        let entry=self.entries.get(id).context("unknown conversation")?;
        let guarded=release.is_some();
        let exact=|s:&State|scope.project_id.is_some()&&scope.project_revision.is_some()&&scope.task_id.is_some()
            &&scope.task_attempt_id.as_deref()==Some(id)&&s.transcript_scope.as_ref()==Some(scope)
            &&s.status.session_epoch==epoch&&s.runtime_idle()&&s.queue.is_none()&&!s.compacted_pending
            &&(!guarded||s.logical.reviewed_tool_free_task(scope));
        if let Some(g)=&release{
            // Identity first, then release the State lock before checking
            // any reviewed path/manifest data. Recheck identity under lock
            // before one exact admission; the worker checks again later.
            {let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Evidence actor unavailable"))?;
                ensure!(exact(&s),"Reviewed evidence actor changed");}
            ensure!((g.before_journal)(),"Reviewed evidence disclosure unavailable");
        }
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Evidence actor unavailable"))?;
        ensure!(exact(&s),"Reviewed evidence actor changed");
        Self::send_locked_reviewed(entry,&mut s,text,visible,vec![],None,None,true,true,release.map(TurnRelease::ExactTaskEvidence))
    }
    /// Exact owner-reviewed turn of a new tool-free retained-history reader.
    /// Its first turn sends the history; following turns retain the model/
    /// configuration fence. Ordinary chats/tasks cannot claim this path.
    pub fn send_exact_reader_history_guarded(&self,id:&str,epoch:&str,text:String,visible:String,approved:bool,release:ReviewedReaderHistoryGuard)->Result<u64>{
        ensure!(approved&&!text.trim().is_empty()&&text.len()<=MAX_PROMPT&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT,"Explicit reader history approval required");
        let entry=self.entries.get(id).context("Unknown reader actor")?;
        let exact=|s:&State|s.reader_history_actor.as_deref()==Some(id)&&s.status.session_epoch==epoch&&s.next_turn==release.expected_turn
            &&s.status.completed_turn==release.expected_turn.checked_sub(1).filter(|n|*n>0)&&s.runtime_idle()&&s.transcript_scope.is_none()&&s.queue.is_none()
            &&s.environment.is_none()&&s.fallback_prompt.is_none()&&!s.compacted_pending&&release.config_current(s);
        {let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Reader actor unavailable"))?;ensure!(exact(&s),"Reader history actor or reviewed configuration changed");}
        ensure!((release.current)(),"Reviewed reader history unavailable");
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Reader actor unavailable"))?;
        ensure!(exact(&s),"Reader history actor changed");
        Self::send_locked_reviewed(entry,&mut s,text,visible,vec![],None,None,true,true,Some(TurnRelease::ReaderHistory(release)))
    }
    /// Exact guarded owner text for a privately held, tool-free quick
    /// actor. This is stricter than generic send: no task/queue/attachments,
    /// environment or compaction can be admitted here. No new launch/grant.
    /// The caller has already projected the user text and may persist it
    /// only after exact admission. Any re-projection difference denies.
    pub fn send_exact_quick_owner_text(&self,id:&str,epoch:&str,text:String,approved:bool)->Result<u64>{
        ensure!(approved&&!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Explicit bounded Quick Assistant send approval required");
        let entry=self.entries.get(id).context("Unknown Quick Assistant actor")?;
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Quick Assistant actor unavailable"))?;
        ensure!(!entry.worker.is_finished()&&s.quick_assistant_actor.as_deref()==Some(id)&&s.status.local_id==id&&s.status.session_epoch==epoch&&s.runtime_idle()
            &&s.transcript_scope.is_none()&&s.queue.is_none()&&s.environment.is_none()
            &&s.reader_history_actor.is_none()&&!s.logical.enabled()&&!s.compacted_pending&&s.compacted_context.is_none(),
            "Quick Assistant exact actor changed");
        Self::send_locked_reviewed(entry,&mut s,text.clone(),text,vec![],None,None,true,true,None)
    }
    /// No source I/O or authority here: the actual owner can prepare a
    /// material review only while the exact marked actor has no fallback
    /// envelope. An ordinary first text turn can consume the fixed setup.
    pub fn quick_material_review_ready(&self,id:&str,status:&SessionStatus)->bool{
        let Ok(proof)=ReviewedQuickMaterialGuard::new(status,Arc::new(||false))else{return false;};
        self.entries.get(id).is_some_and(|entry|!entry.worker.is_finished()&&entry.shared.lock().is_ok_and(|s|proof.idle_current(&s)))
    }
    /// The owned material review must already have been consumed. Only the
    /// marked Quick actor admits this distinct bounded wire/visible pair.
    pub fn send_exact_quick_material_guarded(&self,id:&str,text:String,visible:String,approved:bool,release:ReviewedQuickMaterialGuard)->Result<u64>{
        ensure!(approved&&release.id==id&&!text.trim().is_empty()&&text.len()<=MAX_PROMPT&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT,
            "Explicit Quick material review required");
        let entry=self.entries.get(id).context("Unknown Quick Assistant actor")?;
        {let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Quick Assistant actor unavailable"))?;
            ensure!(!entry.worker.is_finished()&&release.idle_current(&s),"Reviewed Quick material actor changed");}
        ensure!((release.current)(),"Reviewed Quick material unavailable");
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Quick Assistant actor unavailable"))?;
        ensure!(!entry.worker.is_finished()&&release.idle_current(&s),"Reviewed Quick material actor changed");
        Self::send_locked_reviewed(entry,&mut s,text,visible,vec![],None,None,true,true,Some(TurnRelease::QuickMaterial(release)))
    }
    fn send_locked(entry:&Entry,s:&mut State,text:String,visible:String,attachments:Vec<PromptAttachment>,queue_claim:Option<String>,continuation:Option<u64>,fresh:bool)->Result<u64>{
        Self::send_locked_reviewed(entry,s,text,visible,attachments,queue_claim,continuation,fresh,false,None)
    }
    fn send_locked_reviewed(entry:&Entry,s:&mut State,text:String,visible:String,attachments:Vec<PromptAttachment>,queue_claim:Option<String>,continuation:Option<u64>,fresh:bool,exact:bool,release:Option<TurnRelease>)->Result<u64>{
        if s.reader_history_actor.is_some(){ensure!(matches!(&release,Some(TurnRelease::ReaderHistory(_))),"Retained-history reader prompt requires exact owner review");}
        #[cfg(any(test,feature="interactive-test-lane"))]
        let mut release=release;
        #[cfg(any(test,feature="interactive-test-lane"))]
        if s.logical.fixture_interactive()&&fresh&&s.status.started_turn_count.is_some_and(|n|n>0){
            ensure!(matches!(&release,Some(TurnRelease::InteractiveFixture(_))),"Later interactive fixture input needs its exact reserved intent");
        }
        if s.quick_assistant_actor.is_some(){ensure!(fresh&&exact&&continuation.is_none()&&attachments.is_empty()&&queue_claim.is_none()
            &&s.transcript_scope.is_none()&&s.queue.is_none()&&s.environment.is_none()&&!s.logical.enabled()&&!s.compacted_pending&&s.compacted_context.is_none()
            &&matches!(&release,None|Some(TurnRelease::QuickMaterial(_))),"Quick Assistant requires an explicit exact owner turn");}
        match &release{
            Some(TurnRelease::ReaderHistory(g))=>ensure!(g.config_current(s)&&s.reader_history_actor.is_some()&&s.next_turn==g.expected_turn
                &&s.status.completed_turn==g.expected_turn.checked_sub(1).filter(|n|*n>0)&&continuation.is_none()&&fresh&&exact
                &&attachments.is_empty()&&queue_claim.is_none()&&s.transcript_scope.is_none()&&s.queue.is_none()&&s.environment.is_none()
                &&s.fallback_prompt.is_none()&&!s.compacted_pending,"Reader history release requires exact fresh tool-free reader"),
            Some(TurnRelease::XmlRead(_))=>ensure!(continuation.is_some()&&!fresh&&!exact&&attachments.is_empty()&&queue_claim.is_none(),"Read result release guard requires an exact continuation"),
            Some(TurnRelease::ExactTaskEvidence(_))=>ensure!(continuation.is_none()&&fresh&&exact&&attachments.is_empty()&&queue_claim.is_none()&&s.queue.is_none()
                &&s.transcript_scope.as_ref().is_some_and(|scope|s.logical.reviewed_tool_free_task(scope))&&!s.compacted_pending,"Evidence release guard requires exact reviewed tool-free research task"),
            Some(TurnRelease::QuickMaterial(g))=>ensure!(g.idle_current(s)&&continuation.is_none()&&fresh&&exact&&attachments.is_empty()&&queue_claim.is_none(),"Quick material release requires exact fresh owner actor"),
            #[cfg(any(test,feature="interactive-test-lane"))]
            Some(TurnRelease::InteractiveFixture(r))=>ensure!(continuation.is_none()&&fresh&&exact
                &&attachments.is_empty()&&queue_claim.is_none()&&r.ready.matches(s)
                &&s.logical.fixture_reserved(&r.request,&r.logical_id)&&!s.compacted_pending&&s.fallback_prompt.is_none(),
                "Stale exact interactive fixture input"),
            None=>{},
        }
        ensure!(s.runtime_idle(),"conversation is not idle and ready");
        let project=s.transcript_scope.as_ref().and_then(|p|p.project_id.as_deref()).and_then(|id|uuid::Uuid::parse_str(id).ok());
        let (text,visible)=if fresh{
            let t=s.result_guard.project_prompt_for_scope(&text,project)?;let v=s.result_guard.project_prompt_for_scope(&visible,project)?;
            ensure!(!exact||(t==text&&v==visible),"Reviewed evidence changed under disclosure policy");
            (t,v)
        }else{
            s.result_guard.check_bytes(text.as_bytes())?;s.result_guard.check_bytes(visible.as_bytes())?;(text,visible)
        };
        let use_compacted=s.compacted_pending;
        let compacted_wire=if use_compacted{
            ensure!(fresh&&queue_claim.is_none()&&continuation.is_none()&&s.next_turn==1,"Compacted context requires an explicit new owner message");
            let prior=s.compacted_context.as_ref().context("Reviewed compacted context missing")?;
            s.result_guard.check_bytes(prior.as_bytes())?;
            let wire=serde_json::to_string(&serde_json::json!({"reviewed_historical_context":prior,"explicit_user_request":text}))?;
            ensure!(wire.len()<=MAX_PROMPT,"Compacted context plus new request exceeds ACP limit");Some(wire)
        }else{None};
        s.result_guard.check_json(&serde_json::to_value(&attachments)?)?;
        #[cfg(target_os="linux")] ensure!(s.verification_job.is_none(),"verification in progress");
        let turn=s.next_turn;ensure!(turn<u64::MAX,"conversation turn limit");
        #[cfg(any(test,feature="interactive-test-lane"))]
        let delivery=if let Some(TurnRelease::InteractiveFixture(r))=&mut release{
            r.environment.take() // exact already prepared host observation
        }else if fresh{s.environment.as_ref().map(|e|e.prepare(&s.status.usage)).transpose()?}else{None};
        #[cfg(not(any(test,feature="interactive-test-lane")))]
        let delivery = if fresh { s.environment.as_ref().map(|e|e.prepare(&s.status.usage)).transpose()? }else{None};
        let environment_data=delivery.as_ref().filter(|d|!d.data.is_empty()).map(|d|d.data.as_str());
        let wire=s.fallback_prompt.as_deref().map(|p|fallback_wire(p,compacted_wire.as_deref().unwrap_or(&text))).transpose()?.or(compacted_wire);
        let caps=s.status.negotiated.as_ref().context("Session capabilities unavailable")?.prompt_capabilities;
        ensure!(continuation.is_none()||attachments.is_empty(),"Tool continuation cannot inject attachments");
        let bound=prompt_content::scoped_binding(wire.as_deref().unwrap_or(&text),&attachments,caps,environment_data)?;
        s.result_guard.check_bytes(bound.as_bytes())?;
        let reported=s.status.usage.context.as_ref().map(|v|(v.used,v.size));
        s.status.host_context_budget.admit(reported,bound.len())?;
        #[cfg(any(test,feature="interactive-test-lane"))]
        if let Some(TurnRelease::InteractiveFixture(r))=release.as_ref(){
            ensure!(r.bound==bound,"Prepared interactive fixture wire or environment changed");
            s.logical.consume_fixture(&r.request,&r.logical_id)?;
        }
        let (status,scope)=(s.status.clone(),s.transcript_scope.clone());
        s.logical.begin(&status,&scope,turn,&bound,queue_claim.as_deref(),continuation)?;
        s.transcript_scope_frozen=true;s.status.transcript_persist_failed=false;s.next_turn+=1;s.cancel_requested=false;s.status.phase=SessionPhase::Running;s.status.active_turn=Some(turn);
        s.status.turn_statistics=None;
        s.status.cumulative_tool_calls=s.completed_tool_calls;
        {let usage=Arc::make_mut(&mut s.status.usage);usage.model_call=None;usage.turn=None;}
        s.status.runtime_error=None;s.runtime_changed();
        if entry.tx.try_send(Command::Turn{environment:delivery,turn,text,visible,wire,attachments,queue_claim,release}).is_err(){s.logical.session_ended();s.publish_logical();s.status.phase=SessionPhase::Failed;s.status.active_turn=None;anyhow::bail!("conversation worker unavailable");}
        // Only admitted, actual worker turns increment this count. Queue
        // staging, config refusal and idle provider/tool events never do.
        s.status.started_turn_count=s.status.started_turn_count.and_then(|n|n.checked_add(1));
        s.runtime_changed();
        if use_compacted{s.compacted_pending=false;}
        s.fallback_prompt=None;Ok(turn)
    }
    pub fn cancel(&self,id:&str,turn:u64)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn),"stale cancellation");
        let handle=s.cancel.as_ref().context("cancel unavailable")?.clone();
        s.cancel_requested=true;handle.cancel();s.logical.stop();s.queue_pause("Active turn cancelled; queue paused");
        s.runtime_changed();Ok(())
    }
    pub fn close(&self,id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        if matches!(s.status.phase,SessionPhase::Closed|SessionPhase::Failed){return Ok(())}
        #[cfg(target_os="linux")] if let Some(job)=&s.verification_job{job.cancel();}
        s.cancel_requested=true;if let Some(handle)=&s.cancel{handle.cancel();}s.logical.stop();s.publish_logical();s.queue_pause("Session closing; queue paused");s.status.phase=SessionPhase::Closing;
        let _=entry.tx.try_send(Command::Close);Ok(())
    }
    /// Host-only actual worker ownership, independent of mutable/poisoned
    /// session projection. Used by the sole scheduler lock's background
    /// reaper. A returned worker is still counted until joined/forgotten.
    pub fn owned_worker_count(&self)->usize{self.entries.len()}
    pub fn owned_worker_present(&self,id:&str)->bool{self.entries.contains_key(id)}
    /// Observe physical thread return independently of a possibly poisoned
    /// projection. The caller still has to join it and retain final history.
    pub fn owned_worker_returned(&self,id:&str)->bool{
        self.entries.get(id).is_some_and(|e|e.worker.is_finished())
    }
    pub fn observe_returned_owned_worker(&self,id:&str)->Result<ReturnedOwnedWorkerObservation>{
        let entry=self.entries.get(id).context("unknown returned conversation")?;
        ensure!(entry.worker.is_finished(),"Owned conversation worker still active");
        let mut state=entry.shared.lock().map_err(|_|anyhow::anyhow!("Returned conversation observation unavailable"))?;
        let status=state.status.clone();let last_turn=state.last_turn.clone();
        state.update_bytes=0;let updates=state.updates.drain(..).collect();
        Ok(ReturnedOwnedWorkerObservation{status,updates,last_turn})
    }
    /// Exact current provider cancellation capability, not a promise that
    /// the same session will be reusable after cancellation.
    pub fn can_cancel_owned_turn(&self,id:&str,epoch:&str,turn:u64)->bool{
        self.entries.get(id).is_some_and(|entry|!entry.worker.is_finished()&&entry.shared.try_lock().ok().is_some_and(|s|
            s.status.local_id==id&&s.status.session_epoch==epoch&&s.status.phase==SessionPhase::Running
            &&s.status.active_turn==Some(turn)&&s.cancel.is_some()&&!s.cancel_requested))
    }
    pub fn cancel_owned_turn_exact(&self,id:&str,epoch:&str,turn:u64)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Conversation cancellation unavailable"))?;
        ensure!(!entry.worker.is_finished()&&s.status.local_id==id&&s.status.session_epoch==epoch
            &&s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn)&&!s.cancel_requested,"Stale owned cancellation");
        let handle=s.cancel.as_ref().context("Cancel unavailable")?.clone();
        s.cancel_requested=true;handle.cancel();s.logical.stop();s.queue_pause("Active turn cancelled; queue paused");
        s.runtime_changed();Ok(())
    }
    pub fn try_observed_status(&self,id:&str)->Option<SessionStatus>{
        self.entries.get(id)?.shared.try_lock().ok().map(|s|s.status.clone())
    }
    /// Best effort normal cancellation, then direct cancellation/mailbox
    /// close even if an observer panicked while holding the status lock.
    /// Does not assert completion or remove any running worker.
    pub fn request_owned_workers_close(&self){
        for id in self.entries.keys(){let _=self.request_owned_worker_close(id);}
    }
    pub fn request_owned_worker_close(&self,id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;
            if entry.worker.is_finished(){return Ok(())}
            // Never wait for a poisoned or occupied projection lock in the
            // UI close tick. The mailbox signal is attempted regardless;
            // a subsequent reap tick also reattempts direct cancellation.
            let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
                match entry.shared.try_lock(){
                    Ok(mut s)=>{
                        s.cancel_requested=true;
                        if let Some(handle)=&s.cancel{handle.cancel();}
                        #[cfg(target_os="linux")] if let Some(job)=&s.verification_job{job.cancel();}
                        if !matches!(s.status.phase,SessionPhase::Closed|SessionPhase::Failed){
                            s.logical.stop();s.publish_logical();s.queue_pause("Session closing; queue paused");s.status.phase=SessionPhase::Closing;
                        }
                    },
                    Err(std::sync::TryLockError::Poisoned(poisoned))=>{
                        let mut s=poisoned.into_inner();s.cancel_requested=true;
                        if let Some(handle)=&s.cancel{handle.cancel();}
                        #[cfg(target_os="linux")] if let Some(job)=&s.verification_job{job.cancel();}
                    },
                    Err(std::sync::TryLockError::WouldBlock)=>{},
                }
            }));
            let _=entry.tx.try_send(Command::Close);
        Ok(())
    }
    /// Join only already returned actual owned worker handles, without
    /// consulting their status lock or fabricating terminal receipts. Callers
    /// must keep their project/sole scheduler lease until count reaches zero.
    pub fn reap_returned_owned_workers(&mut self)->usize{
        let returned=self.entries.iter().filter(|(_,e)|e.worker.is_finished()).map(|(id,_)|id.clone()).collect::<Vec<_>>();
        let count=returned.len();
        for id in returned{if let Some(e)=self.entries.remove(&id){let _=e.worker.join();}}
        count
    }
    /// Only remove a returned worker, never join a running child on UI thread.
    pub fn forget_closed(&mut self,id:&str)->Result<()>{
        let e=self.entries.get(id).context("unknown conversation")?;ensure!(e.worker.is_finished(),"conversation worker still active");
        let e=self.entries.remove(id).unwrap();let _=e.worker.join();Ok(())
    }
    /// Cheap UI projection; actual preparation freezes and validates the
    /// durable rows again. Restrict native entry to an ordinary coordinator
    /// session, not a test or an independently owned child attempt.
    /// Fresh model/config projection for explicit native continuation review.
    /// Do not try to send legacy synthetic selectors or disabled controls.
    pub fn compaction_choices(&self,local:&str)->Result<Vec<AcpConfigChoice>>{
        let s=self.status(local).context("Unknown source actor")?;
        let caps=s.negotiated.context("Source capabilities unavailable")?;
        ensure!(compaction_model(&caps).is_some(),"Source model identity unavailable");
        Ok(caps.options.iter().filter(|o|o.legacy.is_none()&&o.research_control_allowed())
            .map(|o|crate::agent_profiles::ProfileChoice{id:o.id.clone(),value:o.current.clone()}.acp()).collect())
    }
    /// Observation only. Independent compaction is not yet enabled; this
    /// proof cannot stage a session, send a prompt, or grant a tool. Require
    /// an actual idle launch-bound independent actor and exact committed
    /// archive cursor. Do not confuse an XML intermediate physical Ready
    /// state or a generic empty transcript scope with an independent chat.
    pub fn independent_compaction_source(&self,chat:&str,epoch:&str)->Result<IndependentCompactionSource>{
        ensure!(uuid::Uuid::parse_str(chat).is_ok_and(|id|id.get_version_num()==4&&id.to_string()==chat),"Invalid independent chat identity");
        let e=self.entries.get(chat).context("Unknown independent actor")?;
        let observe=||->Result<(IndependentCompactionSource,crate::acp::OwnedTurnGuard)>{
            ensure!(!e.worker.is_finished(),"Independent worker unavailable");
            let s=e.shared.try_lock().map_err(|_|anyhow::anyhow!("Independent actor busy"))?;
            let through=s.status.completed_turn.context("Independent source has no completed turn")?;
            ensure!(s.status.local_id==chat&&s.status.session_epoch==epoch&&s.runtime_idle()&&!s.cancel_requested
                &&s.logical.reviewed_independent_idle(chat)&&s.transcript_scope.as_ref()==Some(&TranscriptScope::default())
                &&through>=2&&through.checked_add(1)==Some(s.next_turn)&&s.status.binding.managed.is_none()
                &&!s.status.transcript_persist_failed&&!s.compacted_pending
                &&s.queue.as_ref().is_none_or(|q|q.snapshot().entries.is_empty()&&q.permits_manual())
                &&!e.worker.is_finished(),"Independent actor scope or idle cursor unavailable");
            #[cfg(target_os="linux")]
            ensure!(s.verification_job.is_none(),"Independent actor verification pending");
            let negotiated=s.status.negotiated.clone().context("Independent negotiated configuration unavailable")?;
            ensure!(compaction_model(&negotiated).is_some(),"Independent source model identity unavailable");
            let remote=s.status.remote_id.clone().filter(|id|!id.is_empty()).context("Independent actor not attached")?;
            let authority=s.logical.authority_guard().context("Independent launch authority unavailable")?;
            Ok((IndependentCompactionSource{local:chat.into(),epoch:epoch.into(),through,config_revision:s.status.config_revision,
                binding:s.status.binding.clone(),remote,negotiated},authority))
        };
        // The live workspace guard can inspect the catalog/filesystem. Never
        // invoke it while holding State or make this observation a new grant.
        let (first,authority)=observe()?;
        ensure!(authority(),"Independent launch authority revoked");
        let (now,current)=observe()?;
        ensure!(Arc::ptr_eq(&authority,&current)&&first==now,"Independent actor changed during observation");
        Ok(first)
    }
    pub fn ordinary_compaction_available(&self,local:&str)->bool{
        let Some(entry)=self.entries.get(local)else{return false;};
        let Ok(s)=entry.shared.lock()else{return false;};
        s.runtime_idle()&&!s.status.transcript_persist_failed
            &&s.status.completed_turn.is_some_and(|n|n>=2&&s.next_turn==n+1)
            &&s.transcript_scope.as_ref().is_some_and(|scope|scope.project_id.is_some()&&scope.task_id.is_none())
            &&s.queue.as_ref().is_none_or(QueueStore::permits_manual)
    }
    /// UI/RPC owner action: phase 1, freeze an exact idle task for a manual
    /// summary. Never called by a low-context notification or resource change.
    pub fn prepare_context_compaction(&self,local:&str,epoch:&str,keep_recent:usize)->Result<crate::context_compaction::ManualCompactionPlan>{
        let s=self.entries.get(local).context("Unknown session")?.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&s.status.session_epoch==epoch&&!s.status.transcript_persist_failed,"Stale or busy session");
        let n=s.status.completed_turn.context("No completed turn")?;
        ensure!(s.next_turn==n+1,"Uncommitted turn boundary");
        let cfg=s.status.config_revision;let scope=s.transcript_scope.clone().context("Research session required")?;let prior=s.compacted_context.clone();drop(s);
        let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
        let mut p=crate::context_compaction::ManualCompactionPlan::capture_with_prior(&store,local,epoch,&scope,n,keep_recent,prior)?;p.config_revision=cfg;Ok(p)
    }
    /// Summarization runs outside this actor. Before persisting its reviewed
    /// result compare the ORIGINAL epoch and cursor, under the admission lock.
    pub fn accept_context_compaction(&self,proposal:crate::context_compaction::SummaryProposal,reviewed_digest:&str,approved:bool)
        ->Result<crate::context_compaction::AcceptedCompaction>{
        let p=proposal.plan();let (local,epoch)=p.source_actor();
        let s=self.entries.get(local).context("Unknown source actor")?.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&s.status.session_epoch==epoch&&s.transcript_scope.as_ref()==Some(p.scope())
            &&s.status.config_revision==p.config_revision&&s.next_turn==p.through_turn()+1&&s.status.completed_turn==Some(p.through_turn())&&!s.status.transcript_persist_failed,
            "Source actor changed before summary approval");
        let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
        let mut accepted=proposal.accept(&store,reviewed_digest,approved)?;
        if let Some(view)=&s.lazy_view{accepted.bind_preload(view.make_preload()?);}
        Ok(accepted)
    }
    /// Build the exact private setup to display before confirmation. Restore
    /// the frequent schemas once here; do not mutate an approved prompt later.
    pub fn prepare_compacted_continuation_setup(&self,accepted:&crate::context_compaction::AcceptedCompaction,
        expected_receipt:&str,review:&AgentLaunchReview,mut setup:AcpSessionSetup)->Result<PreparedCompactionSetup>{
        ensure!(expected_receipt==accepted.receipt(),"Exact continuation receipt required");
        let p=accepted.plan();let (local,_)=p.source_actor();
        let source=self.entries.get(local).context("Unknown source actor")?;
        let (binding,caps,preload)={let s=source.shared.lock().unwrap();
            ensure!(!source.worker.is_finished()&&compaction_source_current(&s,p),"Source changed or has pending work");
            let caps=s.status.negotiated.clone().context("Source capabilities unavailable")?;
            ensure!(compaction_model(&caps).is_some(),"Source model identity not freshly reported; cannot verify continuation model");
            ensure!(s.status.binding==SessionBinding::from_review(review),"Continuation launch does not match original reviewed profile");
            (s.status.binding.clone(),caps,s.lazy_view.as_ref().map(|v|v.make_preload()).transpose()?)
        };
        ensure!(setup.project_launch.as_ref()==Some(p.scope())&&setup.task_attempt.is_none()&&setup.independent_workspace_id.is_none(),"Continuation scope differs from reviewed compaction");
        if setup.has_tool_catalog(){setup=setup.with_effective_tool_transport(review.effective_tool_transport()?)?;}
        if let Some(ticket)=preload{ensure!(setup.lazy_view().is_some(),"Missing continuation capability catalogue");setup.restore_preload(ticket)?;}
        let digest=setup.freeze_compaction_review(&self.result_guard)?;
        Ok(PreparedCompactionSetup{setup,receipt:expected_receipt.into(),source:p.clone(),source_binding:binding,source_caps:caps,digest,reviewed_launch:review.clone()})
    }
    /// Consume one reviewed preview. No rebuilding, second restoration or
    /// implicit update of the approved setup after the confirmation digest.
    pub fn stage_prepared_compacted_continuation(&self,accepted:&crate::context_compaction::AcceptedCompaction,
        expected_receipt:&str,prepared:PreparedCompactionSetup,reviewed_digest:&str,review:AgentLaunchReview,
        choices:Vec<AcpConfigChoice>,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)
        ->Result<CompactionContinuation>{
        ensure!(approved&&expected_receipt==accepted.receipt()&&prepared.receipt==expected_receipt
            &&prepared.digest==reviewed_digest,"Explicit exact continuation setup approval required");
        let p=accepted.plan();let (local,_)=p.source_actor();
        ensure!(prepared.source.source_actor()==p.source_actor()&&prepared.source.source_sha256()==p.source_sha256()
            &&prepared.source.scope()==p.scope()&&prepared.source.through_turn()==p.through_turn()
            &&prepared.source.config_revision==p.config_revision,"Continuation source preview changed");
        let source=self.entries.get(local).context("Unknown source actor")?;
        {let s=source.shared.lock().unwrap();
            ensure!(!source.worker.is_finished()&&compaction_source_current(&s,p)
                &&s.status.binding==prepared.source_binding&&s.status.binding==SessionBinding::from_review(&review)
                &&s.status.negotiated.as_ref()==Some(&prepared.source_caps),"Continuation source changed after preview");
        }
        // SessionBinding deliberately omits raw route and profile values.
        // That history identity alone cannot replace the exact approved
        // launch in a move-only continuation preview.
        let original=&prepared.reviewed_launch;
        ensure!(original.profile()==review.profile()&&original.program()==review.program()
            &&original.sha256()==review.sha256()&&original.cwd()==review.cwd()
            &&original.cwd_fingerprint()==review.cwd_fingerprint()&&original.auxiliary_hashes()==review.auxiliary_hashes()
            &&original.network_route()==review.network_route()
            &&(!prepared.setup.has_tool_catalog()||original.effective_tool_transport()?==review.effective_tool_transport()?),
            "Exact continuation launch or transport changed after preview");
        prepared.setup.check_compaction_review(reviewed_digest)?;
        let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
        let context=accepted.handoff_text(&store)?;
        ensure!(context.len()<=MAX_PROMPT,"Reviewed compaction context exceeds ACP limit");
        self.result_guard.check_bytes(context.as_bytes())?;
        let mut staged=Self::new();staged.set_result_guard(self.result_guard.clone())?;
        staged.open_new_with_setup(local.to_owned(),review,choices,prepared.setup,true,auth)?;
        Ok(CompactionContinuation{staged,source:p.clone(),receipt:expected_receipt.into(),source_binding:prepared.source_binding,source_caps:prepared.source_caps,context})
    }
    /// Legacy explicit caller for a text-only compaction setup. Dynamic
    /// capability continuation requires the move-only exact preview above.
    pub fn stage_compacted_continuation(&self,accepted:&crate::context_compaction::AcceptedCompaction,
        expected_receipt:&str,review:AgentLaunchReview,choices:Vec<AcpConfigChoice>,approved:bool,
        build:impl FnOnce()->Result<AcpSessionSetup>,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)
        ->Result<CompactionContinuation>{
        ensure!(approved&&expected_receipt==accepted.receipt(),"Explicit receipt-bound continuation approval required");
        let source=self.entries.get(accepted.plan().source_actor().0).context("Unknown source actor")?;
        ensure!(source.shared.lock().unwrap().lazy_view.is_none(),"Dynamic compaction requires exact setup preview");
        let setup=build()?;ensure!(setup.lazy_view().is_none()&&setup.native_loop_names().is_none()&&setup.xml_catalog.is_none(),"Tool-capable compaction requires exact setup preview");
        let prepared=self.prepare_compacted_continuation_setup(accepted,expected_receipt,&review,setup)?;
        let digest=prepared.digest().to_owned();
        self.stage_prepared_compacted_continuation(accepted,expected_receipt,prepared,&digest,review,choices,approved,auth)
    }
    /// Compare-and-set publication of the ready staged actor. A failed check
    /// drops the candidate; the old actor remains the active entry. The old
    /// turn archive and compact receipt are immutable. The first subsequently
    /// approved owner message carries the context once, as quoted data only.
    pub fn commit_compacted_continuation(&mut self,mut candidate:CompactionContinuation,
        expected_receipt:&str,target_epoch:&str,approved:bool)->Result<()> {
        ensure!(approved&&expected_receipt==candidate.receipt,"Explicit exact continuation approval required");
        let p=&candidate.source;let (local,epoch)=p.source_actor();let local=local.to_owned();
        let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
        let accepted=crate::context_compaction::AcceptedCompaction::reopen(&store,epoch,expected_receipt)?;
        ensure!(accepted.plan().source_sha256()==p.source_sha256()&&accepted.handoff_text(&store)?==candidate.context,"Compaction receipt changed before publication");
        self.result_guard.check_bytes(candidate.context.as_bytes())?;
        let source=self.entries.get(&local).context("Unknown source actor")?;
        let target=candidate.staged.entries.get(&local).context("Missing continuation actor")?;
        let mut old=source.shared.lock().unwrap();let mut new=target.shared.lock().unwrap();
        ensure!(!source.worker.is_finished()&&compaction_source_current(&old,p)&&old.status.binding==candidate.source_binding
            &&old.status.negotiated.as_ref()==Some(&candidate.source_caps),"Source changed before continuation publication");
        ensure!(!target.worker.is_finished()&&new.runtime_idle()&&new.logical.authorized()&&!new.cancel_requested
            &&new.status.session_epoch==target_epoch&&target_epoch!=epoch&&new.status.binding==candidate.source_binding
            &&new.transcript_scope.as_ref()==Some(p.scope())&&new.next_turn==1&&new.status.started_turn_count==Some(0)&&new.status.completed_turn.is_none()
            &&new.status.runtime_error.is_none()&&new.status.negotiated.as_ref().is_some_and(|c|same_compaction_selection(&candidate.source_caps,c)),
            "Continuation not ready or negotiated model/configuration differs");
        let reported=new.status.usage.context.as_ref().map(|v|(v.used,v.size));
        new.status.host_context_budget.admit(reported,candidate.context.len())?;
        // All fallible checks are complete. Fence old authority under the
        // admission lock before moving the map entry; never expose two active
        // coordinator entries. The closing worker can retire asynchronously.
        new.compacted_context=Some(std::mem::take(&mut candidate.context));new.compacted_pending=true;
        old.cancel_requested=true;old.logical.stop();old.publish_logical();old.queue_pause("Session compacted; queue paused");old.status.phase=SessionPhase::Closing;
        // No unresolved queue entries are allowed at this boundary. Release
        // the old epoch's file lock before the fresh actor opens its queue.
        drop(old.queue.take());
        if let Some(handle)=&old.cancel{handle.cancel();}let _=source.tx.try_send(Command::Close);
        drop(new);drop(old);
        let staged=candidate.staged.entries.remove(&local).expect("checked staged entry");
        let _retired=self.entries.insert(local,staged).expect("checked source entry");
        Ok(())
    }
    /// Owner explicitly selects a *fresh* replacement epoch, already opened by
    /// the normal research coordinator/attempt owner with fresh prompt and
    /// reviewed grants. Do not open a second coordinator or replay old tools.
    pub fn send_compacted_context(&self,accepted:&crate::context_compaction::AcceptedCompaction,target:&str,target_epoch:&str,approved:bool)->Result<u64>{
        ensure!(approved,"Explicit handoff approval required");
        let p=accepted.plan();let (source_local,source_epoch)=p.source_actor();
        let entry=self.entries.get(target).context("Unknown continuation actor")?;
        let mut s=entry.shared.lock().unwrap();let dst=s.transcript_scope.as_ref().context("Research session required")?;
        ensure!(s.runtime_idle()&&s.status.session_epoch==target_epoch&&source_epoch!=target_epoch
            &&s.next_turn==1&&s.status.started_turn_count==Some(0)&&s.status.completed_turn.is_none()
            &&dst.project_id==p.scope().project_id&&dst.project_revision==p.scope().project_revision
            &&(dst.task_id.is_some()||source_local==target)&&dst.task_id==p.scope().task_id&&s.queue.as_ref().is_none_or(QueueStore::permits_manual),
            "Handoff requires fresh epoch of the same research task and workspace generation");
        let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
        let text=accepted.handoff_text(&store)?;
        Self::send_locked(entry,&mut s,text.clone(),text,vec![],None,None,false)
    }
    /// Host-only exact project session observation; no remote ID, paths,
    /// tool grants or mutation. Main Coordinator is not a scheduler child.
    pub fn project_main_status(&self,id:&str,project:&str,generation:u64)->Option<SessionStatus>{
        let entry=self.entries.get(id)?;let s=entry.shared.lock().ok()?;
        let scope=s.transcript_scope.as_ref()?;
        if scope.project_id.as_deref()!=Some(project)||scope.project_revision!=Some(generation)
            ||scope.task_id.is_some()||scope.task_attempt_id.is_some(){return None}
        Some(s.status.clone())
    }
    /// Fast, nonblocking exact *logical idle* observation for a host journal
    /// fence. An XML provider can be physically Ready while a tool review,
    /// effect, or result disclosure still belongs to its unfinished input.
    /// Does not execute an authority callback (which may acquire the project
    /// lock). A caller must separately validate the existing live actor guard
    /// before entering its reviewed project transaction.
    pub fn project_main_ready_status(&self,id:&str,project:&str,generation:u64,epoch:&str)->Option<SessionStatus>{
        let entry=self.entries.get(id)?;if entry.worker.is_finished(){return None}
        let s=entry.shared.try_lock().ok()?;let scope=s.transcript_scope.as_ref()?;
        if scope.project_id.as_deref()!=Some(project)||scope.project_revision!=Some(generation)||scope.task_id.is_some()||scope.task_attempt_id.is_some()
            ||s.status.local_id!=id||s.status.session_epoch!=epoch||!s.runtime_idle()||!s.logical.permits_new_attempt()
            ||!s.queue.as_ref().is_none_or(QueueStore::permits_manual)||s.status.remote_id.as_ref().is_none_or(String::is_empty)||entry.worker.is_finished(){return None}
        #[cfg(target_os="linux")]
        if s.verification_job.is_some(){return None}
        Some(s.status.clone())
    }
    /// Capture the current exact, attached non-task project actor for a
    /// host-owned disclosure check. This is a liveness observation, not a
    /// Coordinator role proof: the caller must already have verified that
    /// exact actor against the reviewed project Coordinator binding.
    /// A busy/poisoned state or closed/replaced/returned worker fails closed.
    /// No process lease is retained by the observation.
    pub fn live_project_main_actor_guard(&self,id:&str,project:&str,generation:u64,epoch:&str)->Result<crate::acp::OwnedTurnGuard>{
        let entry=self.entries.get(id).context("Project actor unavailable")?;
        let (scope,binding,remote,authority)={
            let s=entry.shared.try_lock().map_err(|_|anyhow::anyhow!("Project actor unavailable"))?;
            let scope=s.transcript_scope.as_ref().context("Project actor unavailable")?;
            ensure!(scope.project_id.as_deref()==Some(project)&&scope.project_revision==Some(generation)
                &&scope.task_id.is_none()&&scope.task_attempt_id.is_none()&&s.status.local_id==id
                &&s.status.session_epoch==epoch&&matches!(s.status.phase,SessionPhase::Ready|SessionPhase::Running)
                &&!entry.worker.is_finished(),"Project actor changed");
            (scope.clone(),s.status.binding.clone(),s.status.remote_id.clone().filter(|v|!v.is_empty()).context("Project actor not attached")?,s.logical.authority_guard())
        };
        let state=Arc::downgrade(&entry.shared);let liveness=entry.worker_liveness.clone();let epoch=epoch.to_owned();
        let guard:crate::acp::OwnedTurnGuard=Arc::new(move||{
            let same=||liveness.strong_count()>0&&state.upgrade().is_some_and(|state|state.try_lock().is_ok_and(|s|
                s.transcript_scope.as_ref()==Some(&scope)&&s.status.session_epoch==epoch
                &&s.status.binding==binding&&s.status.remote_id.as_deref()==Some(remote.as_str())
                &&matches!(s.status.phase,SessionPhase::Ready|SessionPhase::Running)
                &&!(s.status.phase==SessionPhase::Running&&s.cancel_requested)));
            // Never hold a State mutex while existing authority verifies
            // the exact saved project/role/profile. Check live actor again
            // afterwards; the returned guard does not own the worker.
            same()&&authority.as_ref().is_none_or(|g|g())&&same()
        });
        ensure!(guard(),"Project actor unavailable");Ok(guard)
    }
    /// A physical Ready state alone is NOT idle while an XML tool execution
    /// or its disclosure/continuation is pending. Reclaim reminders are
    /// one-shot host notifications and must wait for the actual logical
    /// input to finish. A pending compacted context belongs to the next
    /// explicit owner message, not an automatic reminder.
    fn main_fresh_turn_ready(s:&State,project:&str,generation:u64,epoch:&str,notification:bool)->bool{
        s.transcript_scope.as_ref().is_some_and(|scope|scope.project_id.as_deref()==Some(project)
            &&scope.project_revision==Some(generation)&&scope.task_id.is_none()&&scope.task_attempt_id.is_none())
            &&s.status.session_epoch==epoch&&s.status.remote_id.is_some()&&s.runtime_idle()
            &&s.logical.permits_new_attempt()&&s.logical.authorized()
            &&s.queue.as_ref().is_none_or(QueueStore::permits_manual)
            &&(!notification||(!s.compacted_pending&&!s.status.transcript_persist_failed))
            &&{#[cfg(target_os="linux")] {s.verification_job.is_none()} #[cfg(not(target_os="linux"))] {true}}
    }
    pub fn project_main_fresh_turn_ready(&self,id:&str,project:&str,generation:u64,epoch:&str,notification:bool)->bool{
        self.entries.get(id).is_some_and(|e|e.shared.lock().is_ok_and(|s|Self::main_fresh_turn_ready(&s,project,generation,epoch,notification)))
    }
    /// Exact once-reviewed host notification admission, checked atomically
    /// under the real SessionManager state lock. Failure is never an
    /// invitation to blindly replay the notification.
    pub fn send_project_main_notification(&self,id:&str,project:&str,generation:u64,epoch:&str,text:String,approved:bool)->Result<u64>{
        ensure!(approved&&!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Explicit bounded host notification approval required");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(Self::main_fresh_turn_ready(&s,project,generation,epoch,true),"Exact main Coordinator logical input is not idle");
        // Fresh exact host prompt, not a previously disclosed read result.
        // The guarded XML continuation release path remains independent.
        Self::send_locked_reviewed(entry,&mut s,text.clone(),text,vec![],None,None,true,true,None)
    }
    /// Host-only exact scheduled actor observation. Ordinary sessions and
    /// another task/attempt cannot be mistaken for this verifier.
    pub fn project_task_status(&self,project:&str,generation:u64,task:&str,attempt:&str)->Option<SessionStatus>{
        let entry=self.entries.get(attempt)?;let s=entry.shared.lock().ok()?;
        let scope=s.transcript_scope.as_ref()?;
        if scope.project_id.as_deref()!=Some(project)||scope.project_revision!=Some(generation)
            ||scope.task_id.as_deref()!=Some(task)||scope.task_attempt_id.as_deref()!=Some(attempt){return None}
        Some(s.status.clone())
    }
    pub fn worker_reaped(&self,id:&str,epoch:&str)->bool{
        self.entries.get(id).is_some_and(|e|e.worker.is_finished()&&e.shared.lock().is_ok_and(|s|s.status.session_epoch==epoch))
    }
    pub fn status(&self,id:&str)->Option<SessionStatus>{self.entries.get(id).map(|e|e.shared.lock().unwrap().status.clone())}
    /// Exact active-turn wall clock for owner UI. Independent of usage
    /// events, preserves the observed statistics and final receipt verbatim.
    pub fn active_turn_elapsed_ms(&self,id:&str,epoch:&str,turn:u64)->Option<u64>{
        let entry=self.entries.get(id)?;let s=entry.shared.lock().unwrap();
        if s.status.local_id!=id||s.status.session_epoch!=epoch||s.status.active_turn!=Some(turn){return None}
        s.turn_observer.as_ref()?.elapsed_for(epoch,turn)
    }
    pub fn drain_updates(&self,id:&str)->Result<Vec<SessionUpdate>>{
        let e=self.entries.get(id).context("unknown conversation")?;let mut s=e.shared.lock().unwrap();s.update_bytes=0;Ok(s.updates.drain(..).collect())
    }
    pub fn last_turn(&self,id:&str)->Option<SavedTurn>{self.entries.get(id).and_then(|e|e.shared.lock().unwrap().last_turn.clone())}
    pub fn history(&self,id:&str)->Result<SavedConversation>{
        let e=self.entries.get(id).context("unknown conversation")?;let s=e.shared.lock().unwrap();
        let out=SavedConversation{format:if s.status.binding.managed.is_some(){MANAGED_HISTORY_FORMAT}else{HISTORY_FORMAT},local_id:id.into(),binding:s.status.binding.clone(),remote_id:s.status.remote_id.clone().context("session not attached")?,project_scope:s.transcript_scope.clone(),truncated:s.history_truncated,turns:s.history.iter().cloned().collect()};
        out.validate()?;Ok(out)
    }
}
impl Drop for SessionManager{
    fn drop(&mut self){
        // Retain legacy direct-manager cancellation behavior. Native research
        // owners explicitly join all workers *before* releasing their lease;
        // this last-resort Drop alone is not a proof of reaping.
        for id in self.entries.keys(){let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||self.close(id)));}
        self.request_owned_workers_close();
    }
}

#[cfg(test)]
mod negotiated_tests {
    use super::*;
    #[test]
    fn reader_history_review_requires_actual_model_and_all_explicit_saved_choices(){
        use crate::agent_profiles::ProfileChoice;
        let caps=NegotiatedCapabilities::from_attach(&serde_json::json!({}),&serde_json::json!({"configOptions":[
            {"id":"model","name":"Model","category":"model","type":"select","currentValue":"actual","options":[{"value":"actual","name":"Actual"}]},
            {"id":"thinking","name":"Thinking","type":"select","currentValue":"low","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}
        ]}),0);
        assert_eq!(caps.reviewed_reader_model(),Some("actual"));
        assert!(caps.reviewed_reader_accepts_choices(&[ProfileChoice{id:"model".into(),value:ConfigValue::Select("actual".into())},ProfileChoice{id:"thinking".into(),value:ConfigValue::Select("low".into())}]));
        assert!(!caps.reviewed_reader_accepts_choices(&[ProfileChoice{id:"thinking".into(),value:ConfigValue::Select("high".into())}]));
        assert!(!caps.reviewed_reader_accepts_choices(&[ProfileChoice{id:"missing".into(),value:ConfigValue::Boolean(false)}]));
    }

    #[test]
    fn agy_append_is_new_session_instruction_support_not_native_tool_support(){
        for (value,supported) in [(serde_json::json!(true),true),(serde_json::json!(false),false),(serde_json::json!("true"),false),(Value::Null,false)]{
            let caps=serde_json::json!({"_meta":{"antigravity":{"systemPrompt":{"append":value},"tier":true,"turnUsage":true}}});
            let projected=NegotiatedCapabilities::from_attach(&caps,&Value::Null,0);
            assert_eq!(projected.system_prompt,supported);
            assert!(!projected.native_research&&!projected.load&&!projected.resume);
            assert!(!crate::agent_telemetry::quota_advertised(&caps));
        }
    }
    #[test]
    fn legacy_choices_are_exact_and_modern_options_supersede_them(){
        let mut state=serde_json::json!({
            "models":{"currentModelId":"a","availableModels":[{"modelId":"a","name":"A"},{"modelId":"b","name":"B"}]},
            "modes":{"currentModeId":"review","availableModes":[{"id":"review","name":"Review"},{"id":"plan","name":"Plan"}]}
        });
        let caps=NegotiatedCapabilities::from_attach(&Value::Null,&state,0);
        assert_eq!(caps.options.len(),2);
        assert_eq!(caps.options[0].legacy,Some(LegacySelector::Model));
        assert_eq!(caps.options[1].legacy,Some(LegacySelector::Mode));
        assert!(caps.current_model.is_none()&&caps.current_mode.is_none());
        let changed=caps.with_mode("plan");assert_eq!(changed.options[1].current,ConfigValue::Select("plan".into()));
        let detached=changed.with_mode("unknown");assert_eq!(detached.options.len(),1);
        assert_eq!(detached.current_mode.as_deref(),Some("unknown"));
        let removed=caps.with_options(&serde_json::json!([]));assert!(removed.options.is_empty());
        assert_eq!(removed.current_model.as_deref(),Some("a"));
        assert_eq!(removed.reported_current_model(),None,"historical label is not a current model identity");
        state["models"]["availableModels"][1]["modelId"]=serde_json::json!("a");
        let invalid=NegotiatedCapabilities::from_attach(&Value::Null,&state,0);
        assert_eq!(invalid.options.len(),1);assert_eq!(invalid.current_model.as_deref(),Some("a"));
        state["configOptions"]=serde_json::json!([{"type":"unknown"}]);
        assert!(NegotiatedCapabilities::from_attach(&Value::Null,&state,0).options.is_empty());
        state["configOptions"]=serde_json::json!([{"id":"__litshop_legacy_mode","name":"Modern","type":"boolean","currentValue":false}]);
        let modern=NegotiatedCapabilities::from_attach(&Value::Null,&state,0);
        assert_eq!(modern.options.len(),1);assert_eq!(modern.options[0].legacy,None);
    }
    #[test]
    fn only_bounded_real_advertised_options_are_projected(){
        let caps=serde_json::json!({"loadSession":true,"sessionCapabilities":{"options":{},"systemPrompt":{}},
            "_meta":{(crate::acp::RESEARCH_EXTENSION):{"version":1}}});
        let state=serde_json::json!({"models":{"currentModelId":"owned"},
            "configOptions":[
                {"id":"model","name":"Model","type":"select","currentValue":"a","options":[{"group":"Local","name":"Local","options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]}]},
                {"id":"safe","name":"Safe","type":"boolean","currentValue":true},
                {"id":"other","type":"select","currentValue":"unknown","options":[{"value":"a","name":"A"}]},
                {"id":"duplicate","type":"boolean","currentValue":true},
                {"id":"duplicate","type":"boolean","currentValue":false}]});
        let view=NegotiatedCapabilities::from_attach(&caps,&state,1);
        assert_eq!(view.protocol_version,1);assert!(view.native_research);assert!(view.system_prompt);assert!(view.load);
        assert!(!view.resume);assert!(view.option_defaults);assert_eq!(view.options.len(),2);
        assert_eq!(view.options[0].current,ConfigValue::Select("a".into()));assert_eq!(view.options[0].values.len(),2);
        assert_eq!(view.options[1].current,ConfigValue::Boolean(true));assert_eq!(view.current_model.as_deref(),Some("owned"));
        let off=NegotiatedCapabilities::from_attach(&Value::Null,&Value::Null,0);
        assert!(!off.native_research&&off.options.is_empty()&&!off.option_defaults);
    }
}

#[cfg(all(test,target_os="linux"))]
mod verification_job_tests {
    use super::*;
    #[test]
    fn cancel_and_commit_are_linearized(){
        let a=VerificationJobState::default();
        a.cancel();
        assert!(!a.live());assert!(a.begin_commit().is_err());
        let b=VerificationJobState::default();
        b.begin_commit().unwrap();
        b.cancel(); // publication already authorized; never undo it.
        assert!(b.live());assert!(b.begin_commit().is_err());
    }
}
