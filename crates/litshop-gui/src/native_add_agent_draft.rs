//! Local owner seam for the actual Add Agent owned window, NOT a web RPC.
//! Transport must bind the exact owned child HWND and consume a current
//! physical user activation/permit, conceal the WebView before dispatch,
//! then return to the original native picker/review/close path as appropriate.
//! This module has no installer, probe, authentication or general path API.
use super::*;
use serde::Deserialize;
use serde_json::{json,Value};
use litshop_plugins::execution_result_guard::ResultGuard;
use std::{cell::Cell,rc::Rc,sync::atomic::Ordering};
use uuid::Uuid;
const MAX_SAFE:u64=9_007_199_254_740_991;

#[derive(Clone)]
struct OwnerIdentity{
    window:u64,library:PathBuf,actor:Arc<AtomicBool>,receipt:Rc<Cell<Option<String>>>,
}
impl OwnerIdentity{
    fn capture(owner:&AgentWindow,window:&Window)->Option<Self>{
        if !owner.config_open||!owner.embedded||!owner.add_profile_dialog||owner.add_close_pending||
            owner.add_committed||owner.closing.load(Ordering::Acquire)||owner.form.edit.is_some(){return None;}
        Some(Self{window:window.window_handle().window_id().as_u64(),library:owner.library_root.clone(),
            actor:owner.closing.clone(),receipt:owner.add_receipt.as_ref()?.clone()})
    }
    fn current(&self,owner:&AgentWindow,window:&Window)->bool{
        Self::capture(owner,window).is_some_and(|n|self.window==n.window&&self.library==n.library&&
            Arc::ptr_eq(&self.actor,&n.actor)&&Rc::ptr_eq(&self.receipt,&n.receipt))
    }
}
fn idle(owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->bool{
    owner.catalog.job.is_none()&&owner.catalog.dialog.is_none()&&owner.review.is_none()&&owner.launch_review_job.is_none()&&owner.auth_pending.is_empty()&&
        !crate::owned_dialog::active(window,cx)&&!crate::file_picker::active(window)
}
fn safe_name(guard:&ResultGuard,name:&str)->bool{
    litshop_rpc::native_agent_settings_view::safe_configuration_name(name)&&guard.check_bytes(name.as_bytes()).is_ok()&&guard.check_json(&json!(name)).is_ok()
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Observation{
    key:PickerPathKey,generation:u64,shape:PickerPathShape,candidates:Vec<AgentCandidate>,
}
/// Never serialize this witness. It contains the actual program/argv and
/// native selection evidence needed to fence the exact visible draft.
#[derive(PartialEq,Eq)]
struct Witness{
    draft:String,preset:Option<AgentKind>,profile:Option<AgentProfile>,
    name:String,program:String,path:Option<PathBuf>,args:Vec<String>,
    scan_generation:u64,scan_pending:bool,scan_error:bool,
    path_generation:u64,fill_generation:u64,observation:Option<Observation>,
    autofill:Option<AgentCandidate>,catalog:Option<(AgentStatus,Option<AgentCandidate>)>,
    saved:Vec<(String,u64)>,registry_available:bool,
}
impl Witness{
    fn current(owner:&AgentWindow,cx:&Context<AgentWindow>)->Option<Self>{
        let c=&owner.catalog;
        let name=owner.form.name.read(cx).value();let program=owner.form.program.read(cx).value();
        if name.len()>4096||program.len()>4096||owner.form.args.len()>128||
            owner.form.args.iter().map(|a|a.read(cx).value().len()).try_fold(0usize,|n,x|n.checked_add(x)).is_none_or(|n|n>32768){return None}
        let observation=owner.picker_path_key(cx).as_ref().and_then(|key|c.selected_path(key)).map(|o|
            Observation{key:o.key.clone(),generation:o.generation,shape:o.shape,candidates:o.candidates.clone()});
        let catalog=c.picker_kind.and_then(|kind|c.entries.iter().find(|row|row.entry.kind==kind)).map(|row|(row.status,row.candidate.clone()));
        Some(Self{draft:owner.form.draft_id.as_ref()?.clone(),preset:c.picker_kind,profile:owner.form.profile(cx).ok(),
            name:name.to_string(),program:program.to_string(),
            path:owner.form.program_path.clone(),args:owner.form.args.iter().map(|a|a.read(cx).value().to_string()).collect(),
            scan_generation:c.scan_generation.0,scan_pending:c.scan.is_some(),scan_error:c.scan_error,path_generation:c.path_generation.0,
            fill_generation:c.picker_fill_generation.0,observation,autofill:c.picker_candidate.clone(),catalog,
            saved:owner.registry.profiles.iter().map(|p|(p.id.clone(),p.revision)).collect(),registry_available:owner.registry_error.is_none()})
    }
    fn recognized(&self)->Vec<&'static str>{
        if self.preset.is_some()||!self.registry_available||self.saved.len()>=64{return vec![]}
        let mut result:Vec<_>=self.observation.iter().flat_map(|o|o.candidates.iter().map(|c|c.kind.id())).collect();
        result.sort_unstable();result.dedup();result
    }
    fn detected_autofill(&self)->bool{
        self.autofill.as_ref().is_some_and(|candidate|Some(candidate.kind)==self.preset&&
            crate::path_display::visible_path(&candidate.program)==self.program)
    }
    fn builtin_status(&self)->&'static str{
        if self.preset.is_none(){return "manual"}
        if self.scan_pending{return "scanning"}
        if self.scan_error{return "unavailable"}
        match self.catalog.as_ref().map(|(status,_)|status){
            Some(AgentStatus::Found|AgentStatus::Ready)=>"found",Some(AgentStatus::Missing)=>"missing",
            Some(AgentStatus::Unsupported)=>"unsupported",_=>"unavailable",
        }
    }
    fn path_state(&self)->&'static str{
        if self.program.is_empty(){return "none"}
        if self.detected_autofill(){return "recognized"}
        match self.observation.as_ref(){
            Some(o) if !o.candidates.is_empty()=>"recognized",
            Some(o) if o.shape==PickerPathShape::File=>"file",
            Some(o) if o.shape==PickerPathShape::Directory=>"directory",
            Some(_)=>"unavailable",None=>"scanning",
        }
    }
    fn can_apply(&self)->bool{
        if !self.registry_available||self.saved.len()>=64{return false}
        if let Some(kind)=self.preset{
            if self.program.is_empty(){return !self.scan_pending&&!self.scan_error&&self.catalog.is_some()}
            return self.detected_autofill()||self.observation.as_ref().is_some_and(|o|o.candidates.iter().any(|c|c.kind==kind))
        }
        // Custom declaration save is local metadata only. Do not accept an
        // unknown/non-file selection as an actual detected program.
        self.observation.as_ref().is_some_and(|o|o.shape==PickerPathShape::File)
    }
    fn project(&self,scope:Uuid,revision:u64,guard:&ResultGuard)->Value{
        let name=if self.preset.is_none()&&safe_name(guard,&self.name){Some(self.name.as_str())}else{None};
        let count=if self.detected_autofill(){self.autofill.as_ref().map_or(0,|c|c.args.len())}else{self.args.len()};
        json!({"version":1,"scope":scope.to_string(),"revision":revision,
            "preset":self.preset.map(AgentKind::id).unwrap_or("custom"),"status":self.builtin_status(),
            "pathState":self.path_state(),"name":name,"argumentCount":count,"recognized":self.recognized(),
            "commands":{"browseFile":true,"browseFolder":true,"nativeDetails":true,"apply":self.can_apply(),"cancel":true}})
    }
}

#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(in crate::agent_ui) struct NativeAddAgentIntent{
    version:u8,scope:String,expected_revision:u64,request_id:String,command:DraftCommand,
}
impl NativeAddAgentIntent{
    pub(in crate::agent_ui) fn decode(bytes:&[u8])->Option<Self>{
        if bytes.is_empty()||bytes.len()>2048{return None}
        serde_json::from_slice(bytes).ok()
    }
}
fn optional_name<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<String>,D::Error>{
    String::deserialize(d).map(Some)
}
#[derive(Debug,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
enum DraftCommand{
    BrowseFile{#[serde(default,deserialize_with="optional_name")] name:Option<String>},
    BrowseFolder{#[serde(default,deserialize_with="optional_name")] name:Option<String>},
    NativeDetails{#[serde(default,deserialize_with="optional_name")] name:Option<String>},Cancel{},
    Apply{#[serde(default,deserialize_with="optional_name")] name:Option<String>},
    ApplyDetected{preset:String},
}
impl DraftCommand{
    fn admitted(&self,w:&Witness,guard:&ResultGuard)->bool{
        match self{
            Self::BrowseFile{name}|Self::BrowseFolder{name}|Self::NativeDetails{name}=>name.as_deref().is_none_or(|n|w.preset.is_none()&&(n.is_empty()||safe_name(guard,n))),
            Self::Cancel{}=>true,
            Self::Apply{name}=>w.can_apply()&&if w.preset.is_some(){name.is_none()}else{name.as_deref().is_some_and(|n|safe_name(guard,n))},
            Self::ApplyDetected{preset}=>w.registry_available&&w.saved.len()<64&&w.recognized().contains(&preset.as_str()),
        }
    }
}
fn uuid4(s:&str)->Option<Uuid>{
    let id=Uuid::parse_str(s).ok()?;(id.get_version_num()==4&&id.to_string()==s).then_some(id)
}
struct Presented{revision:u64,witness:Witness}
/// One exact actual Add owner, no global registry or WebView-created draft.
pub(in crate::agent_ui) struct NativeAddAgentDraftOwner{
    owner:OwnerIdentity,guard:ResultGuard,scope:Uuid,revision:u64,presented:Option<Presented>,
    issued:Option<Arc<AtomicBool>>,seen:BTreeSet<Uuid>,retired:bool,
}
impl NativeAddAgentDraftOwner{
    pub(in crate::agent_ui) fn new(owner:&AgentWindow,window:&Window,cx:&mut Context<AgentWindow>)->Option<Self>{
        Some(Self{owner:OwnerIdentity::capture(owner,window)?,guard:super::super::shared_reader_result_guard(cx),scope:Uuid::new_v4(),
            revision:0,presented:None,issued:None,seen:BTreeSet::new(),retired:false})
    }
    pub(in crate::agent_ui) fn scope(&self)->String{self.scope.to_string()}
    pub(in crate::agent_ui) fn can_present(owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->bool{
        OwnerIdentity::capture(owner,window).is_some()&&idle(owner,window,cx)
    }
    pub(in crate::agent_ui) fn retire(&mut self){
        self.retired=true;self.presented=None;if let Some(token)=self.issued.take(){token.store(false,Ordering::Release);}
    }
    /// Never starts a scan. Polling projects the existing catalog worker only.
    pub(in crate::agent_ui) fn read(&mut self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->Option<Value>{
        if self.retired||!self.owner.current(owner,window){self.retire();return None}
        if self.issued.as_ref().is_some_and(|t|t.load(Ordering::Acquire)){return None}
        if !idle(owner,window,cx){self.presented=None;return None}
        let Some(witness)=Witness::current(owner,cx)else{self.presented=None;return None};
        if witness.autofill.as_ref().is_some_and(|c|c.args.len()>128){self.presented=None;return None}
        let unchanged=self.presented.as_ref().is_some_and(|p|p.witness==witness);
        if !unchanged{
            let Some(revision)=self.revision.checked_add(1).filter(|n|*n<=MAX_SAFE)else{self.retire();return None};
            self.revision=revision;
            self.presented=Some(Presented{revision:self.revision,witness});
        }
        let p=self.presented.as_ref()?;let value=p.witness.project(self.scope,p.revision,&self.guard);
        if self.guard.check_json(&value).is_err()||serde_json::to_vec(&value).ok().is_none_or(|bytes|self.guard.check_bytes(&bytes).is_err()){
            self.presented=None;return None
        }
        Some(value)
    }
    /// The future physical owner parses only its own bounded request, verifies
    /// current physical activation, and calls prepare with the same child.
    pub(in crate::agent_ui) fn prepare(&mut self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>,intent:NativeAddAgentIntent)->Option<NativeAddAgentHandoff>{
        if self.retired||!self.owner.current(owner,window)||!idle(owner,window,cx)||!window.is_window_active()||self.seen.len()>=256{return None}
        let request=uuid4(&intent.request_id)?;
        let current=self.presented.as_ref()?;
        if intent.version!=1||uuid4(&intent.scope)!=Some(self.scope)||intent.expected_revision!=current.revision||
            self.seen.contains(&request)||!intent.command.admitted(&current.witness,&self.guard)||
            Witness::current(owner,cx).as_ref()!=Some(&current.witness){return None}
        let current=self.presented.take()?;self.seen.insert(request);
        let token=Arc::new(AtomicBool::new(true));self.issued=Some(token.clone());
        Some(NativeAddAgentHandoff{owner:self.owner.clone(),guard:self.guard.clone(),witness:current.witness,command:intent.command,token:HandoffToken(token)})
    }
}
impl Drop for NativeAddAgentDraftOwner{fn drop(&mut self){self.retire();}}
#[derive(Debug,PartialEq,Eq)]
pub(in crate::agent_ui) enum NativeAddAgentOutcome{NativeForm,CloseRequested,Rejected,HandlerFailed}
struct HandoffToken(Arc<AtomicBool>);
impl Drop for HandoffToken{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
pub(in crate::agent_ui) struct NativeAddAgentHandoff{
    owner:OwnerIdentity,guard:ResultGuard,witness:Witness,command:DraftCommand,token:HandoffToken,
}
impl NativeAddAgentHandoff{
    pub(in crate::agent_ui) fn manual_details(&self)->bool{matches!(&self.command,DraftCommand::NativeDetails{..})}
    /// Must be called only after the trusted physical child is concealed.
    /// NativeForm means return to the existing GPUI form/review; it never
    /// means candidate tested, installed, authenticated, saved or authorized.
    pub(in crate::agent_ui) fn dispatch(self,owner:&mut AgentWindow,window:&mut Window,cx:&mut Context<AgentWindow>)->NativeAddAgentOutcome{
        use NativeAddAgentOutcome::*;
        if !self.token.0.swap(false,Ordering::AcqRel)||!self.owner.current(owner,window)||!idle(owner,window,cx)||!window.is_window_active()||
            Witness::current(owner,cx).as_ref()!=Some(&self.witness)||!self.command.admitted(&self.witness,&self.guard){return Rejected}
        let result=(||->Result<NativeAddAgentOutcome>{
            match self.command{
                DraftCommand::NativeDetails{name}=>{
                    if let Some(name)=name{owner.form.name.update(cx,|state,cx|state.set_value(name,window,cx));}
                    Ok(NativeForm)
                },
                DraftCommand::BrowseFile{name}=>{
                    if let Some(name)=name{owner.form.name.update(cx,|state,cx|state.set_value(name,window,cx));}
                    owner.browse_picker_program(false,window,cx)?;Ok(NativeForm)
                },
                DraftCommand::BrowseFolder{name}=>{
                    if let Some(name)=name{owner.form.name.update(cx,|state,cx|state.set_value(name,window,cx));}
                    owner.browse_picker_program(true,window,cx)?;Ok(NativeForm)
                },
                DraftCommand::Cancel{}=>{owner.request_add_owned_close(window,cx);Ok(CloseRequested)},
                DraftCommand::Apply{name}=>if let Some(kind)=self.witness.preset{
                    // Metadata/plan preparation only; native user review
                    // still owns any actual installation/probe/login.
                    owner.prepare_picker_selection(kind,cx)?;Ok(NativeForm)
                }else{
                    let name=name.context("Add Agent name unavailable")?;
                    owner.form.name.update(cx,|state,cx|state.set_value(name,window,cx));
                    // The existing real registry load/validation/write is the
                    // only persistence path; never synthesize a saved receipt.
                    owner.save_profile(cx)?;owner.request_add_owned_close(window,cx);Ok(CloseRequested)
                },
                DraftCommand::ApplyDetected{preset}=>{
                    let kind=builtin_agent_catalog().into_iter().find(|e|e.id==preset).context("Agent type changed")?.kind;
                    let observation=self.witness.observation.as_ref().context("Selected program changed")?;
                    owner.prepare_manual_detected(&observation.key,observation.generation,kind,cx)?;Ok(NativeForm)
                },
            }
        })();
        match result{Ok(value)=>{cx.notify();value},Err(error)=>{owner.report(Err(error),cx);HandlerFailed}}
    }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn draft_wire_rejects_unknown_fields_raw_path_and_install_or_auth(){
  let valid=json!({"version":1,"scope":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","expectedRevision":1,"requestId":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","command":{"kind":"apply","name":"Research Agent"}});
  assert!(serde_json::from_value::<NativeAddAgentIntent>(valid.clone()).is_ok());
  for command in [json!({"kind":"apply","name":null}),json!({"kind":"apply","name":"Agent","path":"/private"}),json!({"kind":"browse_file","path":"/private"}),json!({"kind":"install"}),json!({"kind":"authenticate"}),json!({"kind":"approve"}),json!({"kind":"exec"})]{
   let mut v=valid.clone();v["command"]=command;assert!(serde_json::from_value::<NativeAddAgentIntent>(v).is_err());
  }
 }
 #[test]fn actual_draft_projection_keeps_raw_program_and_argv_private(){
  let guard=ResultGuard::default();let scope=Uuid::new_v4();
  let private=PathBuf::from("/private/home/agent");
  let witness=Witness{draft:"draft".into(),preset:None,profile:None,name:"Research Agent".into(),program:private.display().to_string(),
   path:Some(private.clone()),args:vec!["private-value".into()],scan_generation:1,scan_pending:false,scan_error:false,path_generation:1,fill_generation:2,
   observation:Some(Observation{key:PickerPathKey{path:private,kind:None},generation:1,shape:PickerPathShape::File,candidates:vec![]}),
   autofill:None,catalog:None,saved:vec![],registry_available:true};
  let v=witness.project(scope,1,&guard);let text=v.to_string();assert!(!text.contains("/private")&&!text.contains("private-value"));
  assert_eq!(v["pathState"],"file");assert_eq!(v["argumentCount"],1);assert_eq!(v["commands"]["apply"],true);
  assert!(DraftCommand::Apply{name:Some("Actual Agent".into())}.admitted(&witness,&guard));
  for invalid in ["/private","sk-secret",""]{assert!(!DraftCommand::Apply{name:Some(invalid.into())}.admitted(&witness,&guard));}
  assert!(!DraftCommand::ApplyDetected{preset:"gemini".into()}.admitted(&witness,&guard));
  assert!(DraftCommand::BrowseFile{name:Some("Unsaved title".into())}.admitted(&witness,&guard));
  assert!(DraftCommand::NativeDetails{name:Some("".into())}.admitted(&witness,&guard));
  assert!(!DraftCommand::BrowseFolder{name:Some("sk-secret".into())}.admitted(&witness,&guard));
  let builtin=Witness{preset:Some(AgentKind::Gemini),..witness};
  assert!(!DraftCommand::BrowseFile{name:Some("Not a builtin draft".into())}.admitted(&builtin,&guard));
  assert!(DraftCommand::BrowseFile{name:None}.admitted(&builtin,&guard));
 }
}
