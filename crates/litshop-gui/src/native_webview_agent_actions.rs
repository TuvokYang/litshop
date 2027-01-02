//! Closed UI-STA action admission for the actual embedded AgentWindow.
//! This is not a network/RPC tool or a second SessionManager/StudyRunner.
//! The physical native WebView owner must authenticate the local top-level
//! user interaction before invoking this private gate. Read-only WebViews,
//! read workers and model-controlled text never receive this gate.
use super::*;
use litshop_plugins::acp_sessions::{SessionBinding,SessionStatus};
use litshop_research::{agent_chat_catalog::{ChatCatalog,ChatPresence},native_research_owner::NativeMainTelemetry,lazy_capabilities::{ComposerCapability,ComposerCapabilityKind,composer_subagents}};
use serde::{Deserialize,Serialize};
use std::{marker::PhantomData,rc::Rc,cell::Cell,sync::{Weak as ArcWeak,Arc,atomic::Ordering}};
use uuid::Uuid;
use gpui_component::Disableable;

const MAX_TEXT:usize=128*1024;
const MAX_WIRE:usize=MAX_TEXT*6+1024;
const MAX_REVISION:u64=9_007_199_254_740_991;

/// Native-only selected read receipt, established by the physical UI owner
/// from the actual currently displayed retained row. Never deserialized from
/// an action payload. An uninitialized Coordinator slot has both fields None;
/// it is not an invented task or actor. Roots/catalog paths stay host-private:
/// the native owner must retain the physical read-scope identity and provide
/// its continuously current route predicate, not reconstruct one from UUIDs.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum NativeWebviewOwnerSelection{
    Coordinator{root:PathBuf,project_id:String,generation:u64,conversation_id:Option<String>,main_revision:Option<u64>},
    Task{root:PathBuf,project_id:String,generation:u64,task_id:String,task_revision:u64},
    Independent{catalog:PathBuf,chat_id:String,catalog_revision:u64},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct NativeTaskArtifactKey{
    pub project:String,pub generation:u64,pub task:String,pub task_revision:u64,pub attempt:String,pub receipt_revision:u64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum NativeWebviewOwnerOperation{Connect,Send,Stop,Close,ChooseModel,ChooseThinking,ReviewTask,CancelTask}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeWebviewOwnerIntent{
    version:u8,#[serde(rename="type")]kind:String,revision:u64,
    operation:NativeWebviewOwnerOperation,text:Option<String>,choice:Option<u64>,
}
impl NativeWebviewOwnerIntent{
    /// The ingress owner supplies the origin and native cookie independently.
    /// This DTO cannot name a project, profile, raw actor epoch, or capability.
    pub(crate) fn decode(bytes:&[u8])->Result<Self>{
        anyhow::ensure!(!bytes.is_empty()&&bytes.len()<=MAX_WIRE,"Invalid owner action");
        let value:Self=serde_json::from_slice(bytes)?;
        let raw:serde_json::Value=serde_json::from_slice(bytes)?;
        let has_text=raw.as_object().is_some_and(|v|v.contains_key("text"));
        let has_choice=raw.as_object().is_some_and(|v|v.contains_key("choice"));
        anyhow::ensure!(value.valid()&&has_text==(value.operation==NativeWebviewOwnerOperation::Send)&&has_choice==value.live_configuration_control(),"Invalid owner action");Ok(value)
    }
    /// Strict live conversation controls (excluding the separately closed
    /// native Connect review entry). Launch approval and scheduled-task
    /// review/cancel never become a physical transport authority.
    pub(crate) fn live_prompt_control(&self)->bool{
        matches!(self.operation,NativeWebviewOwnerOperation::Send|NativeWebviewOwnerOperation::Stop|NativeWebviewOwnerOperation::Close)
    }
    /// Closed physical review entry, still native launch-review only. No
    /// approval, task launch/cancel, provider or profile fields are accepted.
    pub(crate) fn live_or_connect_review(&self)->bool{self.live_prompt_control()||self.operation==NativeWebviewOwnerOperation::Connect||self.live_configuration_control()}
    fn live_configuration_control(&self)->bool{matches!(self.operation,NativeWebviewOwnerOperation::ChooseModel|NativeWebviewOwnerOperation::ChooseThinking)}
    fn valid(&self)->bool{
        self.version==1&&self.kind=="nativeOwner.intent"&&self.revision>0&&self.revision<=MAX_REVISION&&match self.operation{
            NativeWebviewOwnerOperation::Send=>self.choice.is_none()&&self.text.as_ref().is_some_and(|v|valid_text(v)),
            NativeWebviewOwnerOperation::ChooseModel|NativeWebviewOwnerOperation::ChooseThinking=>self.text.is_none()&&self.choice.is_some_and(|n|n>0&&n<=MAX_CONFIG_CHOICES as u64),
            _=>self.text.is_none()&&self.choice.is_none(),
        }
    }
}
fn valid_text(v:&str)->bool{
    !v.trim().is_empty()&&v.len()<=MAX_TEXT&&!v.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t'))
      &&!replacement_ui::reserved_replacement_command(v)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum NativeWebviewOwnerKind{Coordinator,Manual,PendingTask,RunningTask,Independent}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
struct Rights{
    can_connect:bool,can_send:bool,can_stop:bool,can_close:bool,
    can_review_task:bool,can_cancel_task:bool,
}
impl Rights{
    fn permits(self,op:NativeWebviewOwnerOperation)->bool{match op{
        NativeWebviewOwnerOperation::Connect=>self.can_connect,NativeWebviewOwnerOperation::Send=>self.can_send,
        NativeWebviewOwnerOperation::Stop=>self.can_stop,NativeWebviewOwnerOperation::Close=>self.can_close,
        NativeWebviewOwnerOperation::ReviewTask=>self.can_review_task,NativeWebviewOwnerOperation::CancelTask=>self.can_cancel_task,
        NativeWebviewOwnerOperation::ChooseModel|NativeWebviewOwnerOperation::ChooseThinking=>false,
    }}
}
/// Optional, display-only telemetry. Runtime revision belongs to the exact
/// observed live actor, never the one-use action admission state.
#[derive(Clone,Debug,PartialEq,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct NativeTaskDisplay{
    revision:u64,runtime_revision:String,
    #[serde(skip_serializing_if="Option::is_none")] model:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] thinking:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] context:Option<NativeTaskDisplayContext>,
    #[serde(skip_serializing_if="Option::is_none")] rounds:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] tool_calls:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] average_wall_tps:Option<f64>,
    #[serde(skip_serializing_if="Option::is_none")] capabilities:Option<NativeTaskDisplayCapabilities>,
    #[serde(skip_serializing_if="Option::is_none")] cache_warning:Option<bool>,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
#[serde(rename_all="camelCase")]
struct NativeTaskDisplayContext{
    used:u64,size:u64,
    #[serde(skip_serializing_if="Option::is_none")] tools:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] conversation:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] system_prompt:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] mcp:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")] unclassified:Option<u64>,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
#[serde(rename_all="camelCase")]
struct NativeTaskDisplayCapabilities{text:bool,image:bool,embedded_resource:bool,audio:bool}
fn display_label(value:&str)->Option<String>{
    let lower=value.to_ascii_lowercase();
    (!value.is_empty()&&value.len()<=96&&value==value.trim()&&
        value.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.'|'('|')'|'+'|','|'%'|'·'))&&
        !["sk-","sk_","aiza","ghp_","gho_","github_pat_"].iter().any(|prefix|lower.contains(prefix))&&
        !(value.len()>=32&&value.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'))).then(||value.to_owned())
}
impl NativeTaskDisplay{
    fn from_telemetry(revision:u64,t:&NativeMainTelemetry)->Self{
        let count=|n:u64|n<=MAX_REVISION;
        let context=t.context.as_ref().filter(|c|c.size>0&&c.used<=MAX_REVISION&&c.size<=MAX_REVISION).map(|c|{
            let mut result=NativeTaskDisplayContext{used:c.used,size:c.size,tools:None,conversation:None,system_prompt:None,mcp:None,unclassified:None};
            if let Some(b)=&c.breakdown{
                let known=[b.tools,b.conversation,b.system_prompt,b.mcp];
                if known.iter().any(Option::is_some)&&known.iter().flatten().all(|n|count(*n))&&count(b.unclassified)
                    &&known.into_iter().flatten().try_fold(b.unclassified,|sum,n|sum.checked_add(n))==Some(c.used){
                    result.tools=b.tools;result.conversation=b.conversation;result.system_prompt=b.system_prompt;result.mcp=b.mcp;result.unclassified=Some(b.unclassified);
                }
            }
            result
        });
        Self{revision,runtime_revision:t.runtime_revision.to_string(),model:t.model.as_deref().and_then(display_label),
            thinking:t.effort.as_deref().and_then(display_label),context,rounds:t.rounds.filter(|n|count(*n)),tool_calls:t.tool_calls.filter(|n|count(*n)),
            average_wall_tps:t.average_wall_tps.filter(|n|n.is_finite()&&*n>=0.&&*n<=MAX_REVISION as f64),
            capabilities:t.capabilities.map(|c|NativeTaskDisplayCapabilities{text:c.text,image:c.image,embedded_resource:c.embedded_resource,audio:c.audio}),
            cache_warning:(!t.config_pending).then_some(t.cache_warning)}
    }
}
/// Directory rows come only from the exact existing actor's reviewed frozen
/// catalog, never from provider modalities/global profile settings. No route,
/// alias ID, dispatch schema, grant, or raw scope crosses this read-only wire.
const MAX_DIRECTORY_ROWS:usize=1152;
const MAX_DIRECTORY_TEXT:usize=128*1024;
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(crate) struct NativeCapabilityRow{kind:&'static str,title:String,description:String,loaded:bool}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(crate) struct NativeCapabilityDirectory{revision:u64,observation:u64,rows:Vec<NativeCapabilityRow>}
#[derive(Default)]
struct CapabilityDirectoryWitness{revision:u64,observation:u64,rows:Option<Vec<NativeCapabilityRow>>}
impl CapabilityDirectoryWitness{
    fn issue(&mut self,revision:u64,rows:Option<Vec<NativeCapabilityRow>>)->Option<NativeCapabilityDirectory>{
        if self.revision!=revision||self.rows!=rows{
            self.observation=self.observation.checked_add(1).filter(|n|*n<=MAX_REVISION)?;
            self.revision=revision;self.rows=rows;
        }
        Some(NativeCapabilityDirectory{revision,observation:self.observation,rows:self.rows.clone()?})
    }
}
fn public_capability_text(s:&str)->bool{
    if s.is_empty()||s!=s.trim()||s.len()>1024||s.chars().any(|c|c.is_control()||matches!(c,
        '\u{00ad}'|'\u{034f}'|'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{e0000}'..='\u{e007f}')){return false}
    // The actual catalog already applies portable-path and ResultGuard checks.
    // Also deny obvious raw credentials/local locators at this closed wire.
    let lower=s.to_ascii_lowercase();
    if ["file:","~/","~\\","$home","${home}","$userprofile","${userprofile}","%userprofile%","%appdata%","%localappdata%","http://localhost","https://localhost","http://127.0.0.1","https://127.0.0.1","http://[::1]","https://[::1]"].iter().any(|p|lower.contains(p)){return false}
    if s.split(|c:char|c.is_whitespace()||matches!(c,'"'|'\''|'`'|'('|')'|'['|']'|'{'|'}'|'='|','|';'|'：'|'，'|'（'|'）')).any(|t|{
        let b=t.as_bytes();
        (t.starts_with('/')&&b.len()>1)||(t.starts_with("\\")&&b.len()>1)||
        b.len()>2&&b[0].is_ascii_alphabetic()&&b[1]==b':'&&matches!(b[2],b'/'|b'\\')
    }){return false}
    !lower.split(|c:char|!c.is_ascii_alphanumeric()&&!matches!(c,'_'|'-')).any(|token|
        [("sk-proj-",24),("sk-",20),("sk_",20),("aiza",20),("ghp_",30),("gho_",30),("github_pat_",30),("xoxb-",20),("akia",16)].iter().any(|(prefix,n)|token.strip_prefix(prefix).is_some_and(|tail|tail.len()>=*n)))
}
fn checked_capability_rows(rows:Vec<ComposerCapability>,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Option<Vec<NativeCapabilityRow>>{
    if rows.len()>MAX_DIRECTORY_ROWS{return None}
    let mut bytes=0usize;let mut checked=Vec::with_capacity(rows.len());
    for row in rows{
        if !public_capability_text(&row.title)||!public_capability_text(&row.description){return None}
        bytes=bytes.checked_add(row.title.len())?.checked_add(row.description.len())?;
        if bytes>MAX_DIRECTORY_TEXT||guard.check_bytes(row.title.as_bytes()).is_err()||guard.check_bytes(row.description.as_bytes()).is_err(){return None}
        let kind=match row.kind{ComposerCapabilityKind::Mcp=>"mcp",ComposerCapabilityKind::Subagent=>"subagent",ComposerCapabilityKind::Skill=>"skill",ComposerCapabilityKind::Workflow=>"workflow"};
        checked.push(NativeCapabilityRow{kind,title:row.title,description:row.description,loaded:row.loaded});
    }
    Some(checked)
}
/// Independent live model/thinking choices. Only human labels and positive
/// pane-local slots cross the WebView. Raw provider option/value stay in the
/// exact held observation so a stale slot cannot be rebound to another value.
const MAX_CONFIG_CHOICES:usize=64;
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
struct NativeConfigChoice{slot:u64,label:String,selected:bool}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
struct NativeConfigGroup{kind:&'static str,current_label:String,choices:Vec<NativeConfigChoice>}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(crate) struct NativeOwnerConfiguration{revision:u64,groups:Vec<NativeConfigGroup>}
#[derive(Clone,PartialEq,Eq)]
struct HeldConfigGroup{public:NativeConfigGroup,option:String,values:Vec<ConfigValue>}
fn config_kind(op:NativeWebviewOwnerOperation)->Option<&'static str>{match op{
    NativeWebviewOwnerOperation::ChooseModel=>Some("model"),NativeWebviewOwnerOperation::ChooseThinking=>Some("thinking"),_=>None,
}}
fn config_label(value:&str,raw:&str,kind:&str,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Option<String>{
    let lower=value.to_ascii_lowercase();
    if ["sk-","sk_","aiza","ghp_","gho_","github_pat_"].iter().any(|p|lower.contains(p)){return None}
    if value==raw&&!match kind{
        "model"=>litshop_plugins::agent_settings_projection::public_model_label(raw),
        "thinking"=>litshop_plugins::agent_settings_projection::public_thinking_label(raw),_=>false,
    }{return None}
    guard.check_bytes(value.as_bytes()).ok()?;
    display_label(value)
}
fn exact_config_choices(status:&SessionStatus,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Vec<HeldConfigGroup>{
    if status.phase!=SessionPhase::Ready||status.active_turn.is_some()||status.config_pending||status.quota_pending||status.config_revision==0||status.config_revision==u64::MAX{return vec![]}
    let Some(negotiated)=status.negotiated.as_ref()else{return vec![]};
    [("model",0),("thinking",1)].into_iter().filter_map(|(kind,primary)|{
        // Same actual GPUI composer classifier; do not guess a winner if
        // provider reports conflicting choices/aliases for this primary.
        let mut options=negotiated.options.iter().filter(|o|session_controls::composer_primary(o)==Some(primary));
        let option=options.next()?;
        if options.next().is_some()||option.values.len()<2||option.values.len()>MAX_CONFIG_CHOICES||!matches!(option.current,ConfigValue::Select(_)){return None}
        let mut choices=Vec::with_capacity(option.values.len());let mut values=Vec::with_capacity(option.values.len());
        let mut labels=BTreeSet::new();let mut current=None;
        for (i,(value,name)) in option.values.iter().enumerate(){
            let ConfigValue::Select(raw)=value else{return None};
            let label=config_label(name,raw,kind,guard)?;
            if !labels.insert(label.clone())||values.contains(value){return None}
            let selected=value==&option.current;
            if selected{if current.replace(label.clone()).is_some(){return None}}
            choices.push(NativeConfigChoice{slot:(i+1) as u64,label,selected});values.push(value.clone());
        }
        Some(HeldConfigGroup{public:NativeConfigGroup{kind,current_label:current?,choices},option:option.id.clone(),values})
    }).collect()
}
fn selected_configuration(groups:&[HeldConfigGroup],op:NativeWebviewOwnerOperation,slot:Option<u64>)->Option<(&str,ConfigValue)>{
    let kind=config_kind(op)?;let slot=slot?;
    let group=groups.iter().find(|g|g.public.kind==kind)?;
    let i=group.public.choices.iter().position(|c|c.slot==slot&&!c.selected)?;
    Some((&group.option,group.values.get(i)?.clone()))
}
#[derive(Clone,Debug,PartialEq,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct NativeWebviewOwnerProjection{
    pub revision:u64,pub kind:NativeWebviewOwnerKind,
    #[serde(flatten)] rights:Rights,
    // Snapshot publishes this as a separate optional sibling of projection.
    #[serde(skip)] pub(crate) display:Option<NativeTaskDisplay>,
    #[serde(skip)] pub(crate) capability_directory:Option<NativeCapabilityDirectory>,
    #[serde(skip)] pub(crate) configuration:Option<NativeOwnerConfiguration>,
}
impl NativeWebviewOwnerProjection{
    pub(crate) fn live_prompt_only(mut self)->Self{
        self.rights.can_connect=false;self.rights.can_review_task=false;self.rights.can_cancel_task=false;self
    }
    pub(crate) fn live_with_connect_review(mut self)->Self{
        if !matches!(self.kind,NativeWebviewOwnerKind::Coordinator|NativeWebviewOwnerKind::Manual|NativeWebviewOwnerKind::Independent)||self.rights.can_send||self.rights.can_stop||self.rights.can_close{self.rights.can_connect=false;}
        self.rights.can_review_task=false;self.rights.can_cancel_task=false;self
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum NativeWebviewActionOutcome{
    /// Real existing owned review was opened. Not a launch/admission.
    ReviewOpened,
    /// Existing owner handler observed an actually admitted prompt.
    PromptAdmitted,
    /// Existing actor accepted stop/close/cancel; not a process-reap claim.
    Requested,
    /// Effect handler was entered but no positive admission receipt can be
    /// established. Do not replay; refresh the actual owner state.
    Unknown,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
pub(crate) struct NativeWebviewActionReceipt{
    pub revision:u64,pub outcome:NativeWebviewActionOutcome,
}
#[derive(Clone)]
struct IndependentActor{
    id:String,workspace:PathBuf,catalog_revision:u64,
    presence:ArcWeak<ChatPresence>,binding:SessionBinding,epoch:String,phase:SessionPhase,
    turn:Option<u64>,completed_turn:Option<u64>,config_revision:u64,
}
impl PartialEq for IndependentActor{
    fn eq(&self,b:&Self)->bool{
        self.id==b.id&&self.workspace==b.workspace&&self.catalog_revision==b.catalog_revision
            &&self.presence.ptr_eq(&b.presence)&&self.presence.strong_count()>0
            &&self.binding==b.binding&&self.epoch==b.epoch&&self.phase==b.phase
            &&self.turn==b.turn&&self.completed_turn==b.completed_turn&&self.config_revision==b.config_revision
    }
}
#[derive(Clone,PartialEq)]
struct ReturnedIndependentActor{binding:SessionBinding,epoch:String,phase:SessionPhase,completed_turn:Option<u64>,config_revision:u64}
#[derive(Clone)]
struct IndependentIdle{id:String,workspace:PathBuf,catalog_revision:u64,presence:ArcWeak<ChatPresence>,prior:Option<ReturnedIndependentActor>}
impl PartialEq for IndependentIdle{
    fn eq(&self,other:&Self)->bool{self.id==other.id&&self.workspace==other.workspace&&self.catalog_revision==other.catalog_revision
        &&self.presence.ptr_eq(&other.presence)&&self.presence.strong_count()>0&&self.prior==other.prior}
}
/// Retained native-only chooser proof. It is checked again at the original
/// affirmative launch review, before the original forget_closed/start path.
pub(in crate::agent_ui) struct IndependentApproval{selected:NativeWebviewOwnerSelection,expected:IndependentIdle,current:Rc<dyn Fn()->bool>}
impl IndependentApproval{
    pub(in crate::agent_ui) fn verify(&self,agent:&AgentWindow)->Result<()>{
        anyhow::ensure!((self.current)()&&exact_independent_idle(agent,&self.selected).as_ref()==Some(&self.expected)
            &&(self.current)(),"Native independent reconnect review changed");
        Ok(())
    }
}
#[derive(Clone,PartialEq)]
enum Actor{
    Research{stamp:NativeSelectionStamp,control:Option<NativeControlStamp>},
    Task(TaskInputBinding),
    Independent(IndependentActor),
    IndependentDisconnected(IndependentIdle),
}
#[derive(Clone)]
struct Observed{
    selected:NativeWebviewOwnerSelection,library:PathBuf,kind:NativeWebviewOwnerKind,
    actor:Actor,rights:Rights,telemetry:Option<NativeMainTelemetry>,configuration:Vec<HeldConfigGroup>,
}
// Deliberately exclude telemetry from the one-use action identity. An idle
// usage update must never rearm a consumed Send/Stop/Close.
impl PartialEq for Observed{
    fn eq(&self,other:&Self)->bool{
        self.selected==other.selected&&self.library==other.library&&self.kind==other.kind&&self.actor==other.actor&&self.rights==other.rights&&self.configuration==other.configuration
    }
}
/// Pure once-only admission helper also exercised by tests. Only the native
/// owner calls issue/invalidate; the action intent has no owner identity or
/// direct effect callback. A consumed identical physical view is not silently
/// reissued after an uncertain outcome.
struct OnceView<S>{revision:u64,issued:Option<(u64,S)>,consumed:Option<S>,retired:bool}
impl<S:Clone+PartialEq> Default for OnceView<S>{
    fn default()->Self{Self{revision:0,issued:None,consumed:None,retired:false}}
}
impl<S:Clone+PartialEq> OnceView<S>{
    fn issue(&mut self,state:S)->Option<u64>{
        if self.retired{return None}
        if self.consumed.as_ref()==Some(&state){self.issued=None;return None}
        if let Some((r,old))=&self.issued{if old==&state{return Some(*r)}}
        let Some(next)=self.revision.checked_add(1).filter(|n|*n<=MAX_REVISION)else{self.retire();return None};self.revision=next;
        self.issued=Some((self.revision,state));Some(self.revision)
    }
    fn hide(&mut self){self.issued=None;}
    /// Explicit native navigation/settled owned review can request a fresh
    /// observation. Not an automatic retry or a renderer-accessible action.
    fn rearm(&mut self){self.issued=None;self.consumed=None;}
    fn claim(&mut self,revision:u64,observed:&S)->Option<S>{
        if self.retired||!self.issued.as_ref().is_some_and(|(r,s)|*r==revision&&s==observed){return None}
        let (_,s)=self.issued.take()?;self.consumed=Some(s.clone());Some(s)
    }
    fn retire(&mut self){self.retired=true;self.hide();self.consumed=None;}
}
fn retire_navigation(slot:&mut Option<Rc<Cell<bool>>>){if let Some(ticket)=slot.take(){ticket.set(false);}}
// Actual NativeLaunchDialog's exact owner-close callback sets this token.
// No renderer "review ended" field, no inferred review or timeout rearm.
struct ConnectReviewSettlement{selected:NativeWebviewOwnerSelection,closed:Rc<Cell<bool>>}
fn take_closed_connect_review(slot:&mut Option<ConnectReviewSettlement>,selected:&NativeWebviewOwnerSelection)->bool{
    if !slot.as_ref().is_some_and(|review|review.closed.get()){return false}
    slot.take().is_some_and(|review|review.selected==*selected)
}
/// Owner identity and the exact GPUI window are native-held; the Rc marker
/// prevents moving this admission gate onto the background read/RPC worker.
pub(crate) struct NativeWebviewOwnerActions{
    owner:Uuid,window_id:u64,views:OnceView<Observed>,capability_witness:CapabilityDirectoryWitness,navigation:Option<Rc<Cell<bool>>>,connect_review:Option<ConnectReviewSettlement>,_sta:PhantomData<Rc<()>>,
}
impl NativeWebviewOwnerActions{
    pub(crate) fn new(owner:Uuid,window:&Window)->Self{
        Self{owner,window_id:window.window_handle().window_id().as_u64(),views:Default::default(),capability_witness:Default::default(),navigation:None,connect_review:None,_sta:PhantomData}
    }
    fn current_owner(&self,owner:Uuid,window:&Window)->bool{
        !self.views.retired&&!owner.is_nil()&&owner==self.owner&&window.window_handle().window_id().as_u64()==self.window_id
    }
    fn cancel_navigation(&mut self){retire_navigation(&mut self.navigation);}
    pub(crate) fn retire(&mut self){self.cancel_navigation();self.connect_review=None;self.views.retire();}
    pub(crate) fn hide_observation(&mut self){self.views.hide();}
    /// A failed selection is not a new review or action rearm. Cancel its
    /// actual navigation ticket and hide the issued view, retaining the
    /// lifetime/consumed revision and any genuinely opened native review.
    pub(crate) fn withdraw_navigation(&mut self){self.cancel_navigation();self.views.hide();}
    /// Native UI-owned selection only, never a renderer action payload.
    /// The monotonic route predicate must become permanently false when the
    /// physical owner/route is replaced. A second navigation or retirement also
    /// cancels the prior asynchronous ticket, even if its external guard lives.
    /// Success means navigation was requested, not that an Agent was launched.
    pub(crate) fn navigate(&mut self,owner:Uuid,current:Rc<dyn Fn()->bool>,selected:&NativeWebviewOwnerSelection,agent:&mut AgentWindow,window:&mut Window,cx:&mut Context<AgentWindow>)->Result<()>{
        anyhow::ensure!(self.current_owner(owner,window)&&current(),"Native WebView owner retired");
        self.cancel_navigation();self.views.hide();
        let ticket=Rc::new(Cell::new(true));let held=ticket.clone();
        let guard:Rc<dyn Fn()->bool>=Rc::new(move||held.get()&&current());
        let result=agent.native_webview_select_agent_target(selected,guard,window,cx);
        if result.is_ok(){self.navigation=Some(ticket);}
        else{ticket.set(false);}
        // Navigation alone must not rearm an identical consumed actor. Only
        // explicit native review settlement may do that through invalidate.
        result
    }
    pub(crate) fn invalidate(&mut self,owner:Uuid,window:&Window){
        // Only trusted physical UI navigation calls this, not a web action
        // or routine telemetry poll. A new revision always advances.
        if self.current_owner(owner,window){self.cancel_navigation();self.connect_review=None;self.views.rearm()}
    }
    pub(crate) fn issue(&mut self,owner:Uuid,current:&dyn Fn()->bool,independent_review_current:&dyn Fn()->bool,selected:&NativeWebviewOwnerSelection,agent:&AgentWindow,window:&Window,cx:&App)->Option<NativeWebviewOwnerProjection>{
        if !self.current_owner(owner,window){return None}
        if !current(){self.views.hide();return None}
        let Some(observed)=observe(agent,selected,cx)else{self.views.hide();return None};
        if !current()||observed.kind==NativeWebviewOwnerKind::Independent&&observed.rights.can_connect&&!independent_review_current(){self.views.hide();return None}
        // Only the actual exact native review child closed callback can
        // rearm identical consumed Connect. A fresh verified current owner
        // observation is still mandatory, and the revision advances.
        if take_closed_connect_review(&mut self.connect_review,selected){self.views.rearm();}
        let revision=self.views.issue(observed.clone())?;
        let display=observed.telemetry.as_ref().map(|t|NativeTaskDisplay::from_telemetry(revision,t));
        // Read-only directory can disappear when a frozen lease is revoked.
        // The independent witness advances without altering the action latch.
        let rows=observe_capabilities(agent,&observed).and_then(|rows|checked_capability_rows(rows,&agent.manager.result_guard()));
        let capability_directory=self.capability_witness.issue(revision,rows);
        if !current(){self.views.hide();return None}
        let configuration=(!observed.configuration.is_empty()).then(||NativeOwnerConfiguration{revision,groups:observed.configuration.iter().map(|group|group.public.clone()).collect()});
        Some(NativeWebviewOwnerProjection{revision,kind:observed.kind,rights:observed.rights,display,capability_directory,configuration})
    }
    pub(crate) fn dispatch(&mut self,owner:Uuid,current:&dyn Fn()->bool,review_lifetime:Rc<dyn Fn()->bool>,selected:&NativeWebviewOwnerSelection,agent:&mut AgentWindow,intent:NativeWebviewOwnerIntent,window:&mut Window,cx:&mut Context<AgentWindow>)->Result<NativeWebviewActionReceipt>{
        anyhow::ensure!(self.current_owner(owner,window)&&current()&&intent.valid(),"Native WebView action unavailable");
        let observed=observe(agent,selected,cx).context("Current native owner selection unavailable")?;
        anyhow::ensure!(observed.rights.permits(intent.operation)||selected_configuration(&observed.configuration,intent.operation,intent.choice).is_some(),"Native action unavailable for this actor");
        anyhow::ensure!(observed.kind!=NativeWebviewOwnerKind::Independent||intent.operation!=NativeWebviewOwnerOperation::Connect||review_lifetime(),"Native independent chooser root changed");
        // Validate the exact draft before consuming the view. Never overwrite
        // hidden native text, source, attachment or context as part of a
        // WebView Send, even if the user selects the same physical actor.
        if let Some(text)=intent.text.as_ref(){anyhow::ensure!(observed.kind!=NativeWebviewOwnerKind::Independent||text.trim().len()<=32*1024,"Independent owner input exceeds its actual composer limit");
            let input=input_for(agent,&observed.actor).context("Owner composer unavailable")?;
            anyhow::ensure!(draft_compatible(input.read(cx).value().as_ref(),text),"Native composer contains a different draft");}
        // This is the single host admission latch. A failed effect may have
        // crossed a writer/transport boundary; it will never be auto-replayed.
        anyhow::ensure!(current(),"Native WebView owner retired");
        let held=self.views.claim(intent.revision,&observed).context("Native owner view changed or was already consumed")?;
        anyhow::ensure!(current(),"Native WebView owner retired before admission");
        let connect_closed=(intent.operation==NativeWebviewOwnerOperation::Connect).then(||Rc::new(Cell::new(false)));
        let connect_selected=connect_closed.as_ref().map(|_|held.selected.clone());
        let outcome=match perform(agent,held,intent.operation,intent.text,intent.choice,connect_closed.clone(),review_lifetime,window,cx){
            Ok(result)=>result,
            Err(e)=>{agent.report(Err(e),cx);NativeWebviewActionOutcome::Unknown}
        };
        if outcome==NativeWebviewActionOutcome::ReviewOpened{
            if let (Some(selected),Some(closed))=(connect_selected,connect_closed){
                self.connect_review=Some(ConnectReviewSettlement{selected,closed});
            }
        }
        // Physical conceal revokes the old wire reply. Internal close token
        // records actual opened child only; it does not claim approval/start.
        cx.notify();Ok(NativeWebviewActionReceipt{revision:intent.revision,outcome:if current(){outcome}else{NativeWebviewActionOutcome::Unknown}})
    }
}
fn draft_compatible(existing:&str,text:&str)->bool{valid_text(text)&&(existing.is_empty()||existing==text)}
fn verified_project(agent:&AgentWindow,root:&Path,project:&str,generation:u64)->Option<()>{
    let state=&agent.scheduler_ui;let binding=agent.project_ui.current_binding()?;
    if binding.root!=root||binding.id!=project||binding.generation!=generation||state.project_id.as_deref()!=Some(project)||state.project_generation!=generation||
      state.root.as_deref()!=Some(binding.root.as_path())||state.group_overview(){return None}
    let opened=state.assert_project().ok()?;
    (opened.root()==binding.root.as_path()).then_some(())
}
fn main_identity(ui:&NativeOwnerUi)->(Option<&str>,Option<u64>){
    let p=ui.main.as_ref().map(|v|&v.progress).or(ui.progress.as_ref());
    (p.map(|p|p.conversation_id.as_str()),p.map(|p|p.revision))
}
/// Nothing is inferred from a missing/contended status of a present
/// worker. No-entry is an actual manager observation; otherwise only a real
/// physically returned worker with a stable terminal status can be reviewed.
/// The already persisted local transcript/held presence must be settled.
fn exact_independent_idle(agent:&AgentWindow,selected:&NativeWebviewOwnerSelection)->Option<IndependentIdle>{
    let NativeWebviewOwnerSelection::Independent{catalog,chat_id,catalog_revision}=selected else{return None};
    if !agent.embedded||agent.closing.load(Ordering::Acquire)||agent.config_open||&agent.active!=chat_id||agent.closing_conversations.contains(chat_id){return None}
    let c=agent.conversations.get(chat_id).filter(|c|c.independent&&c.owner_project.is_none()&&!c.test_only&&agent.writable_chat(c))?;
    if c.connected||c.busy||c.turn.is_some()||!c.response.is_empty()||c.subagent_worker_active()||c.local_history.is_some()
        ||c.xml_worker.is_some()||c.xml_pending.is_some()||c.xml_result.is_some()||agent.dirty_chat_pending(chat_id)
        ||!c.chat_scope_current(agent.project_ui.current_binding().as_ref()){return None}
    let presence=agent.held_chat_presence(chat_id)?;if presence.id()!=chat_id{return None}
    let workspace=c.independent_workspace.clone()?;
    let device=litshop_plugins::agent_profiles::default_registry_path().ok()?.parent()?.join("research-chats.sqlite3");
    if std::fs::canonicalize(&device).ok()?.as_path()!=catalog.as_path(){return None}
    let db=ChatCatalog::open_readonly(&device).ok()?;
    let row=db.get_header(chat_id).ok()??;
    if !row.is_independent()||row.revision!=*catalog_revision||row.message_count!=c.messages.len()||db.independent_workspace(chat_id).ok().as_ref()!=Some(&workspace){return None}
    let prior=if agent.manager.owned_worker_present(chat_id){
        if !agent.manager.owned_worker_returned(chat_id){return None}
        let status=agent.manager.try_observed_status(chat_id)?;
        if status.local_id!=*chat_id||status.active_turn.is_some()||!matches!(status.phase,SessionPhase::Closed|SessionPhase::Failed)
            ||!agent.manager.owned_worker_returned(chat_id){return None}
        Some(ReturnedIndependentActor{binding:status.binding,epoch:status.session_epoch,phase:status.phase,
            completed_turn:status.completed_turn,config_revision:status.config_revision})
    }else{None};
    Some(IndependentIdle{id:chat_id.clone(),workspace,catalog_revision:*catalog_revision,presence:Arc::downgrade(&presence),prior})
}
fn observe(agent:&AgentWindow,selected:&NativeWebviewOwnerSelection,cx:&App)->Option<Observed>{
    if !agent.embedded||agent.closing.load(Ordering::Acquire)||agent.config_open||agent.project_navigation_blocked()||agent.scheduler_ui.navigation_blocked(){return None}
    let s=&agent.scheduler_ui;
    let (kind,actor,rights,telemetry,configuration)=match selected{
        NativeWebviewOwnerSelection::Coordinator{root,project_id,generation,conversation_id,main_revision}=>{
            verified_project(agent,root,project_id,*generation)?;let selection=NativeSelectionStamp::current(s,true)?;
            let (id,rev)=main_identity(&s.native_owner);
            if id!=conversation_id.as_deref()||rev!=*main_revision{return None}
            let control=NativeControlStamp::current(s,true);
            let input=s.native_owner.main_input.as_ref()?;
            let view=s.native_owner.main.as_ref().filter(|_|control.is_some());
            let can_connect=view.is_none()&&!s.native_owner.pending_main&&s.input_action_available()&&!s.runner.as_ref()?.native_coordinator_live();
            let rights=Rights{can_connect,can_send:view.is_some_and(NativeMainView::can_send),can_stop:view.is_some_and(NativeMainView::can_cancel),can_close:view.is_some_and(NativeMainView::can_close),..Default::default()};
            let _=input.read(cx);(NativeWebviewOwnerKind::Coordinator,Actor::Research{stamp:selection,control},rights,view.and_then(|v|v.telemetry.clone()),vec![])
        }
        NativeWebviewOwnerSelection::Task{root,project_id,generation,task_id,task_revision}=>{
            verified_project(agent,root,project_id,*generation)?;
            if s.native_owner.main_selected{return None}
            let task=s.selected_task().filter(|t|&t.id==task_id&&t.revision==*task_revision)?;
            if task.status==TaskStatus::Pending&&task.active_run.is_none(){
                let binding=s.input_binding()?;
                let composer=s.composers.get(task_id).filter(|c|c.revision==*task_revision&&c.run.is_none())?;
                // Existing launch review must preview the persisted prompt.
                // Never save a hidden divergent pending-task composer.
                let clean=composer.input.read(cx).value().as_ref()==task.prompt;
                let can_review_task=clean&&!task.prompt.trim().is_empty()&&task.assigned_agent.is_some()&&s.input_action_available()&&s.selected_ready()&&s.active_count()<s.runner.as_ref()?.max_active();
                (NativeWebviewOwnerKind::PendingTask,Actor::Task(binding),Rights{can_review_task,..Default::default()},None,vec![])
            }else if task.status==TaskStatus::Running&&task.active_run.is_some(){
                let binding=s.input_binding()?;
                // Existing owner task input control retains an inbox only.
                // It does not deliver a provider prompt while this attempt
                // runs. Advertise neither Send nor a fake resumable Pause.
                (NativeWebviewOwnerKind::RunningTask,Actor::Task(binding),Rights{can_cancel_task:s.input_action_available(),..Default::default()},None,vec![])
            }else if !task.status.is_active()&&task.status!=TaskStatus::Pending{
                let selection=NativeSelectionStamp::current(s,false)?;
                let control=NativeControlStamp::current(s,false);
                let (_,_,_,input)=s.native_owner.manual_input.as_ref().filter(|(id,r,_,_)|id==task_id&&r==task_revision)?;
                let view=s.native_owner.manual.as_ref().filter(|_|control.is_some());
                let pending=s.native_owner.pending_manual.as_ref()==selection.task.as_ref()&&s.native_owner.pending_manual.is_some();
                let can_connect=view.is_none()&&!pending&&s.input_action_available()&&!s.runner.as_ref()?.native_manual_live();
                let rights=Rights{can_connect,can_send:view.is_some_and(ManualSessionView::can_send),can_stop:view.is_some_and(ManualSessionView::can_cancel),can_close:view.is_some_and(ManualSessionView::can_close),..Default::default()};
                let _=input.read(cx);(NativeWebviewOwnerKind::Manual,Actor::Research{stamp:selection,control},rights,view.and_then(|v|v.telemetry.clone()),vec![])
            }else{return None}
        }
        NativeWebviewOwnerSelection::Independent{catalog,chat_id,catalog_revision}=>{
            if !agent.manager.owned_worker_present(chat_id)||agent.manager.owned_worker_returned(chat_id){
                if agent.webview_requires_native_attention()||!agent.conversation_navigation_enabled(){return None}
                let stamp=exact_independent_idle(agent,selected)?;
                return Some(Observed{selected:selected.clone(),library:agent.library_root.clone(),kind:NativeWebviewOwnerKind::Independent,
                    actor:Actor::IndependentDisconnected(stamp),rights:Rights{can_connect:true,..Default::default()},telemetry:None,configuration:vec![]})
            }
            if &agent.active!=chat_id{return None}
            let c=agent.conversations.get(chat_id).filter(|c|c.independent&&c.owner_project.is_none()&&!c.test_only&&agent.writable_chat(c))?;
            let presence=agent.held_chat_presence(chat_id)?;if presence.id()!=chat_id{return None}
            let workspace=c.independent_workspace.clone()?;
            // Read only the exact selected current device record, not a raw
            // path from the view. Never open/create a second catalog writer.
            let registry=litshop_plugins::agent_profiles::default_registry_path().ok()?;
            let device=registry.parent()?.join("research-chats.sqlite3");
            if std::fs::canonicalize(&device).ok()?.as_path()!=catalog.as_path(){return None}
            let db=ChatCatalog::open_readonly(&device).ok()?;
            let row=db.get_header(chat_id).ok()??;
            if !row.is_independent()||row.revision!=*catalog_revision||db.independent_workspace(chat_id).ok().as_ref()!=Some(&workspace){return None}
            let status=agent.manager.try_observed_status(chat_id)?;
            if status.local_id!=*chat_id||agent.manager.owned_worker_returned(chat_id){return None}
            let stamp=IndependentActor{id:chat_id.clone(),workspace,catalog_revision:*catalog_revision,presence:Arc::downgrade(&presence),binding:status.binding.clone(),epoch:status.session_epoch.clone(),phase:status.phase,turn:status.active_turn,completed_turn:status.completed_turn,config_revision:status.config_revision};
            // No silent profile selection/launch from the read WebView. Only
            // an already connected ordinary native actor can send/stop/close.
            // Reject hidden native attachments/source/reference context.
            let plain=c.source.read(cx).value().is_empty()&&!c.prompt_draft.has_files()&&c.prompt_draft.reference_titles().is_empty();
            let send=c.connected&&!c.busy&&c.turn.is_none()&&status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending&&c.tools_authorized()&&c.prompt_draft.loaded&&!c.prompt_draft.busy&&plain&&c.xml_worker.is_none()&&c.xml_pending.is_none()&&c.xml_result.is_none();
            let stop=c.connected&&c.busy&&c.turn.is_some()&&c.turn==status.active_turn&&status.phase==SessionPhase::Running;
            let close=c.connected&&matches!(status.phase,SessionPhase::Ready|SessionPhase::Running|SessionPhase::Opening);
            let telemetry=if c.connected&&c.profile_id.as_deref()==Some(status.binding.profile_id.as_str())&&c.profile_revision==Some(status.binding.profile_revision){
                // The in-memory profile is only a live launch binding check.
                // Model/usage comes from the exact same status, not a registry default.
                agent.registry.profiles.iter().find(|p|p.id==status.binding.profile_id&&p.revision==status.binding.profile_revision)
                    .and_then(|p|NativeMainTelemetry::from_status(p,&status,&agent.manager.result_guard()))
            }else{None};
            let configuration=if c.connected&&!c.busy&&c.turn.is_none()&&c.tools_authorized()&&c.chat_scope_current(agent.project_ui.current_binding().as_ref())
                &&c.profile_id.as_deref()==Some(status.binding.profile_id.as_str())&&c.profile_revision==Some(status.binding.profile_revision){
                exact_config_choices(&status,&agent.manager.result_guard())
            }else{vec![]};
            (NativeWebviewOwnerKind::Independent,Actor::Independent(stamp),Rights{can_send:send,can_stop:stop,can_close:close,..Default::default()},telemetry,configuration)
        }
    };
    Some(Observed{selected:selected.clone(),library:agent.library_root.clone(),kind,actor,rights,telemetry,configuration})
}
/// Exactly the same live frozen-directory sources as the GPUI composer.
/// A pending, disconnected, archived, revoked or contended actor returns None,
/// not an invented empty directory. Manual live historical dialogue is
/// explicitly tool-free, and a running scheduler task can show capabilities
/// without acquiring any live Send/Stop rights.
fn observe_capabilities(agent:&AgentWindow,observed:&Observed)->Option<Vec<ComposerCapability>>{
    if observed.rights.can_connect{return None}
    let state=&agent.scheduler_ui;
    match (&observed.selected,&observed.actor,observed.kind){
        (NativeWebviewOwnerSelection::Coordinator{project_id,generation,conversation_id:Some(id),..},Actor::Research{stamp,control:Some(control)},NativeWebviewOwnerKind::Coordinator)=>{
            stamp.check(state).ok()?;control.check(state).ok()?;
            if !matches!(control.phase,SessionPhase::Ready|SessionPhase::Running){return None}
            state.runner.as_ref()?.composer_main_capabilities(project_id,*generation,id,&control.epoch)
        }
        (NativeWebviewOwnerSelection::Task{..},Actor::Research{stamp,control:Some(control)},NativeWebviewOwnerKind::Manual)=>{
            stamp.check(state).ok()?;control.check(state).ok()?;
            matches!(control.phase,SessionPhase::Ready|SessionPhase::Running).then(Vec::new)
        }
        (NativeWebviewOwnerSelection::Task{project_id,generation,task_id,task_revision,..},Actor::Task(binding),NativeWebviewOwnerKind::RunningTask)=>{
            if state.input_binding().as_ref()!=Some(binding)||binding.project_id!=*project_id||binding.project_generation!=*generation||binding.task_id!=*task_id||binding.task_revision!=*task_revision{return None}
            state.runner.as_ref()?.composer_task_capabilities(project_id,*generation,task_id,binding.run.as_deref()?)
        }
        (NativeWebviewOwnerSelection::Independent{chat_id,catalog_revision,..},Actor::Independent(stamp),NativeWebviewOwnerKind::Independent)=>{
            if agent.active!=*chat_id||stamp.id!=*chat_id||stamp.catalog_revision!=*catalog_revision||!matches!(stamp.phase,SessionPhase::Ready|SessionPhase::Running){return None}
            let c=agent.conversations.get(chat_id).filter(|c|c.independent&&c.owner_project.is_none()&&!c.test_only&&!c.catalog_readonly&&c.local_history.is_none()&&c.connected
                &&c.chat_scope_current(agent.project_ui.current_binding().as_ref())&&c.independent_lease.as_ref().is_some_and(|l|l.is_locally_live()))?;
            let status=agent.manager.try_observed_status(chat_id)?;
            if status.local_id!=*chat_id||status.session_epoch!=stamp.epoch||status.binding!=stamp.binding||!matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)||agent.manager.owned_worker_returned(chat_id){return None}
            let Some(children)=c.subagents.as_ref()else{return Some(vec![])};
            if !children.is_locally_live()||children.chat_id().to_string()!=*chat_id{return None}
            Some(composer_subagents(&children.directory()))
        }
        _=>None,
    }
}
impl AgentWindow{
    pub(crate) fn webview_artifact_key(&self,selected:&NativeWebviewOwnerSelection)->Option<NativeTaskArtifactKey>{
        let NativeWebviewOwnerSelection::Task{root,project_id,generation,task_id,task_revision}=selected else{return None};
        let s=&self.scheduler_ui;
        if s.native_owner.main_selected||self.webview_requires_native_attention()||s.navigation_blocked(){return None}
        let task=s.selected_task().filter(|t|&t.id==task_id&&t.revision==*task_revision&&t.status==TaskStatus::Running)?;
        let attempt=task.active_run.as_deref()?;
        let runner=s.runner.as_ref()?;
        if runner.active_task_artifact_observation_hint(project_id,*generation,task_id,attempt)?==0{return None}
        verified_project(self,root,project_id,*generation)?;
        let receipt_revision=runner.active_task_artifact_receipt_revision(project_id,*generation,task_id,*task_revision,attempt)?;
        (receipt_revision>0).then(||NativeTaskArtifactKey{project:project_id.clone(),generation:*generation,task:task_id.clone(),task_revision:*task_revision,attempt:attempt.into(),receipt_revision})
    }
    pub(crate) fn webview_prepare_artifact_scope(&self,selected:&NativeWebviewOwnerSelection,key:&NativeTaskArtifactKey,view_revision:u64)
        ->Option<litshop_research::study_runner::PreparedActiveTaskArtifactPreview>{
        if self.webview_artifact_key(selected).as_ref()!=Some(key){return None}
        self.scheduler_ui.runner.as_ref()?.prepare_active_task_artifact_scope(&key.project,key.generation,&key.task,key.task_revision,&key.attempt,view_revision).ok()
    }
    /// Headless presentation of the same existing native actor: one UI-STA
    /// tick drives the ordinary catalog and pending navigation/composer.
    /// No extra scheduler, start, prompt, or generic permission release.
    pub(crate) fn webview_can_create_independent(&self)->bool{
        !self.config_open&&self.conversation_navigation_enabled()&&!self.webview_requires_native_attention()
            &&(self.conversations.len()<MAX_CONVERSATIONS||self.conversations.get(&self.active).is_some_and(|c|!c.catalog_readonly&&!c.independent&&c.owner_project.is_none()&&c.local_history.is_none()&&c.profile_id.is_none()&&!c.busy&&c.messages.is_empty()))
    }
    pub(crate) fn webview_create_independent(&mut self,window:&mut Window,cx:&mut Context<Self>,guard:Arc<dyn Fn()->bool+Send+Sync>)->Result<String>{
        anyhow::ensure!(self.webview_can_create_independent()&&guard(),"Native independent chat unavailable");
        self.new_independent_conversation_guarded(window,cx,Some(guard))
    }
    pub(crate) fn webview_prime_existing_catalog(&mut self){
        if !self.config_open&&!self.project_navigation_blocked(){self.ensure_project_catalog();}
    }
    pub(crate) fn webview_drive_existing_selection(&mut self,selected:&NativeWebviewOwnerSelection,window:&mut Window,cx:&mut Context<Self>){
        if self.webview_requires_native_attention(){return;}
        self.drive_exact_webview_project_selection(selected,window,cx);
        match selected{
            NativeWebviewOwnerSelection::Coordinator{root,project_id,generation,..}
                if verified_project(self,root,project_id,*generation).is_some()&&self.scheduler_ui.native_owner.main_selected=>self.ensure_task_composer(window,cx),
            NativeWebviewOwnerSelection::Task{root,project_id,generation,task_id,task_revision}
                if verified_project(self,root,project_id,*generation).is_some()&&!self.scheduler_ui.native_owner.main_selected&&self.scheduler_ui.selected_task().is_some_and(|t|&t.id==task_id&&t.revision==*task_revision)=>self.ensure_task_composer(window,cx),
            NativeWebviewOwnerSelection::Independent{chat_id,..}
                if &self.active==chat_id&&self.conversations.get(chat_id).is_some_and(|c|c.independent)=>self.ensure_prompt_draft(window,cx),
            _=>{},
        }
    }
    /// A real review may arise after an admitted prompt. The physical host
    /// must reveal the actual native modal/banner, not approve it or leave
    /// that owner waiting behind a visible WebView. This is read-only.
    pub(crate) fn webview_requires_native_attention(&self)->bool{
        self.config_open||!self.auth_pending.is_empty()||self.review.is_some()||self.active_launch_review()
            ||self.grant_review.is_some()||self.workspace_policy_open.is_some()
            ||self.workspace_reviews.has_pending()||self.webview_lifecycle_attention()||self.webview_secret_attention()
            ||self.conversations.get(&self.active).is_some_and(|c|c.xml_pending.is_some()||c.xml_result.is_some())
            ||self.scheduler_ui.review.is_some()||self.scheduler_ui.grant_form.is_some()||self.scheduler_ui.grant_review.is_some()
    }
}
fn input_for(agent:&AgentWindow,actor:&Actor)->Option<Entity<InputState>>{
    match actor{
        Actor::Research{stamp,..} if stamp.main=>agent.scheduler_ui.native_owner.main_input.clone(),
        Actor::Research{..}=>agent.scheduler_ui.native_owner.manual_input.as_ref().map(|(_,_,_,input)|input.clone()),
        Actor::Independent(stamp)=>agent.conversations.get(&stamp.id).map(|c|c.composer.clone()),
        Actor::IndependentDisconnected(_)|Actor::Task(_)=>None,
    }
}
fn perform(agent:&mut AgentWindow,held:Observed,operation:NativeWebviewOwnerOperation,text:Option<String>,choice:Option<u64>,connect_closed:Option<Rc<Cell<bool>>>,review_lifetime:Rc<dyn Fn()->bool>,window:&mut Window,cx:&mut Context<AgentWindow>)->Result<NativeWebviewActionOutcome>{
    use NativeWebviewOwnerOperation as Op;use NativeWebviewActionOutcome as Outcome;
    match (&held.actor,operation){
        (Actor::Research{stamp,control:None},Op::Connect)=>{
            // Existing reviewed native launcher, including exact role,
            // profile, negotiated transport, prompt and actual owner modal.
            agent.open_native_launch_with_closed(stamp,window,cx,Some(connect_closed.context("Native connect review receipt missing")?))?;Ok(Outcome::ReviewOpened)
        }
        (Actor::Research{control:Some(stamp),..},Op::Send)=>{
            let input=input_for(agent,&held.actor).context("Owner composer unavailable")?;let text=text.context("Owner input missing")?;
            anyhow::ensure!(draft_compatible(input.read(cx).value().as_ref(),&text),"Native draft changed");
            if input.read(cx).value().is_empty(){input.update(cx,|v,cx|v.set_value(text.clone(),window,cx));}
            agent.native_owner_submit(stamp,NativeComposerIntent::Send,window,cx)?;
            // Existing submit clears only after actual admitted turn. For the
            // Coordinator it also retains the exact local visible turn; the
            // manual path reports archive failure rather than clear+success.
            let admitted=input.read(cx).value().is_empty()&&(!stamp.selection.main||
                agent.scheduler_ui.native_owner.main_live_human.as_ref().is_some_and(|(epoch,turn,_)|epoch==&stamp.epoch&&*turn>0));
            Ok(if admitted{Outcome::PromptAdmitted}else{Outcome::Unknown})
        }
        (Actor::Research{control:Some(stamp),..},Op::Stop)=>{
            agent.native_owner_submit(stamp,NativeComposerIntent::Cancel,window,cx)?;Ok(Outcome::Requested)
        }
        (Actor::Research{control:Some(stamp),..},Op::Close)=>{
            agent.native_owner_close(stamp)?;Ok(Outcome::Requested)
        }
        (Actor::Task(binding),Op::ReviewTask) if binding.run.is_none()=>{
            // Use the already persisted, unchanged selected task instruction;
            // existing native dialog still prepares and reviews the launch, no
            // automatic grant or hidden prompt edit.
            anyhow::ensure!(agent.scheduler_ui.input_binding().as_ref()==Some(binding)&&agent.scheduler_ui.selected_ready(),"Task view changed");
            agent.task_attempt_dialog(false,window,cx)?;Ok(Outcome::ReviewOpened)
        }
        (Actor::Task(binding),Op::CancelTask)=>{
            anyhow::ensure!(agent.scheduler_ui.input_binding().as_ref()==Some(binding),"Task attempt changed");
            agent.task_cancel_active(&binding.task_id,binding.run.as_deref().context("No active task attempt")?)?;
            Ok(Outcome::Requested)
        }
        (Actor::IndependentDisconnected(stamp),Op::Connect)=>{
            agent.open_independent_native_picker(held.selected.clone(),stamp.clone(),review_lifetime,connect_closed.context("Native chooser receipt missing")?,window,cx)?;
            Ok(Outcome::ReviewOpened)
        }
        (Actor::Independent(stamp),Op::Send)=>{
            let input=input_for(agent,&held.actor).context("Independent composer unavailable")?;let text=text.context("Owner input missing")?;
            anyhow::ensure!(draft_compatible(input.read(cx).value().as_ref(),&text),"Native draft changed");
            let prior=agent.conversations.get(&stamp.id).context("Independent conversation unavailable")?.messages.len();
            if input.read(cx).value().is_empty(){input.update(cx,|v,cx|v.set_value(&text,window,cx));}
            // The ordinary existing handler applies exact owner workspace
            // lease, prompt masking, actual SessionManager send and catalog
            // history persistence. No additional grant or attachment here.
            agent.send(window,cx)?;
            let c=agent.conversations.get(&stamp.id).context("Independent conversation changed")?;
            let admitted=input.read(cx).value().is_empty()&&c.busy&&c.turn.is_some()&&c.messages.len()==prior+1;
            Ok(if admitted{Outcome::PromptAdmitted}else{Outcome::Unknown})
        }
        (Actor::Independent(stamp),Op::ChooseModel|Op::ChooseThinking)=>{
            let (option,value)=selected_configuration(&held.configuration,operation,choice).context("Native configuration choice changed")?;
            let status=agent.manager.try_observed_status(&stamp.id).context("Live configuration unavailable")?;
            anyhow::ensure!(agent.active==stamp.id&&status.local_id==stamp.id&&status.session_epoch==stamp.epoch&&status.binding==stamp.binding&&status.config_revision==stamp.config_revision
                &&exact_config_choices(&status,&agent.manager.result_guard())==held.configuration,"Live configuration changed");
            // Existing actor validates Ready, current config revision and
            // advertised option/value under its own lock. Success only means
            // request queued, not model change acknowledged by provider.
            let result=agent.manager.set_config_option(&stamp.id,stamp.config_revision,option,value);
            let admitted=result.is_ok();agent.report_live_action(&stamp.id,result,cx);
            Ok(if admitted{Outcome::Requested}else{Outcome::Unknown})
        }
        (Actor::Independent(_),Op::Stop)=>{agent.cancel()?;Ok(Outcome::Requested)}
        (Actor::Independent(_),Op::Close)=>{agent.disconnect()?;Ok(Outcome::Requested)}
        _=>Ok(Outcome::Unknown),
    }
}


// Actual compact owned chooser for the existing disconnected independent
// conversation. Same real AgentPickerChoice source and existing reviewed
// launch preparation; no model/profile identity crosses the WebView wire.
#[derive(Clone)]
enum IndependentPickerChoice{Profile(AgentProfile),Configure}
struct IndependentNativePicker{
    owner:crate::owned_dialog::DialogOwner<AgentWindow>,choices:Vec<IndependentPickerChoice>,
    decision:Rc<std::cell::RefCell<Option<IndependentPickerChoice>>>,registered:bool,
}
impl IndependentNativePicker{
    fn choose(&self,choice:Option<IndependentPickerChoice>,window:&mut Window,cx:&mut Context<Self>){
        if !self.owner.is_current(cx)||self.decision.borrow().is_some()||choice.is_some()&&!self.registered{return}
        *self.decision.borrow_mut()=choice;
        let decision=self.decision.clone();
        window.defer(cx,move|window,cx|{
            if crate::owned_dialog::prepare_child_close(window,cx){window.remove_window();}
            else{decision.borrow_mut().take();}
        });
    }
}
impl Render for IndependentNativePicker{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let enabled=self.registered&&self.owner.is_current(cx)&&self.decision.borrow().is_none();
        div().size_full().min_h_0().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().text_sm().child(i18n::text("agent.choose")))
            .child(div().id("native-independent-picker-choices").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                .children(self.choices.iter().cloned().enumerate().map(|(i,choice)|{
                    let label=match &choice{IndependentPickerChoice::Profile(p)=>approval_visible(&p.name),IndependentPickerChoice::Configure=>i18n::compact("agent.add-agent").to_owned()};
                    Button::new(("native-independent-choice",i)).small().ghost().w_full().label(label).disabled(!enabled)
                        .on_click(cx.listener(move|this,_,window,cx|this.choose(Some(choice.clone()),window,cx)))
                })))
            .child(div().flex().justify_end().child(button("native-independent-picker-cancel",i18n::action("agent.cancel"))
                .on_click(cx.listener(|this,_,window,cx|this.choose(None,window,cx)))))
    }
}
impl AgentWindow{
    fn open_independent_native_picker(&mut self,selected:NativeWebviewOwnerSelection,expected:IndependentIdle,current:Rc<dyn Fn()->bool>,
        closed:Rc<Cell<bool>>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(current()&&observe(self,&selected,cx).is_some_and(|view|view.actor==Actor::IndependentDisconnected(expected.clone())&&view.rights.can_connect),"Native independent chooser unavailable");
        self.reload()?;
        // Original picker order, only profiles that the ordinary independent
        // launch path can actually review. Add/Cancel are the same native
        // actions; no automatic default or suggested profile selection.
        let choices=agent_picker_choices(&self.registry).into_iter().filter_map(|choice|match choice{
            AgentPickerChoice::Profile{id,no_fixed_cwd:true,..}=>self.registry.profiles.iter().find(|p|p.id==id&&p.enabled&&p.cwd.is_none()).cloned().map(IndependentPickerChoice::Profile),
            AgentPickerChoice::Configure=>Some(IndependentPickerChoice::Configure),_=>None,
        }).collect::<Vec<_>>();
        anyhow::ensure!(current(),"Native independent chooser owner changed");
        let decision=Rc::new(std::cell::RefCell::new(None));
        let spec=crate::owned_dialog::DialogSpec::new(i18n::text("agent.choose"),420.,340.).min_size(320.,240.);
        crate::owned_dialog::open(window,cx,spec,move|owner,_window,cx|{
            let receipt=decision.clone();
            let registered=owner.on_closed(cx,move|parent,window,cx|{
                // Actual child close; the previous physical WebView route
                // is intentionally revoked during native review. The exact
                // same native owner root lifetime, live held presence, DB
                // revision and disconnected manager state are re-observed.
                closed.set(true);
                let Some(choice)=receipt.borrow_mut().take()else{return};
                let result=(||{
                    anyhow::ensure!(current()&&observe(parent,&selected,cx).is_some_and(|view|view.actor==Actor::IndependentDisconnected(expected.clone())&&view.rights.can_connect),"Native independent chooser changed");
                    match choice{
                        IndependentPickerChoice::Profile(profile)=>{
                            anyhow::ensure!(current(),"Native independent chooser owner changed");
                            parent.reviewed_history=None;parent.test_review=false;
                            parent.review_profile_inner_exact(&profile.id,None,Some(&profile))?;
                            parent.native_webview_independent_approval=Some(IndependentApproval{selected,expected,current});
                            Ok(())
                        }
                        IndependentPickerChoice::Configure=>open_agent_add_owned(parent.library_root.clone(),window,cx),
                    }
                })();
                parent.report(result,cx);
            }).is_ok();
            IndependentNativePicker{owner,choices,decision,registered}
        })?;Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn returned_independent_reconnect_stamp_distinguishes_actor_epoch_and_config(){
        let binding=SessionBinding{profile_id:"fixture".into(),profile_revision:1,executable_sha256:"a".repeat(64),
            auxiliary_fingerprint:None,cwd_fingerprint:None,managed:None};
        let old=ReturnedIndependentActor{binding,epoch:"first".into(),phase:SessionPhase::Closed,completed_turn:Some(3),config_revision:2};
        assert!(old==old.clone());
        let mut replacement=old.clone();replacement.epoch="second".into();assert!(old!=replacement);
        let mut changed=old.clone();changed.config_revision+=1;assert!(old!=changed);
        let mut changed=old.clone();changed.completed_turn=Some(4);assert!(old!=changed);
        let mut changed=old.clone();changed.phase=SessionPhase::Failed;assert!(old!=changed);
    }
    #[test]
    fn native_navigation_ticket_cannot_reopen_after_retirement(){
        let first=Rc::new(Cell::new(true));let observed=first.clone();
        let source=Rc::new(Cell::new(true));let owner=source.clone();
        let pending:Rc<dyn Fn()->bool>=Rc::new(move||observed.get()&&owner.get());
        let mut slot=Some(first);
        assert!(pending());retire_navigation(&mut slot);assert!(!pending());assert!(slot.is_none());
        slot=Some(Rc::new(Cell::new(true)));source.set(false);source.set(true);
        assert!(!pending(),"old ticket cannot become live after a new route");
    }
    #[test]
    fn display_only_runtime_updates_never_rearm_consumed_native_action(){
        let stamp=NativeSelectionStamp{root:"private".into(),project:"project".into(),generation:1,main:true,task:None};
        let selected=NativeWebviewOwnerSelection::Coordinator{root:"private".into(),project_id:"project".into(),generation:1,conversation_id:Some("actor".into()),main_revision:Some(2)};
        let mut telemetry=NativeMainTelemetry{runtime_revision:3,rounds:Some(0),tool_calls:Some(2),config_revision:1,config_pending:false,
            model:Some("GPT 6.3".into()),effort:Some("High".into()),context_tier:None,output_tier:None,
            context:None,capabilities:None,quota:None,cache_warning:false,average_wall_tps:None};
        let mut observed=Observed{selected,library:"private".into(),kind:NativeWebviewOwnerKind::Coordinator,
            actor:Actor::Research{stamp,control:None},rights:Rights{can_send:true,..Default::default()},telemetry:Some(telemetry.clone()),configuration:vec![]};
        let mut gate=OnceView::default();let revision=gate.issue(observed.clone()).unwrap();
        let display=NativeTaskDisplay::from_telemetry(revision,&telemetry);
        let wire=serde_json::to_value(&display).unwrap();assert_eq!(wire["runtimeRevision"],"3");assert_eq!(wire["rounds"],0);
        assert!(wire.get("context").is_none()&&wire.get("profileId").is_none()&&wire.get("averageWallTps").is_none());
        let wrapper=NativeWebviewOwnerProjection{revision,kind:NativeWebviewOwnerKind::Coordinator,rights:observed.rights,display:Some(display),capability_directory:None,configuration:None};
        assert_eq!(serde_json::to_value(wrapper).unwrap().as_object().unwrap().len(),8);
        assert!(gate.claim(revision,&observed).is_some());
        telemetry.runtime_revision=4;telemetry.rounds=Some(1);telemetry.model=Some("private sk-secret".into());observed.telemetry=Some(telemetry.clone());
        assert!(gate.issue(observed).is_none(),"telemetry alone cannot rearm consumed rights");
        assert!(NativeTaskDisplay::from_telemetry(revision,&telemetry).model.is_none());
    }
    #[test]
    fn owner_action_wire_cannot_name_authority_or_smuggle_text(){
        let decode=|v:&str|NativeWebviewOwnerIntent::decode(v.as_bytes());
        assert!(decode(r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"Exact visible owner input 中文"}"#).is_ok());
        assert!(decode(r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"stop"}"#).is_ok());
        assert!(decode(r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"review_task"}"#).is_ok());
        for raw in [
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"/newtask"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"   "}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"x","profileId":"secret"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"x","projectId":"foreign"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"x","ownerCookie":7}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"x","epoch":"foreign"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"send","text":"x","revision":8}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"stop","text":null}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"stop","text":"send this"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":9007199254740992,"operation":"stop"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"queue"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"set_profile"}"#,
            r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"approve"}"#,
        ]{assert!(decode(raw).is_err(),"{raw}")}
        assert!(!draft_compatible("existing unsent owner draft","different input"));
        assert!(draft_compatible("","real input"));assert!(draft_compatible("same","same"));
        let pending=Rights{can_review_task:true,..Default::default()};let running=Rights{can_cancel_task:true,..Default::default()};
        assert!(!decode(r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"review_task"}"#).unwrap().live_prompt_control());
        assert!(decode(r#"{"version":1,"type":"nativeOwner.intent","revision":7,"operation":"stop"}"#).unwrap().live_prompt_control());
        let projected=NativeWebviewOwnerProjection{revision:7,kind:NativeWebviewOwnerKind::Coordinator,display:None,capability_directory:None,configuration:None,
            rights:Rights{can_connect:true,can_send:true,can_stop:true,can_close:true,can_review_task:true,can_cancel_task:true}}.live_prompt_only();
        assert_eq!(projected.rights,Rights{can_send:true,can_stop:true,can_close:true,..Default::default()});
        assert!(pending.permits(NativeWebviewOwnerOperation::ReviewTask)&&!pending.permits(NativeWebviewOwnerOperation::Send));
        assert!(running.permits(NativeWebviewOwnerOperation::CancelTask)&&!running.permits(NativeWebviewOwnerOperation::Send)&&!running.permits(NativeWebviewOwnerOperation::Stop));
    }
    #[test]
    fn capability_observations_do_not_rearm_action_and_distinguish_empty_from_unavailable(){
        let mut directory=CapabilityDirectoryWitness::default();let mut actions=OnceView::default();
        let revision=actions.issue("same action").unwrap();
        assert!(directory.issue(revision,None).is_none());
        let empty=directory.issue(revision,Some(vec![])).unwrap();
        assert_eq!(directory.issue(revision,Some(vec![])),Some(empty.clone()));
        let row=NativeCapabilityRow{kind:"skill",title:"Review".into(),description:"Frozen reviewed skill".into(),loaded:false};
        let next=directory.issue(revision,Some(vec![row.clone()])).unwrap();assert!(next.observation>empty.observation);
        assert!(directory.issue(revision,None).is_none());
        let restored=directory.issue(revision,Some(vec![row])).unwrap();assert!(restored.observation>next.observation);
        assert!(actions.claim(revision,&"same action").is_some());
        assert!(actions.issue("same action").is_none());
        let wire=serde_json::to_value(restored).unwrap();
        assert_eq!(wire.as_object().unwrap().len(),3);assert_eq!(wire["rows"][0].as_object().unwrap().len(),4);
    }
    #[test]
    fn configuration_selects_only_held_public_slot_and_does_not_reuse_selected_or_expose_values(){
        use NativeWebviewOwnerOperation::*;
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        assert!(config_label("opaque-hidden-id","opaque-hidden-id","model",&guard).is_none());
        assert!(config_label("GPT 6.3","opaque-private-model-id","model",&guard).is_some());
        let group=HeldConfigGroup{public:NativeConfigGroup{kind:"model",current_label:"GPT 6.3".into(),choices:vec![
            NativeConfigChoice{slot:1,label:"GPT 6.3".into(),selected:true},NativeConfigChoice{slot:2,label:"Claude Sonnet".into(),selected:false}]},
            option:"private-provider-option".into(),values:vec![ConfigValue::Select("private-model-a".into()),ConfigValue::Select("private-model-b".into())]};
        let groups=vec![group.clone()];
        assert!(selected_configuration(&groups,ChooseModel,Some(1)).is_none());assert!(selected_configuration(&groups,ChooseThinking,Some(2)).is_none());
        assert_eq!(selected_configuration(&groups,ChooseModel,Some(2)),Some(("private-provider-option",ConfigValue::Select("private-model-b".into()))));
        let wire=serde_json::to_string(&NativeOwnerConfiguration{revision:1,groups:vec![group.public]}).unwrap();
        assert!(!wire.contains("private-"));assert!(wire.contains("Claude Sonnet"));
        let parsed=NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":1,"operation":"choose_model","choice":2}"#).unwrap();
        assert!(parsed.live_configuration_control()&&parsed.live_or_connect_review()&&!parsed.live_prompt_control());
        assert!(NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":1,"operation":"choose_model","choice":2,"value":"private"}"#).is_err());
        assert!(NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":1,"operation":"choose_thinking","choice":null}"#).is_err());
    }
    #[test]
    fn connection_review_entry_and_actual_close_rearm_only_same_selection(){
        let connect=NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":2,"operation":"connect"}"#).unwrap();
        assert!(connect.live_or_connect_review()&&!connect.live_prompt_control());
        assert!(NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":2,"operation":"connect","text":"approve"}"#).is_err());
        let cancel=NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":2,"operation":"cancel_task"}"#).unwrap();
        assert!(!cancel.live_or_connect_review());
        let rights=Rights{can_connect:true,can_review_task:true,can_cancel_task:true,..Default::default()};
        assert!(NativeWebviewOwnerProjection{revision:2,kind:NativeWebviewOwnerKind::Coordinator,rights,display:None,capability_directory:None,configuration:None}.live_with_connect_review().rights.can_connect);
        assert!(NativeWebviewOwnerProjection{revision:2,kind:NativeWebviewOwnerKind::Independent,rights,display:None,capability_directory:None,configuration:None}.live_with_connect_review().rights.can_connect);
        let invalid=Rights{can_connect:true,can_send:true,..Default::default()};
        assert!(!NativeWebviewOwnerProjection{revision:3,kind:NativeWebviewOwnerKind::Independent,rights:invalid,display:None,capability_directory:None,configuration:None}.live_with_connect_review().rights.can_connect);
        let first=NativeWebviewOwnerSelection::Coordinator{root:"p".into(),project_id:"p".into(),generation:1,conversation_id:Some("one".into()),main_revision:Some(1)};
        let other=NativeWebviewOwnerSelection::Coordinator{root:"p".into(),project_id:"p".into(),generation:1,conversation_id:Some("two".into()),main_revision:Some(1)};
        let closed=Rc::new(Cell::new(false));let mut slot=Some(ConnectReviewSettlement{selected:first.clone(),closed:closed.clone()});
        assert!(!take_closed_connect_review(&mut slot,&first));assert!(slot.is_some());
        closed.set(true);assert!(!take_closed_connect_review(&mut slot,&other));assert!(slot.is_none());
        let closed=Rc::new(Cell::new(true));let mut slot=Some(ConnectReviewSettlement{selected:first.clone(),closed});
        assert!(take_closed_connect_review(&mut slot,&first));assert!(!take_closed_connect_review(&mut slot,&first));
    }
    #[test]
    fn exact_once_view_retired_actor_invalidation_and_no_replay(){
        // Pure latch only. The actual production bridge below invokes the
        // existing typed AgentWindow/StudyRunner handlers, not these values.
        let mut views=OnceView::<(&str,u64)>::default();
        let a=("actor1",10);let b=("actor2",10);let changed=("actor1",11);
        let v=views.issue(a).unwrap();assert_eq!(views.issue(a),Some(v));
        assert!(views.claim(v,&b).is_none(),"wrong actor does not consume actual current review");
        assert_eq!(views.claim(v,&a),Some(a));assert!(views.claim(v,&a).is_none());
        assert!(views.issue(a).is_none(),"same consumed view cannot auto-replay uncertainty");
        let replacement=views.issue(b).unwrap();assert!(replacement>v);
        assert!(views.issue(a).is_none(),"old consumed actor still not reissued");
        assert!(views.claim(replacement,&b).is_none(),"intervening view retires previous exact receipt");
        let new=views.issue(changed).unwrap();assert!(new>replacement);
        assert!(views.claim(v,&changed).is_none());assert_eq!(views.claim(new,&changed),Some(changed));
        // Only native explicit navigation/action-settlement may rearm. The
        // next view still advances; old action messages cannot be replayed.
        views.rearm();let refreshed=views.issue(changed).unwrap();assert!(refreshed>new);
        views.retire();assert!(views.claim(refreshed,&changed).is_none());assert!(views.issue(changed).is_none());
        let mut exhausted=OnceView::default();exhausted.revision=MAX_REVISION;assert!(exhausted.issue(a).is_none());assert!(exhausted.retired);
    }
}
