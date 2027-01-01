//! Native owner seam for the canonical workbench's existing Quick Assistant.
//! This is not a provider/tool endpoint. The UI-thread host owns the sole
//! port and retires the previous native overlay before replacing it. Only an
//! explicit native owner action opens the adapter; no WebView route may spawn
//! it, approve a review, construct a material locator or choose a raw profile.
//! Reader Translation is a separate one-shot ReaderAssistantKind, never here.
use super::quick_assistant_bridge_ui::NativeQuickAssistantPort;
use super::quick_assistant_ui::*;
use anyhow::{Context,Result,ensure};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::quick_assistant_materials::{MAX_MATERIAL_ITEMS,MAX_MATERIAL_QUESTION_BYTES};
use serde::Deserialize;
use serde_json::{Value,json};
use std::{path::{Path,PathBuf},sync::{Arc,Weak}};
use uuid::Uuid;

const MAX_INTENT_BYTES:usize=24*1024;
const MAX_VIEW_WIRE:usize=1024*1024;
const MAX_TEXT_BYTES:usize=16*1024;

/// Closed page-side intents. No native approval, file path, selection locator,
/// arbitrary RPC/program, raw profile id, provider or tool access.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent{
    version:u32,scope:String,epoch:String,panel:String,revision:String,command:Command,
}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="kebab-case",deny_unknown_fields)]
enum Command{
    New{},SelectProfile{alias:String},Send{text:String},Pause{},
    RemoveMaterial{index:usize},PrepareMaterial{question:String},
}
fn exact_uuid(raw:&str)->Result<Uuid>{
    let id=Uuid::parse_str(raw)?;
    ensure!(!id.is_nil()&&id.to_string()==raw,"Invalid Quick Assistant alias");Ok(id)
}
fn valid_scope(scope:&str)->bool{
    scope.len()==64&&scope.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&scope.bytes().any(|b|b!=b'0')
}
fn phase(p:QuickAssistantPhase)->&'static str{match p{
    QuickAssistantPhase::Idle=>"idle",QuickAssistantPhase::AwaitingReview=>"awaiting-review",
    QuickAssistantPhase::Opening=>"opening",QuickAssistantPhase::Ready=>"ready",QuickAssistantPhase::Responding=>"responding",
    QuickAssistantPhase::Closing=>"closing",QuickAssistantPhase::Closed=>"closed",
}}
fn outcome(a:QuickAckOutcome)->&'static str{match a{
    QuickAckOutcome::Accepted=>"accepted",QuickAckOutcome::Rejected=>"rejected",QuickAckOutcome::Unconfirmed=>"unconfirmed",
}}
fn notice(n:QuickHostNotice)->&'static str{match n{
    QuickHostNotice::ChooseProfile=>"choose-profile",QuickHostNotice::NoProfiles=>"no-profiles",
    QuickHostNotice::ProfileChanged=>"profile-changed",QuickHostNotice::ReviewFailed=>"review-failed",
    QuickHostNotice::Opening=>"opening",QuickHostNotice::AuthenticationNeeded=>"authentication-needed",
    QuickHostNotice::Failed=>"failed",QuickHostNotice::ArchiveUncertain=>"archive-uncertain",
    QuickHostNotice::CleanupPending=>"cleanup-pending",QuickHostNotice::Stopped=>"stopped",
    QuickHostNotice::Withheld=>"withheld",QuickHostNotice::Pausing=>"pausing",
    QuickHostNotice::LaunchNotAdmitted=>"launch-not-admitted",QuickHostNotice::MaterialReviewChanged=>"material-review-changed",
    QuickHostNotice::MaterialQuestionRejected=>"material-question-rejected",
}}
/// Move-only, NOT serialized. The existing owner review must show the exact
/// details in the trusted native surface; only that surface can decide. It
/// cannot be regenerated from a page-side command or partial summary.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum NativeQuickReviewDetails{
    Launch(QuickLaunchProjection),Materials(QuickMaterialReviewProjection),
}
pub(super) struct NativeQuickReview{
    owner:Weak<()>,scope:String,epoch:u64,key:QuickAssistantViewKey,details:NativeQuickReviewDetails,
}
impl NativeQuickReview{
    pub(super) fn details(&self)->&NativeQuickReviewDetails{&self.details}
}
fn review_details(s:&QuickAssistantSnapshot)->Option<NativeQuickReviewDetails>{
    s.launch_review.clone().map(NativeQuickReviewDetails::Launch)
        .or_else(||s.material_review.clone().map(NativeQuickReviewDetails::Materials))
}

/// One owner and one actual worker. Root/epoch/panel are native retained
/// witnesses; JSON ids can at most refer to the exact current view. History
/// is the port's actual bounded, verified archive plus actual live response.
/// Profile choices are ephemeral aliases, not registry keys or configurations.
pub(super) struct NativeQuickAssistantBridge{
    root:PathBuf,owner:Weak<()>,scope:String,epoch:u64,panel:Uuid,
    guard:ResultGuard,port:NativeQuickAssistantPort,last:Option<QuickAssistantSnapshot>,
    pending:Option<Uuid>,retired:bool,
}
impl NativeQuickAssistantBridge{
    /// Only the native owner may call this when opening the actual overlay.
    /// A former owner/overlay still retiring must not get a replacement worker.
    pub(super) fn open(root:&Path,owner:&Arc<()>,scope:String,epoch:u64,guard:ResultGuard,
        prior:Option<&QuickWorkerRetirement>)->Result<Self>{
        ensure!(root.is_absolute()&&root.canonicalize()?==root&&valid_scope(&scope)&&epoch>0,"Invalid Quick Assistant owner");
        ensure!(prior.is_none_or(|w|w.done.load(std::sync::atomic::Ordering::Acquire)&&!w.unresolved.load(std::sync::atomic::Ordering::Acquire)),
            "Previous Quick Assistant retirement is unresolved");
        let panel=Uuid::new_v4();
        let port=NativeQuickAssistantPort::spawn_with_library(panel,guard.clone(),root.to_owned())?;
        Ok(Self{root:root.to_owned(),owner:Arc::downgrade(owner),scope,epoch,panel,guard,port,last:None,pending:None,retired:false})
    }
    fn current(&self,root:&Path,owner:&Arc<()>)->bool{
        !self.retired&&self.root==root&&self.owner.upgrade().is_some_and(|o|Arc::ptr_eq(&o,owner))
    }
    /// Owner/root change is retirement, not transfer to an equally named
    /// root. The caller retains the returned watch until actual reap/archive.
    pub(super) fn reconcile(&mut self,root:&Path,owner:&Arc<()>)->Result<Option<Arc<QuickWorkerRetirement>>>{
        if !self.current(root,owner){return self.retire(QuickAssistantRetire::OwnerChanged).map(Some);}Ok(None)
    }
    pub(super) fn retire(&mut self,reason:QuickAssistantRetire)->Result<Arc<QuickWorkerRetirement>>{
        if !self.retired{self.port.retire(self.panel,reason)?;self.retired=true;self.last=None;self.pending=None;}
        Ok(self.port.retirement_watch())
    }
    fn poll(&mut self,root:&Path,owner:&Arc<()>)->Result<QuickAssistantSnapshot>{
        if !self.current(root,owner){let _=self.retire(QuickAssistantRetire::OwnerChanged);anyhow::bail!("Quick Assistant owner changed");}
        // Nonblocking actual owner observation; stale receipt can never
        // overwrite newer history or clear a pending request.
        let s=self.port.snapshot()?;
        ensure!(s.valid(self.panel)&&self.last.as_ref().is_none_or(|old|s.revision>old.revision||&s==old),
            "Quick Assistant snapshot changed");
        if self.pending.is_some_and(|p|s.ack.is_some_and(|a|a.request==p)){self.pending=None;}
        self.last=Some(s.clone());Ok(s)
    }
    fn key(s:&QuickAssistantSnapshot)->QuickAssistantViewKey{QuickAssistantViewKey{panel:s.panel,revision:s.revision}}
    pub(super) fn snapshot(&mut self,root:&Path,owner:&Arc<()>)->Result<Value>{
        let s=self.poll(root,owner)?;
        let pending=self.pending.is_some();
        let review=review_details(&s).map(|r|match r{NativeQuickReviewDetails::Launch(_)=>"launch",NativeQuickReviewDetails::Materials(_)=>"materials"});
        let value=json!({
            "version":1,"scope":self.scope,"epoch":self.epoch.to_string(),"panel":self.panel.to_string(),"revision":s.revision.to_string(),
            "phase":phase(s.phase),"pending":self.pending.map(|v|v.to_string()),
            "messages":s.messages.iter().map(|m|json!({"human":m.human,"text":m.text})).collect::<Vec<_>>(),
            "activeResponse":s.active_response,"modelLabel":s.model_label,
            "contextUsed":s.context_used.map(|v|v.to_string()),"contextSize":s.context_size.map(|v|v.to_string()),
            "canEdit":s.can_edit&&!pending,"canNew":s.can_new&&!pending,"canSend":s.can_send&&!pending&&s.materials.is_empty(),
            "canPause":s.can_pause&&!pending,"canMaterial":s.can_material&&!pending,
            "profiles":s.profiles.iter().map(|p|json!({"alias":p.id.to_string(),"label":p.label})).collect::<Vec<_>>(),
            "nativeReviewRequired":review,
            "ack":s.ack.map(|a|json!({"request":a.request.to_string(),"outcome":outcome(a.outcome)})),
            // The page has no archive id, filesystem locator or secondary
            // archive writer. A native owner can refresh existing history
            // using the original exact archive stamp, not this display value.
            "archiveRevision":s.archive.map(|a|a.revision.to_string()),
            "historyTruncated":s.history_truncated,"liveIncomplete":s.live_incomplete,
            "notice":s.notice.map(notice),"materials":s.materials,
        });
        self.guard.check_json(&value)?;
        let bytes=serde_json::to_vec(&value)?;
        ensure!(bytes.len()<=MAX_VIEW_WIRE,"Quick Assistant projection too large");self.guard.check_bytes(&bytes)?;
        Ok(value)
    }
    /// This receipt means actual owner mailbox admission only. No optimistic
    /// transcript addition or successful/failed model result is synthesized.
    fn enqueue(&mut self,s:&QuickAssistantSnapshot,action:QuickAssistantAction)->Result<Value>{
        ensure!(self.pending.is_none(),"Quick Assistant request pending");
        let request=Uuid::new_v4();
        let state=match self.port.request(Self::key(s),request,action){
            QuickAssistantReceipt::Queued=>{self.pending=Some(request);"queued"},
            QuickAssistantReceipt::Rejected=>"rejected",
            QuickAssistantReceipt::Unconfirmed=>{self.pending=Some(request);"unconfirmed"},
        };
        Ok(json!({"request":request.to_string(),"receipt":state}))
    }
    /// Call only from the reviewed native workbench owner, after its explicit
    /// page input. Never expose this method as an arbitrary read-route action.
    pub(super) fn request(&mut self,root:&Path,owner:&Arc<()>,raw:&[u8])->Result<Value>{
        ensure!(raw.len()<=MAX_INTENT_BYTES,"Quick Assistant intent too large");
        let intent:Intent=serde_json::from_slice(raw)?;
        ensure!(intent.version==1&&intent.scope==self.scope&&intent.epoch==self.epoch.to_string()
            &&intent.panel==self.panel.to_string(),"Quick Assistant view changed");
        let s=self.poll(root,owner)?;
        ensure!(intent.revision==s.revision.to_string()&&self.pending.is_none(),"Quick Assistant view changed");
        let action=match intent.command{
            Command::New{} if s.can_new=>QuickAssistantAction::NewConversation,
            Command::SelectProfile{alias}=>{let id=exact_uuid(&alias)?;
                ensure!(s.profiles.iter().any(|p|p.id==id),"Quick Assistant choice changed");QuickAssistantAction::SelectProfile(id)},
            Command::Send{text} if s.can_send&&s.materials.is_empty()&&!text.trim().is_empty()&&text.len()<=MAX_TEXT_BYTES=>QuickAssistantAction::Send(text),
            Command::Pause{} if s.can_pause=>QuickAssistantAction::Pause,
            Command::RemoveMaterial{index} if s.can_material&&index<s.materials.len()=>QuickAssistantAction::RemoveMaterial(index),
            Command::PrepareMaterial{question} if s.can_material&&!s.materials.is_empty()&&!question.trim().is_empty()&&question.len()<=MAX_MATERIAL_QUESTION_BYTES=>
                QuickAssistantAction::PrepareMaterial(question),
            _=>anyhow::bail!("Quick Assistant action unavailable"),
        };
        self.enqueue(&s,action)
    }
    /// Native owner selection only. The caller must take it from the current
    /// native library chooser or exact reader/editor selection; not a string
    /// reconstructed from a page-side material id or pasted path.
    pub(super) fn add_literature(&mut self,root:&Path,owner:&Arc<()>,key:QuickAssistantViewKey,selected:QuickLiteratureChoice)->Result<Value>{
        let s=self.poll(root,owner)?;
        ensure!(Self::key(&s)==key&&s.can_material&&s.materials.len()<MAX_MATERIAL_ITEMS,"Quick Assistant material selection changed");
        self.enqueue(&s,QuickAssistantAction::AddLiterature{unit:selected.unit,revision:selected.revision})
    }
    pub(super) fn add_excerpt(&mut self,root:&Path,owner:&Arc<()>,key:QuickAssistantViewKey,selected:QuickExcerptSelection)->Result<Value>{
        let s=self.poll(root,owner)?;
        ensure!(Self::key(&s)==key&&s.can_material&&s.materials.len()<MAX_MATERIAL_ITEMS,"Quick Assistant material selection changed");
        self.enqueue(&s,QuickAssistantAction::AddExcerpt(selected))
    }
    /// Real native review rendering receives this exact complete typed value.
    /// No paths/argv or private material authority are serialized to the page.
    pub(super) fn owner_review(&mut self,root:&Path,owner:&Arc<()>)->Result<NativeQuickReview>{
        let s=self.poll(root,owner)?;
        ensure!(self.pending.is_none(),"Quick Assistant request pending");
        let details=review_details(&s).context("No current Quick Assistant review")?;
        Ok(NativeQuickReview{owner:Arc::downgrade(owner),scope:self.scope.clone(),epoch:self.epoch,key:Self::key(&s),details})
    }
    /// Consume the actual native decision; closing the native review uses
    /// approved=false. A changed revision/details or scope must be re-presented,
    /// never retried on the user's previous decision.
    pub(super) fn finish_owner_review(&mut self,root:&Path,owner:&Arc<()>,review:NativeQuickReview,approved:bool)->Result<Value>{
        let s=self.poll(root,owner)?;
        ensure!(review.owner.upgrade().is_some_and(|o|Arc::ptr_eq(&o,owner))&&review.scope==self.scope&&review.epoch==self.epoch
            &&review.key==Self::key(&s)&&review_details(&s).as_ref()==Some(&review.details),"Quick Assistant review changed");
        let action=match (review.details,approved){
            (NativeQuickReviewDetails::Launch(r),true)=>{self.guard.check_json(&r.details.guard_value())?;QuickAssistantAction::ApproveLaunch(r.id)},
            (NativeQuickReviewDetails::Launch(r),false)=>QuickAssistantAction::DenyLaunch(r.id),
            (NativeQuickReviewDetails::Materials(r),true)=>{self.guard.check_bytes(r.question.as_bytes())?;self.guard.check_bytes(r.visible.as_bytes())?;QuickAssistantAction::ApproveMaterial(r.id)},
            (NativeQuickReviewDetails::Materials(r),false)=>QuickAssistantAction::DenyMaterial(r.id),
        };
        self.enqueue(&s,action)
    }
    pub(super) fn native_key(&mut self,root:&Path,owner:&Arc<()>)->Result<QuickAssistantViewKey>{
        let s=self.poll(root,owner)?;Ok(Self::key(&s))
    }
    pub(super) fn archive_stamp(&mut self,root:&Path,owner:&Arc<()>)->Result<Option<QuickArchiveStamp>>{
        Ok(self.poll(root,owner)?.archive)
    }
}
impl Drop for NativeQuickAssistantBridge{
    fn drop(&mut self){let _=self.retire(QuickAssistantRetire::OwnerReleased);}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn closed_page_protocol_cannot_approve_or_construct_material_authority(){
        let base=json!({"version":1,"scope":"a".repeat(64),"epoch":"1","panel":Uuid::new_v4().to_string(),"revision":"2","command":{"kind":"new"}});
        assert!(serde_json::from_value::<Intent>(base.clone()).is_ok());
        let mut pause=base.clone();pause["command"]=json!({"kind":"pause"});
        assert!(serde_json::from_value::<Intent>(pause).is_ok());
        for command in [
            json!({"kind":"new","path":"/private/file.txt"}),
            json!({"kind":"pause","approve":true}),
            json!({"kind":"approve-launch","id":Uuid::new_v4().to_string()}),
            json!({"kind":"approve-material","id":Uuid::new_v4().to_string()}),
            json!({"kind":"add-literature","unit":Uuid::new_v4().to_string()}),
            json!({"kind":"add-excerpt","path":"/private/file.txt"}),
            json!({"kind":"select-profile","id":"raw-profile"}),
            json!({"kind":"send","text":"test","path":"/private/file.txt"}),
            json!({"kind":"translate","text":"test"}),
        ]{
            let mut raw=base.clone();raw["command"]=command;
            assert!(serde_json::from_value::<Intent>(raw).is_err());
        }
        // Raw ingress must reject duplicate keys, not normalize with a
        // serde_json::Value first. Empty commands are struct variants, not
        // internally-tagged unit visitors that silently ignore fields.
        let valid=serde_json::to_string(&base).unwrap();
        for malformed in [
            valid.replace("\"kind\":\"new\"","\"kind\":\"new\",\"kind\":\"new\""),
            valid.replace("\"command\":{","\"command\":{\"kind\":\"pause\"},\"command\":{"),
            valid.replace("\"version\":1","\"version\":1,\"version\":1"),
        ]{
            assert_ne!(malformed,valid);
            assert!(serde_json::from_slice::<Intent>(malformed.as_bytes()).is_err());
        }
        assert!(exact_uuid(&Uuid::new_v4().to_string()).is_ok());
        assert!(exact_uuid("00000000-0000-0000-0000-000000000000").is_err());
        assert!(!valid_scope(&"0".repeat(64)));
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="isolated controlled local ACP; compiled native GUI test binary required"]
    fn actual_native_quick_host_material_review_and_retirement()->Result<()>{
        use std::{fs,process::Command};
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        for folder in ["home","config","tmp"]{fs::create_dir(root.join(folder))?;}
        let child=Command::new(std::env::current_exe()?).env_clear().env("PATH","/usr/bin:/bin")
            .env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config")).env("TMPDIR",root.join("tmp"))
            .env("LITSHOP_TEST_NATIVE_QUICK_HOST",&root)
            .args(["--exact","native_quick_assistant_bridge::tests::actual_native_quick_host_child","--ignored","--nocapture"]).output()?;
        let stdout=String::from_utf8_lossy(&child.stdout);let stderr=String::from_utf8_lossy(&child.stderr);
        ensure!(child.status.success()&&stdout.contains("actual_native_quick_host_child ... ok"),"Controlled quick host child failed: {stdout}\n{stderr}");Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="isolated parent fixture only"]
    fn actual_native_quick_host_child()->Result<()>{
        use litshop_plugins::agent_profiles::{default_registry_path,AgentRegistry,AgentProfile};
        use std::{fs,os::unix::fs::PermissionsExt,thread,time::{Duration,Instant},sync::atomic::Ordering};
        let root=PathBuf::from(std::env::var_os("LITSHOP_TEST_NATIVE_QUICK_HOST").context("Run isolated parent only")?);
        let registry_path=default_registry_path()?;
        ensure!(root.canonicalize()?==root&&registry_path==root.join("config/litshop/agent-profiles.json")&&!registry_path.exists()
            &&std::env::var_os("HOME")==Some(root.join("home").into_os_string())&&std::env::var_os("TMPDIR")==Some(root.join("tmp").into_os_string()),"Fixture not isolated");
        let library_root=root.join("library");let mut library=litshop_core::Library::open(&library_root)?;
        let unit=library.create("Selected paper")?;let file=root.join("not-sent-managed.txt");
        let doc="UNSELECTED_BEFORE\nSelected result 中文\nUNSELECTED_AFTER";fs::write(&file,doc)?;library.add_attachment(&unit,&file)?;
        let m=library.load(&unit)?;let a=m.attachments[0].clone();let q="Selected result 中文";let at=doc.find(q).unwrap();
        let exe=root.join("quick-material-peer");fs::write(&exe,include_str!("../../litshop-research/tests/fixtures/quick_assistant_material_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut p=AgentProfile::new("Controlled native material".into(),exe)?;p.timeout_seconds=10;
        let mut registry=AgentRegistry::load(&registry_path)?;registry.insert(p)?;registry.save(&registry_path)?;
        let owner=Arc::new(());let mut host=NativeQuickAssistantBridge::open(&library_root,&owner,"a".repeat(64),1,ResultGuard::default(),None)?;
        fn wait(host:&mut NativeQuickAssistantBridge,root:&Path,owner:&Arc<()>,check:impl Fn(&Value)->bool)->Result<Value>{
            let deadline=Instant::now()+Duration::from_secs(18);
            loop{if let Ok(s)=host.snapshot(root,owner){if check(&s){return Ok(s);}}ensure!(Instant::now()<deadline,"Native quick host projection timed out");thread::sleep(Duration::from_millis(20));}
        }
        fn wire(s:&Value,command:Value)->Result<Vec<u8>>{Ok(serde_json::to_vec(&json!({"version":1,"scope":s["scope"],"epoch":s["epoch"],"panel":s["panel"],"revision":s["revision"],"command":command}))?)}
        fn accepted(host:&mut NativeQuickAssistantBridge,root:&Path,owner:&Arc<()>,receipt:Value)->Result<Value>{
            assert_eq!(receipt["receipt"],"queued");let request=receipt["request"].clone();
            let next=wait(host,root,owner,|s|s["ack"]["request"]==request)?;
            assert_eq!(next["ack"]["outcome"],"accepted");Ok(next)
        }
        let idle=wait(&mut host,&library_root,&owner,|s|s["canNew"]==true)?;
        assert!(!registry_path.with_file_name("research-chats.sqlite3").exists());
        let new=wire(&idle,json!({"kind":"new"}))?;
        let receipt=host.request(&library_root,&owner,&new)?;
        assert!(host.request(&library_root,&owner,&new).is_err());
        let choices=accepted(&mut host,&library_root,&owner,receipt)?;
        let alias=choices["profiles"][0]["alias"].as_str().context("Missing actual Assistant choice")?;
        let pick=wire(&choices,json!({"kind":"select-profile","alias":alias}))?;
        let receipt=host.request(&library_root,&owner,&pick)?;
        let reviewed=accepted(&mut host,&library_root,&owner,receipt)?;
        assert_eq!(reviewed["nativeReviewRequired"],"launch");
        let display=serde_json::to_string(&reviewed)?;
        assert!(!display.contains(root.to_str().unwrap())&&!display.contains("quick-material-peer")&&!display.contains("arguments"));
        assert!(host.request(&library_root,&owner,&wire(&reviewed,json!({"kind":"approve-launch","id":Uuid::new_v4().to_string()}))?).is_err());
        let review=host.owner_review(&library_root,&owner)?;
        assert!(matches!(review.details(),NativeQuickReviewDetails::Launch(r) if r.details.program_path.ends_with("quick-material-peer")));
        let receipt=host.finish_owner_review(&library_root,&owner,review,true)?;
        accepted(&mut host,&library_root,&owner,receipt)?;
        wait(&mut host,&library_root,&owner,|s|s["canMaterial"]==true)?;
        let key=host.native_key(&library_root,&owner)?;
        let receipt=host.add_literature(&library_root,&owner,key,QuickLiteratureChoice{unit:unit.clone(),revision:m.revision,title:"Selected paper".into()})?;
        accepted(&mut host,&library_root,&owner,receipt)?;
        let key=host.native_key(&library_root,&owner)?;
        let receipt=host.add_excerpt(&library_root,&owner,key,QuickExcerptSelection::Managed{unit,revision:m.revision,attachment:a.id,version:a.version,sha256:a.sha256,range:at..at+q.len(),quote:q.into()})?;
        let selected=accepted(&mut host,&library_root,&owner,receipt)?;
        assert_eq!(selected["materials"].as_array().unwrap().len(),2);
        assert!(!serde_json::to_string(&selected)?.contains("UNSELECTED_"));
        assert!(host.request(&library_root,&owner,&wire(&selected,json!({"kind":"send","text":"Bypass"}))?).is_err());
        let receipt=host.request(&library_root,&owner,&wire(&selected,json!({"kind":"prepare-material","question":"Explain selected evidence"}))?)?;
        let review=accepted(&mut host,&library_root,&owner,receipt)?;
        assert_eq!(review["nativeReviewRequired"],"materials");assert!(!root.join("material-prompted").exists());
        let rejected=host.owner_review(&library_root,&owner)?;
        let stale=host.owner_review(&library_root,&owner)?;
        let receipt=host.finish_owner_review(&library_root,&owner,rejected,false)?;
        let selected=accepted(&mut host,&library_root,&owner,receipt)?;
        assert!(host.finish_owner_review(&library_root,&owner,stale,true).is_err());
        let receipt=host.request(&library_root,&owner,&wire(&selected,json!({"kind":"prepare-material","question":"Explain selected evidence"}))?)?;
        accepted(&mut host,&library_root,&owner,receipt)?;
        let review=host.owner_review(&library_root,&owner)?;
        let visible=match review.details(){NativeQuickReviewDetails::Materials(r)=>r.visible.clone(),_=>anyhow::bail!("Missing actual material review")};
        assert!(visible.contains(q)&&!visible.contains("UNSELECTED_")&&!visible.contains(root.to_str().unwrap()));
        let receipt=host.finish_owner_review(&library_root,&owner,review,true)?;
        accepted(&mut host,&library_root,&owner,receipt)?;
        let done=wait(&mut host,&library_root,&owner,|s|s["canSend"]==true&&s["messages"].as_array().is_some_and(|m|m.len()==2))?;
        assert_eq!(done["messages"][0]["text"],visible);assert_eq!(done["messages"][1]["text"],"Material answer");
        assert!(host.archive_stamp(&library_root,&owner)?.is_some());
        assert_eq!(fs::read_to_string(root.join("material-prompted"))?,"1\n");
        let other=Arc::new(());let watch=host.reconcile(&library_root,&other)?.context("Owner retirement missing")?;
        assert!(host.snapshot(&library_root,&other).is_err());
        let deadline=Instant::now()+Duration::from_secs(18);
        while !watch.done.load(Ordering::Acquire){ensure!(Instant::now()<deadline,"Native quick host retirement timed out");thread::sleep(Duration::from_millis(20));}
        assert!(!watch.unresolved.load(Ordering::Acquire));Ok(())
    }
}
