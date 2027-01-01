//! Native owner notification view: a bounded projection of the *same* Notify
//! object. Not a second inbox, RPC writer, logging sink or permission grant.
//! The owner UI thread must attach the port only to its reviewed WebView and
//! retire it on owner/root generation change. There is no raw text on wire.
use super::notify::{Entry,Notify,Severity,Source};
use serde::{Deserialize,Serialize};
use std::{sync::Arc,time::{Instant,UNIX_EPOCH}};
const INTENT_BYTES:usize=2048;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="kebab-case")]
enum PublicSource{Workbench,Library,Research,Index}
impl From<Source> for PublicSource{
    fn from(value:Source)->Self{match value{Source::Workbench=>Self::Workbench,Source::Library=>Self::Library,Source::Research=>Self::Research,Source::Index=>Self::Index}}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="kebab-case")]
enum PublicSeverity{Normal,Warning,Error}
impl From<Severity> for PublicSeverity{
    fn from(value:Severity)->Self{match value{Severity::Normal=>Self::Normal,Severity::Warning=>Self::Warning,Severity::Error=>Self::Error}}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="kebab-case")]
enum NoticeCode{NativeNormal,NativeWarning,NativeError,ReaderFallback,ClaimEnqueued,ClaimRegionFailed,ClearIndexWarning,AnnotationIndexWarning}
fn public_code(entry:&Entry)->NoticeCode{
    // Exact known application text only; no substring parsing, exception
    // forwarding, regex-redaction claims or guessed dynamic message fields.
    // Unknown/parameterized records still carry their true identity, time,
    // source, severity and unread state, with a closed safe description.
    match (entry.source,entry.severity){
        (Source::Library,Severity::Warning) if entry.message=="默认阅读附件未能打开，正在尝试当前文献的下一可读附件。"=>NoticeCode::ReaderFallback,
        (Source::Research,Severity::Normal) if entry.message==crate::i18n::text("study.resident.claim-enqueued")=>NoticeCode::ClaimEnqueued,
        (Source::Research,Severity::Warning) if entry.message==crate::i18n::text("study.resident.claim-region-failed")=>NoticeCode::ClaimRegionFailed,
        (Source::Index,Severity::Warning) if entry.message==crate::i18n::text("reader.annotation.clear-index-warning")=>NoticeCode::ClearIndexWarning,
        (Source::Index,Severity::Warning) if entry.message==crate::i18n::text("reader.annotation.saved-index-warning")=>NoticeCode::AnnotationIndexWarning,
        (_,Severity::Normal)=>NoticeCode::NativeNormal,
        (_,Severity::Warning)=>NoticeCode::NativeWarning,
        (_,Severity::Error)=>NoticeCode::NativeError,
    }
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
struct PublicEntry{
    id:String,source:PublicSource,severity:PublicSeverity,code:NoticeCode,time:Option<u64>,unread:bool,
}
fn public_entry(entry:&Entry)->PublicEntry{
    PublicEntry{id:entry.id.to_string(),source:entry.source.into(),severity:entry.severity.into(),code:public_code(entry),
        time:entry.timestamp.duration_since(UNIX_EPOCH).ok().and_then(|v|u64::try_from(v.as_millis()).ok()).filter(|v|*v<=8_640_000_000_000_000),
        unread:entry.unread()}
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
struct PublicState{
    open:bool,muted:bool,badge:PublicSeverity,transient_id:Option<String>,entries:Vec<PublicEntry>,
}
fn project(notify:&Notify,now:Instant,show_transient:bool)->PublicState{
    PublicState{open:notify.open,muted:notify.muted,badge:notify.badge().unwrap_or(Severity::Normal).into(),
        transient_id:if show_transient&&!notify.open&&!notify.muted{notify.transient(now).map(|entry|entry.id.to_string())}else{None},
        entries:notify.history().map(public_entry).collect()}
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct NativeNotifyView{
    version:u8,scope:String,epoch:String,revision:String,#[serde(flatten)] state:PublicState,
}
#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
struct Intent{version:u8,scope:String,epoch:String,revision:String,command:Command}
#[derive(Debug,Deserialize)]
#[serde(tag="kind",rename_all="kebab-case",deny_unknown_fields)]
enum Command{Toggle,Mute,Clear,Remove{id:String}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum NativeNotifyError{Unavailable,Stale,Invalid}

/// Native owner-local instance. Exact Notify Arc identity remains in Rust;
/// opaque scope/epoch bind a particular reviewed native WebView lifetime.
/// Actions only affect this Notify's presentation/inbox, not library, files,
/// provider permissions, logs or any other native operation.
pub(super) struct NativeNotifyBridge{
    owner:Arc<()>,scope:String,epoch:u64,revision:u64,last:Option<PublicState>,live:bool,
}
impl NativeNotifyBridge{
    pub(super) fn new(notify:&Notify,scope:String,epoch:u64)->Result<Self,NativeNotifyError>{
        if scope.len()!=64||!scope.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))
            ||scope.bytes().all(|c|c==b'0')||epoch==0{return Err(NativeNotifyError::Invalid);}
        Ok(Self{owner:notify.identity(),scope,epoch,revision:0,last:None,live:true})
    }
    pub(super) fn retire(&mut self){self.live=false;self.last=None;}
    pub(super) fn snapshot(&mut self,notify:&Notify,now:Instant,show_transient:bool)->Result<NativeNotifyView,NativeNotifyError>{
        if !self.live||!Arc::ptr_eq(&self.owner,&notify.identity()){return Err(NativeNotifyError::Unavailable);}
        let state=project(notify,now,show_transient);
        if self.last.as_ref()!=Some(&state){
            self.revision=match self.revision.checked_add(1){Some(value)=>value,None=>{self.retire();return Err(NativeNotifyError::Unavailable);}};
            self.last=Some(state.clone());
        }
        Ok(NativeNotifyView{version:1,scope:self.scope.clone(),epoch:self.epoch.to_string(),revision:self.revision.to_string(),state})
    }
    pub(super) fn apply(&mut self,notify:&mut Notify,raw:&[u8],now:Instant,show_transient:bool)->Result<NativeNotifyView,NativeNotifyError>{
        if raw.len()>INTENT_BYTES{return Err(NativeNotifyError::Invalid);}
        let command:Intent=serde_json::from_slice(raw).map_err(|_|NativeNotifyError::Invalid)?;
        // serde's internally tagged unit variants may ignore additional
        // fields. Enforce exact command object keys as well, using the same
        // input which already passed duplicate-field-aware typed decoding.
        let shape:serde_json::Value=serde_json::from_slice(raw).map_err(|_|NativeNotifyError::Invalid)?;
        let fields=shape.get("command").and_then(serde_json::Value::as_object).ok_or(NativeNotifyError::Invalid)?;
        if fields.len()!=if matches!(&command.command,Command::Remove{..}){2}else{1}{return Err(NativeNotifyError::Invalid);}
        let view=self.snapshot(notify,now,show_transient)?;
        if command.version!=1||command.scope!=view.scope||command.epoch!=view.epoch||command.revision!=view.revision{
            return Err(NativeNotifyError::Stale);
        }
        match command.command{
            Command::Toggle=>notify.toggle(),
            Command::Mute=>notify.toggle_mute(),
            Command::Clear=>{if notify.history().len()==0{return Err(NativeNotifyError::Stale);}notify.clear();}
            Command::Remove{id}=>{
                let id_value=id.parse::<usize>().map_err(|_|NativeNotifyError::Invalid)?;
                if id_value.to_string()!=id{return Err(NativeNotifyError::Invalid);}
                if !notify.history().any(|entry|entry.id==id_value){return Err(NativeNotifyError::Stale);}
                notify.remove(id_value);
            }
        }
        self.snapshot(notify,now,show_transient)
    }
}

/// UI-thread physical owner lane: the same actual Notify is borrowed for
/// each observation/mutation. Concealing is transport revocation only;
/// retain this domain revision and scope for the same real owner on resume.
pub(super) struct NativeNotifyOwnerLane{
    root:std::path::PathBuf,epoch:std::sync::Weak<()>,bridge:NativeNotifyBridge,live:bool,
}
impl NativeNotifyOwnerLane{
    pub(super) fn new(root:&std::path::Path,epoch:&Arc<()>,notify:&Notify)->Result<Self,NativeNotifyError>{
        if !root.is_absolute(){return Err(NativeNotifyError::Invalid)}
        // A distinct opaque scope for each retained native owner physical
        // lifetime; epoch 1 is local to that unique scope. Neither contains
        // a real path, native handle, provider or configuration identity.
        let scope=format!("{}{}",uuid::Uuid::new_v4().simple(),uuid::Uuid::new_v4().simple());
        Ok(Self{root:root.to_owned(),epoch:Arc::downgrade(epoch),bridge:NativeNotifyBridge::new(notify,scope,1)?,live:true})
    }
    pub(super) fn retire(&mut self){self.live=false;self.bridge.retire();}
    fn current(&mut self,root:&std::path::Path,epoch:&Arc<()>)->Result<(),NativeNotifyError>{
        if !self.live||self.root!=root||self.epoch.upgrade().is_none_or(|old|!Arc::ptr_eq(&old,epoch)){
            self.retire();return Err(NativeNotifyError::Unavailable)
        }
        Ok(())
    }
    pub(super) fn snapshot(&mut self,root:&std::path::Path,epoch:&Arc<()>,notify:&Notify,now:Instant,show_transient:bool)->Result<NativeNotifyView,NativeNotifyError>{
        self.current(root,epoch)?;self.bridge.snapshot(notify,now,show_transient)
    }
    /// Called only after exact private physical intent admission. Final
    /// current permit is checked at the same synchronous UI-thread owner
    /// borrow, before the existing Notify's one actual state change.
    pub(super) fn apply(&mut self,root:&std::path::Path,epoch:&Arc<()>,notify:&mut Notify,raw:&[u8],now:Instant,
        show_transient:bool,physical_current:impl FnOnce()->bool)->Result<NativeNotifyView,NativeNotifyError>{
        self.current(root,epoch)?;
        if !physical_current(){return Err(NativeNotifyError::Unavailable)}
        self.bridge.apply(notify,raw,now,show_transient)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::{json,to_vec};
    use std::time::Duration;
    fn scope()->String{"a".repeat(64)}
    fn intent(view:&NativeNotifyView,command:serde_json::Value)->Vec<u8>{
        to_vec(&json!({"version":1,"scope":view.scope,"epoch":view.epoch,"revision":view.revision,"command":command})).unwrap()
    }
    #[test]
    fn physical_owner_lane_retains_same_notify_across_conceal_and_refuses_changed_owner(){
        let now=Instant::now();let temp=tempfile::tempdir().unwrap();let root=temp.path().canonicalize().unwrap();
        let epoch=Arc::new(());let mut notify=Notify::default();notify.warn("actual local warning",now);
        let mut lane=NativeNotifyOwnerLane::new(&root,&epoch,&notify).unwrap();
        let before=lane.snapshot(&root,&epoch,&notify,now,true).unwrap();
        let wire=intent(&before,json!({"kind":"toggle"}));
        assert_eq!(lane.apply(&root,&epoch,&mut notify,&wire,now,true,||false),Err(NativeNotifyError::Unavailable));
        assert!(!notify.open&&notify.history().len()==1);
        // Same actual owner resumes. Native events received during conceal
        // are projected, not lost or copied into a sibling inbox.
        notify.record("real message while concealed",false,now);
        let resumed=lane.snapshot(&root,&epoch,&notify,now,true).unwrap();
        assert_eq!(resumed.scope,before.scope);assert_eq!(resumed.epoch,before.epoch);
        assert_ne!(resumed.revision,before.revision);assert_eq!(resumed.state.entries.len(),2);
        assert_eq!(lane.apply(&root,&epoch,&mut notify,&wire,now,true,||true),Err(NativeNotifyError::Stale));
        let wire=intent(&resumed,json!({"kind":"toggle"}));
        let open=lane.apply(&root,&epoch,&mut notify,&wire,now,true,||true).unwrap();
        assert!(notify.open&&open.state.open&&notify.history().len()==2);
        assert_eq!(lane.apply(&root,&epoch,&mut notify,&wire,now,true,||true),Err(NativeNotifyError::Stale));
        let foreign=Arc::new(());
        assert_eq!(lane.snapshot(&root,&foreign,&notify,now,true),Err(NativeNotifyError::Unavailable));
        assert_eq!(lane.snapshot(&root,&epoch,&notify,now,true),Err(NativeNotifyError::Unavailable));
        assert!(notify.open&&notify.history().len()==2);
    }
    #[test]
    fn actual_notify_projection_is_bounded_sanitized_and_same_owner(){
        let now=Instant::now();let mut notify=Notify::default();
        notify.record_from(Source::Research,crate::i18n::text("study.resident.claim-enqueued"),false,now);
        notify.warn_from(Source::Index,"/private/user/file sk-secret-fixture",now);
        notify.record_from(Source::Library,"C:\\private\\path password=never-disclose",true,now);
        let mut bridge=NativeNotifyBridge::new(&notify,scope(),4).unwrap();
        let view=bridge.snapshot(&notify,now,true).unwrap();
        assert_eq!(view.state.entries.len(),3);assert_eq!(view.state.badge,PublicSeverity::Error);
        assert_eq!(view.state.transient_id.as_deref(),Some(view.state.entries[0].id.as_str()));
        assert_eq!(view.state.entries.iter().map(|row|row.code).collect::<Vec<_>>(),vec![NoticeCode::NativeError,NoticeCode::NativeWarning,NoticeCode::ClaimEnqueued]);
        assert!(view.state.entries.iter().all(|row|row.time.is_some()&&row.unread));
        let wire=serde_json::to_string(&view).unwrap();
        for raw in ["/private","sk-secret","password","C:\\private","never-disclose"]{assert!(!wire.contains(raw));}
        assert!(notify.history().any(|e|e.message.contains("sk-secret-fixture")));
        let silent=bridge.snapshot(&notify,now,false).unwrap();assert!(silent.state.transient_id.is_none());assert_ne!(silent.revision,view.revision);
        assert_eq!(bridge.snapshot(&Notify::default(),now,true),Err(NativeNotifyError::Unavailable));
        for i in 0..70{notify.record(&format!("private event {i}"),false,now);}
        let bounded=bridge.snapshot(&notify,now,true).unwrap();assert_eq!(bounded.state.entries.len(),64);
        let expired=bridge.snapshot(&notify,now+Duration::from_secs(5),true).unwrap();
        assert!(expired.state.transient_id.is_none()&&expired.state.entries.len()==64);assert_ne!(expired.revision,bounded.revision);
    }
    #[test]
    fn exact_native_notify_actions_change_actual_inbox_once_and_reject_stale_scope(){
        let now=Instant::now();let mut notify=Notify::default();
        notify.warn("first",now);notify.record("second",true,now);
        let mut bridge=NativeNotifyBridge::new(&notify,scope(),1).unwrap();
        let before=bridge.snapshot(&notify,now,true).unwrap();
        let toggled=bridge.apply(&mut notify,&intent(&before,json!({"kind":"toggle"})),now,true).unwrap();
        assert!(notify.open&&notify.badge().is_none()&&notify.history().len()==2);
        assert!(toggled.state.open&&toggled.state.entries.iter().all(|e|!e.unread));
        assert_eq!(bridge.apply(&mut notify,&intent(&before,json!({"kind":"toggle"})),now,true),Err(NativeNotifyError::Stale));
        let muted=bridge.apply(&mut notify,&intent(&toggled,json!({"kind":"mute"})),now,true).unwrap();assert!(notify.muted);
        let id=muted.state.entries[0].id.clone();
        let removed=bridge.apply(&mut notify,&intent(&muted,json!({"kind":"remove","id":id})),now,true).unwrap();
        assert_eq!(notify.history().len(),1);assert_eq!(removed.state.entries.len(),1);
        assert_eq!(bridge.apply(&mut notify,&intent(&removed,json!({"kind":"remove","id":id})),now,true),Err(NativeNotifyError::Stale));
        let illegal=intent(&removed,json!({"kind":"clear","path":"/private"}));
        assert_eq!(bridge.apply(&mut notify,&illegal,now,true),Err(NativeNotifyError::Invalid));
        let foreign=to_vec(&json!({"version":1,"scope":"b".repeat(64),"epoch":"1","revision":removed.revision,"command":{"kind":"clear"}})).unwrap();
        assert_eq!(bridge.apply(&mut notify,&foreign,now,true),Err(NativeNotifyError::Stale));
        notify.record("new event",false,now);
        assert_eq!(bridge.apply(&mut notify,&intent(&removed,json!({"kind":"clear"})),now,true),Err(NativeNotifyError::Stale));
        let latest=bridge.snapshot(&notify,now,true).unwrap();
        let cleared=bridge.apply(&mut notify,&intent(&latest,json!({"kind":"clear"})),now,true).unwrap();
        assert!(notify.history().len()==0&&notify.open&&notify.muted&&cleared.state.entries.is_empty());
        let late=intent(&cleared,json!({"kind":"toggle"}));bridge.retire();
        assert_eq!(bridge.apply(&mut notify,&late,now,true),Err(NativeNotifyError::Unavailable));assert!(notify.open);
    }
}
