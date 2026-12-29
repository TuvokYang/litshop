//! Concurrent, independently attached ACP conversations. A worker owns its
//! child and isolated workspace. No automatic context transfer or replay.
use crate::acp::{AcpAttach,AcpAuthMethod,AcpClient,AcpConfigChoice,AcpEvent,AcpSessionSetup,CancelHandle,PromptResult};
use crate::agent_profiles::{AgentLaunchReview,ConfigValue};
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
    fn validate(&self)->Result<()>{
        ensure!(valid_id(&self.profile_id)&&self.profile_revision>0&&self.executable_sha256.len()==64&&self.executable_sha256.bytes().all(|b|b.is_ascii_hexdigit()),"invalid profile binding");
        ensure!(self.auxiliary_fingerprint.as_ref().is_none_or(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),"invalid auxiliary launch fingerprint");
        ensure!(self.cwd_fingerprint.as_ref().is_none_or(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),"invalid working directory fingerprint");
        if let Some(proof)=&self.managed{proof.validate()?;ensure!(self.cwd_fingerprint.is_none(),"managed history cannot claim fixed cwd");}
        Ok(())
    }
}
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
    pub truncated:bool,pub turns:Vec<SavedTurn>,
}
impl SavedConversation{
    fn validate(&self)->Result<()>{
        self.binding.validate()?;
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
    pub label:String,
    pub current:ConfigValue,
    pub values:Vec<(ConfigValue,String)>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct NegotiatedCapabilities {
    pub protocol_version:u32,
    pub native_research:bool,
    pub system_prompt:bool,
    pub load:bool,
    pub resume:bool,
    pub option_defaults:bool,
    pub auth_method_count:usize,
    pub options:Vec<AgentOptionView>,
    pub current_model:Option<String>,
    pub current_mode:Option<String>,
}
fn bounded_label(v:&Value)->Option<String>{
    v.as_str().filter(|s|!s.is_empty()&&s.len()<=256&&!s.chars().any(char::is_control)).map(str::to_owned)
}
fn select_values(v:&Value,depth:usize,out:&mut Vec<(ConfigValue,String)>)->Option<()>{
    if depth>4{return None;}
    for row in v.as_array()?.iter(){
        if let Some(nested)=row.get("options"){select_values(nested,depth+1,out)?;continue;}
        let value=ConfigValue::Select(bounded_label(&row["value"])?);
        let name=bounded_label(&row["name"])?;
        if out.len()>=64||out.iter().any(|(v,_)|v==&value){return None;}
        out.push((value,name));
    }
    Some(())
}
impl NegotiatedCapabilities {
    fn from_attach(caps:&Value,state:&Value,auth_method_count:usize)->Self{
        let enabled=|path:&str|caps.pointer(path).is_some_and(|x|x.is_object()||x==true);
        let mut options=Vec::new();
        if let Some(rows)=state["configOptions"].as_array().filter(|rows|rows.len()<=32){
            for row in rows{
                let Some(id)=bounded_label(&row["id"])else{continue};
                // Ambiguous IDs never provide editable options.
                if rows.iter().filter(|r|r["id"].as_str()==Some(id.as_str())).count()!=1{continue;}
                let label=bounded_label(&row["name"]).unwrap_or_else(||id.clone());
                let (current,values)=match row["type"].as_str(){
                    Some("select")=>{
                        let Some(value)=bounded_label(&row["currentValue"])else{continue};
                        let current=ConfigValue::Select(value);
                        let mut values=Vec::new();
                        if select_values(&row["options"],0,&mut values).is_none()||!values.iter().any(|(v,_)|v==&current){continue;}
                        (current,values)
                    }
                    Some("boolean")=>{
                        let Some(cur)=row["currentValue"].as_bool()else{continue};
                        (ConfigValue::Boolean(cur),vec![(ConfigValue::Boolean(true),"true".into()),(ConfigValue::Boolean(false),"false".into())])
                    }
                    _=>continue
                };
                options.push(AgentOptionView{id,label,current,values});
            }
        }
        Self{protocol_version:1,
            native_research:caps.get("_meta").and_then(|m|m.get(crate::acp::RESEARCH_EXTENSION))==Some(&serde_json::json!({"version":1})),
            system_prompt:caps.pointer("/sessionCapabilities/systemPrompt").is_some_and(Value::is_object),
            load:enabled("/loadSession"),resume:enabled("/sessionCapabilities/resume"),
            option_defaults:enabled("/sessionCapabilities/options"),auth_method_count,
            options,current_model:bounded_label(&state["models"]["currentModelId"]),
            current_mode:bounded_label(&state["modes"]["currentModeId"])}
    }
}
#[derive(Clone,Debug)]
pub struct SessionStatus{pub local_id:String,pub binding:SessionBinding,pub phase:SessionPhase,pub active_turn:Option<u64>,pub completed_turn:Option<u64>,pub remote_id:Option<String>,pub error:Option<String>,pub updates_truncated:bool,pub negotiated:Option<Arc<NegotiatedCapabilities>>}
#[derive(Clone,Debug)]
pub struct SessionUpdate{pub local_id:String,pub turn:Option<u64>,pub event:AcpEvent}
struct State{
    status:SessionStatus,cancel:Option<CancelHandle>,cancel_requested:bool,next_turn:u64,
    // Only in-memory, not included in SessionStatus, saved history or updates.
    fallback_prompt:Option<String>,
    history:VecDeque<SavedTurn>,history_truncated:bool,last_turn:Option<SavedTurn>,
    updates:VecDeque<SessionUpdate>,update_bytes:usize,
    #[cfg(target_os="linux")] verification_job:Option<Arc<VerificationJobState>>,
}
impl State{
    fn event(&mut self,turn:Option<u64>,event:AcpEvent){
        let size=serde_json::to_vec(&event).map(|b|b.len()).unwrap_or(usize::MAX);
        if self.updates.len()>=MAX_EVENTS||size>MAX_EVENT_BYTES.saturating_sub(self.update_bytes){self.status.updates_truncated=true;return;}
        self.update_bytes+=size;
        self.updates.push_back(SessionUpdate{local_id:self.status.local_id.clone(),turn,event});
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
enum Command{Turn{turn:u64,text:String,wire:Option<String>},Close,
    #[cfg(target_os="linux")] Verification(VerificationCommand),
}
struct Entry{shared:Arc<Mutex<State>>,tx:mpsc::SyncSender<Command>,worker:thread::JoinHandle<()>,
    #[cfg(target_os="linux")] guard:std::sync::Weak<LaunchGuard>,
}
#[derive(Default)]
pub struct SessionManager{entries:BTreeMap<String,Entry>}
impl SessionManager{
    pub fn new()->Self{Self::default()}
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
    fn open(&mut self,local_id:String,binding:SessionBinding,review:AgentLaunchReview,attach:AcpAttach,saved:Option<SavedConversation>,setup:AcpSessionSetup,approved:bool,auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static,guard:LaunchGuard)->Result<()>{
        ensure!(approved,"explicit native trust and session approval required");
        binding.validate()?;ensure!(valid_id(&local_id)&&self.entries.len()<MAX_SESSIONS&&!self.entries.contains_key(&local_id),"conversation ID or capacity invalid");
        let history=saved.as_ref().map(|h|h.turns.clone()).unwrap_or_default();
        let next_turn=history.last().map_or(1,|t|t.turn.saturating_add(1));
        ensure!(next_turn<u64::MAX,"conversation turn limit");
        let shared=Arc::new(Mutex::new(State{status:SessionStatus{local_id:local_id.clone(),binding,phase:SessionPhase::Opening,active_turn:None,completed_turn:history.last().map(|t|t.turn),remote_id:None,error:None,updates_truncated:false,negotiated:None},cancel:None,cancel_requested:false,next_turn,fallback_prompt:None,last_turn:history.last().cloned(),history:history.into(),history_truncated:saved.as_ref().is_some_and(|h|h.truncated),updates:VecDeque::new(),update_bytes:0,#[cfg(target_os="linux")] verification_job:None}));
        let (tx,rx)=mpsc::sync_channel(1);
        let worker_state=shared.clone();
        let guard=Arc::new(guard);
        #[cfg(target_os="linux")] let weak_guard=Arc::downgrade(&guard);
        let worker=thread::Builder::new().name("lit-acp-conversation".into()).spawn(move||{
            let work=(||->Result<()>{
                guard.verify(&review)?;
                ensure!(setup.session_authorized(),"Reviewed research session authority unavailable");
                if worker_state.lock().unwrap().status.phase==SessionPhase::Closing{return Ok(())}
                let mut client=AcpClient::spawn_reviewed(&review,approved)?;
                {let mut s=worker_state.lock().unwrap();if s.status.phase==SessionPhase::Closing{return Ok(())}s.cancel=Some(client.cancel_handle());}
                client.initialize()?;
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
                    if attached.replay_truncated{s.status.updates_truncated=true;}for event in attached.replay{s.event(None,event);}}
                while let Ok(command)=rx.recv(){
                    match command{
                        Command::Close=>break,
                        #[cfg(target_os="linux")] Command::Verification(job)=>{job(&guard,&worker_state);if worker_state.lock().unwrap().status.phase==SessionPhase::Closing{break;}},
                        Command::Turn{turn,text,wire}=>{
                            let cb=worker_state.clone();
                            let compatibility=wire.is_some();
                            let wire_text=wire.as_deref().unwrap_or(&text);
                            let result=guard.verify(&review).and_then(|_|client.prompt_with_events(&id,wire_text,move|event|{
                                // The explicit user text already exists in the
                                // local transcript. Do not render an ACP echo
                                // of the compatibility envelope as user text.
                                if compatibility&&matches!(&event,AcpEvent::UserText{..}){return;}
                                let mut s=cb.lock().unwrap();if s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn){s.event(Some(turn),event);}
                            }));
                            let mut s=worker_state.lock().unwrap();
                            s.cancel=Some(client.cancel_handle());
                            s.status.active_turn=None;
                            if s.status.phase==SessionPhase::Closing{break;}
                            match result{Ok(result)=>{let terminal=result.stop_reason=="reference_committed";s.finish(turn,text,result);if terminal{s.status.phase=SessionPhase::Closed;break;}},Err(_)=>{s.status.error=Some("ACP turn failed; reconnect explicitly".into());s.status.phase=SessionPhase::Failed;break;}}
                            if s.status.phase==SessionPhase::Closing{break;}s.status.phase=SessionPhase::Ready;
                        }
                    }
                }
                Ok(())
            })();
            let mut s=worker_state.lock().unwrap();s.cancel=None;s.fallback_prompt=None;s.status.active_turn=None;
            if s.status.phase==SessionPhase::Closing{s.status.phase=SessionPhase::Closed;}
            else if work.is_err(){s.status.error=Some("ACP process or session attach failed".into());s.status.phase=SessionPhase::Failed;}
            else if s.status.phase!=SessionPhase::Failed{s.status.phase=SessionPhase::Closed;}
        })?;
        self.entries.insert(local_id,Entry{shared,tx,worker,#[cfg(target_os="linux")] guard:weak_guard});Ok(())
    }
    // Owner-only local verification. No RPC, no extra lease, no process
    // spawn. Holding the conversation state prevents another turn/close
    // during the bounded exact hash review. A dead worker cannot renew it.
    #[cfg(target_os="linux")]
    fn with_managed_verification<T>(&self,id:&str,op:impl FnOnce(&crate::managed_workspace::ManagedLease,&AgentLaunchReview)->Result<T>)->Result<T>{
        let entry=self.entries.get(id).context("unknown conversation")?;
        let state=entry.shared.lock().map_err(|_|anyhow::anyhow!("conversation lock unavailable"))?;
        ensure!(state.status.phase==SessionPhase::Ready && state.status.active_turn.is_none() && state.verification_job.is_none() && !entry.worker.is_finished(),"managed conversation not ready");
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
        ensure!(state.status.phase==SessionPhase::Ready&&state.verification_job.is_none(),"managed conversation not ready");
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
        ensure!(s.status.phase==SessionPhase::Ready&&s.status.active_turn.is_none()&&s.status.binding.managed.is_some()&&s.verification_job.is_none()&&!entry.worker.is_finished(),"managed conversation not ready");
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
    /// Send reviewed user text. Only if explicitly reviewed at attach, and
    /// only once for an agent without systemPrompt support, add the approved
    /// compatibility host-instructions envelope. Never add library data or
    /// prior conversation automatically. UI must review any source excerpts.
    pub fn send(&self,id:&str,text:String,explicit_send_approved:bool)->Result<u64>{
        ensure!(explicit_send_approved&&!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"explicit bounded turn approval required");
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.status.phase==SessionPhase::Ready,"conversation is not ready");
        #[cfg(target_os="linux")] ensure!(s.verification_job.is_none(),"verification in progress");
        let turn=s.next_turn;ensure!(turn<u64::MAX,"conversation turn limit");
        let wire=s.fallback_prompt.as_deref().map(|p|fallback_wire(p,&text)).transpose()?;
        s.next_turn+=1;s.cancel_requested=false;s.status.phase=SessionPhase::Running;s.status.active_turn=Some(turn);
        if entry.tx.try_send(Command::Turn{turn,text,wire}).is_err(){s.status.phase=SessionPhase::Failed;s.status.active_turn=None;anyhow::bail!("conversation worker unavailable");}
        // Consume on accepted enqueue even if cancellation races delivery:
        // never retry an instruction after an uncertain send.
        s.fallback_prompt=None;
        Ok(turn)
    }
    pub fn cancel(&self,id:&str,turn:u64)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        ensure!(s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(turn),"stale cancellation");
        s.cancel_requested=true;
        s.cancel.as_ref().context("cancel unavailable")?.cancel();Ok(())
    }
    pub fn close(&self,id:&str)->Result<()>{
        let entry=self.entries.get(id).context("unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        if matches!(s.status.phase,SessionPhase::Closed|SessionPhase::Failed){return Ok(())}
        #[cfg(target_os="linux")] if let Some(job)=&s.verification_job{job.cancel();}
        s.cancel_requested=true;s.status.phase=SessionPhase::Closing;if let Some(handle)=&s.cancel{handle.cancel();}
        let _=entry.tx.try_send(Command::Close);Ok(())
    }
    /// Only remove a returned worker, never join a running child on UI thread.
    pub fn forget_closed(&mut self,id:&str)->Result<()>{
        let e=self.entries.get(id).context("unknown conversation")?;ensure!(e.worker.is_finished(),"conversation worker still active");
        let e=self.entries.remove(id).unwrap();let _=e.worker.join();Ok(())
    }
    pub fn status(&self,id:&str)->Option<SessionStatus>{self.entries.get(id).map(|e|e.shared.lock().unwrap().status.clone())}
    pub fn drain_updates(&self,id:&str)->Result<Vec<SessionUpdate>>{
        let e=self.entries.get(id).context("unknown conversation")?;let mut s=e.shared.lock().unwrap();s.update_bytes=0;Ok(s.updates.drain(..).collect())
    }
    pub fn last_turn(&self,id:&str)->Option<SavedTurn>{self.entries.get(id).and_then(|e|e.shared.lock().unwrap().last_turn.clone())}
    pub fn history(&self,id:&str)->Result<SavedConversation>{
        let e=self.entries.get(id).context("unknown conversation")?;let s=e.shared.lock().unwrap();
        let out=SavedConversation{format:if s.status.binding.managed.is_some(){MANAGED_HISTORY_FORMAT}else{HISTORY_FORMAT},local_id:id.into(),binding:s.status.binding.clone(),remote_id:s.status.remote_id.clone().context("session not attached")?,truncated:s.history_truncated,turns:s.history.iter().cloned().collect()};
        out.validate()?;Ok(out)
    }
}
impl Drop for SessionManager{fn drop(&mut self){for id in self.entries.keys(){let _=self.close(id);}}}

#[cfg(test)]
mod negotiated_tests {
    use super::*;
    #[test]
    fn only_bounded_real_advertised_options_are_projected(){
        let caps=serde_json::json!({"loadSession":true,"sessionCapabilities":{"options":{},"systemPrompt":{}},
            "_meta":{(crate::acp::RESEARCH_EXTENSION):{"version":1}}});
        let state=serde_json::json!({"models":{"currentModelId":"owned"},
            "configOptions":[
                {"id":"model","name":"Model","type":"select","currentValue":"a","options":[{"group":"Local","options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]}]},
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
