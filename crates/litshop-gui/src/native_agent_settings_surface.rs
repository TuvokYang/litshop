//! Actual dedicated AgentWindow owner. The existing GPUI form/review/save is
//! still authoritative. Only the list presentation is WebView; on a native
//! handoff the exact private child is hidden before any form is dispatched.
use super::*;
use super::native_agent_settings_bridge::{NativeAgentSettingsBridge,NativeSettingsPresentation,NativeSettingsReadCompletion,NativeSettingsIntent,NativeSettingsHandoffOutcome,NativeSettingsDefaultsOutcome};
use litshop_native_webview_host_poc::{protocol::{SettingsRequest,SettingsCommand,SettingsDefaultsResult,SettingsGlobalBuiltinResult,SettingsGlobalRulesResult},windows_host::{CapturedOwnerWindow,OwnerBinding,SettingsJob,SettingsSurface,WebContext}};
use litshop_rpc::native_agent_settings_view::{NativeGlobalBuiltinPublication,NativeGlobalRulesPublication};
use std::{cell::Cell,rc::{Rc,Weak},sync::mpsc,time::{Duration,Instant}};
use uuid::Uuid;
#[derive(Default)]
struct Control{
 binding:Rc<OwnerBinding>,started:Cell<bool>,live:Cell<bool>,retire:Cell<bool>,handoff:Cell<bool>,
}
#[derive(Default)]
struct SettingsOwners(BTreeMap<u64,Weak<Control>>);
impl gpui::Global for SettingsOwners{}
#[derive(Default)]
pub(super) struct NativeSettingsSurface(Rc<Control>);
impl NativeSettingsSurface{
 pub(super) fn returning_from_native_form(&self)->bool{self.0.handoff.get()}
 pub(super) fn close_may_proceed(&self)->bool{
  let c=&self.0;
  if !c.live.get()&&c.binding.ordinary_close_ready(){return true}
  if !c.live.get()&&c.binding.cleanup_uncertain(){return true}
  c.retire.set(true);let _=c.binding.defer_forwarded_close();let _=c.binding.conceal_surface();false
 }
}
/// Any real owned dialog launched by this AgentWindow, including a native
/// form child, must not sit behind the HWND. The handoff case is already
/// concealed with its separate exact bridge receipt. No COM in this hook.
pub(crate) fn before_owned_modal(window:&Window,cx:&App)->Result<()>{
 let id=window.window_handle().window_id().as_u64();
 let Some(c)=cx.try_global::<SettingsOwners>().and_then(|o|o.0.get(&id)).and_then(Weak::upgrade)else{return Ok(())};
 if c.live.get(){c.binding.conceal_surface().map_err(|_|anyhow!("Native settings child is busy"))?;if !c.handoff.get(){c.retire.set(true)}}
 Ok(())
}
struct Input{pinned:CapturedOwnerWindow,rect:[f64;4],scale:f64}
fn measure_input(owner:&AgentWindow,window:&Window,cx:&App,control:&Control)->Option<Input>{
 if !owner.config_open||owner.add_profile_dialog||owner.embedded||owner.closing.load(Ordering::Acquire){return None}
 let workbench=owner.settings_owner.as_ref()?.upgrade()?;
 let wb=workbench.read(cx);if wb.root!=owner.library_root||wb.profiles.superseded_target().is_some(){return None}
 let vp=window.viewport_size();let header=f64::from(f32::from(crate::window_chrome::header_height()));
 let pinned=control.binding.capture(window).ok()?;
 Some(Input{pinned,rect:[0.,header,f64::from(f32::from(vp.width)),f64::from(f32::from(vp.height))-header],scale:f64::from(window.scale_factor())})
}
fn may_present(owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->bool{
 owner.config_open&&!owner.add_profile_dialog&&!owner.embedded&&!owner.profile_expanded&&!owner.settings_dirty(cx)&&
 !owner.global_extensions.dirty()&&!owner.global_extensions.busy()&&!crate::owned_dialog::active(window,cx)&&!crate::file_picker::active(window)&&
 owner.pending_delete.is_none()&&owner.review.is_none()&&owner.launch_review_job.is_none()&&owner.test_return.is_none()&&!owner.catalog.has_dialog()
}
struct Runtime{
 bridge:NativeAgentSettingsBridge,host:SettingsSurface,context:WebContext,profile:tempfile::TempDir,
 pending:Option<(SettingsJob,mpsc::Receiver<NativeSettingsReadCompletion>)>,pending_builtin:Option<(SettingsJob,mpsc::Receiver<NativeGlobalBuiltinPublication>)>,pending_rules:Option<(SettingsJob,mpsc::Receiver<NativeGlobalRulesPublication>)>,geometry:Option<([f64;4],f64)>,boot:Instant,
}
impl Runtime{
 // All native operations here are on actual foreground STA OUTSIDE a GPUI
 // update/borrow. Private browser temp profile lives until child teardown.
 fn attach(input:&Input,c:&Control,bridge:NativeAgentSettingsBridge)->Result<Self>{
  let profile=tempfile::Builder::new().prefix("litshop-native-settings-").tempdir()?;
  let mut context=WebContext::new(Some(profile.path().to_path_buf()));
  let binding=format!("{}{}",Uuid::new_v4().simple(),Uuid::new_v4().simple());
  let host=unsafe{SettingsSurface::attach(&input.pinned,&c.binding,&mut context,binding)}.map_err(|_|anyhow!("Native settings surface unavailable"))?;
  Ok(Self{bridge,host,context,profile,pending:None,pending_builtin:None,pending_rules:None,geometry:None,boot:Instant::now()})
 }
 fn retire(mut self){
  self.bridge.retire();self.pending.take();self.pending_builtin.take();self.pending_rules.take();let closed=self.host.close().is_ok();drop(self.host);drop(self.context);
  // Don't claim a successful teardown or delete a profile still owned by
  // an uncertain abnormal WebView child. Preserve it for OS cleanup.
  if closed{let _=self.profile.close();}else{let _=self.profile.keep();}
 }
 fn show(&mut self,input:&Input,c:&Control)->Result<bool>{
  let shape=(input.rect,input.scale);
  if self.geometry!=Some(shape){self.host.show(&input.pinned,&c.binding,input.rect,input.scale).map_err(|_|anyhow!("Native settings child layout unavailable"))?;self.geometry=Some(shape)}
  self.host.tick(&input.pinned,&c.binding).map_err(|_|anyhow!("Native settings document unavailable"))
 }
}
impl AgentWindow{
 pub(super) fn start_native_settings_surface(&mut self,window:&Window,cx:&mut Context<Self>){
  if !self.config_open||self.add_profile_dialog||self.embedded||self.settings_owner.is_none(){return}
  let control=self.native_settings_surface.0.clone();if control.started.replace(true){return}
  if !cx.has_global::<SettingsOwners>(){cx.set_global(SettingsOwners::default())}
  let id=window.window_handle().window_id().as_u64();
  let r=cx.global_mut::<SettingsOwners>();r.0.retain(|_,v|v.strong_count()!=0);r.0.insert(id,Rc::downgrade(&control));
  let executor=cx.background_executor().clone();let locale=match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>"zh-CN",crate::i18n::Locale::EnUs=>"en-US"};
  cx.spawn_in(window,async move|weak,cx|{
   let mut runtime:Option<Runtime>=None;let mut pinned:Option<CapturedOwnerWindow>=None;
   let mut handoff=false;
   loop{
    if weak.upgrade().is_none()||!control.binding.owner_window_live(){control.retire.set(true)}
    if control.retire.get()||control.binding.deferred_close_pending(){
     if let Some(r)=runtime.take(){r.retire()}control.live.set(false);control.handoff.set(false);
     if control.binding.deferred_close_pending(){if let Some(pin)=pinned.as_ref(){if control.binding.replay_deferred_close(pin).is_err(){executor.timer(Duration::from_millis(250)).await;continue}}}
     break
    }
    if control.binding.close_dispatch_pending(){executor.timer(Duration::from_millis(40)).await;continue}
    // Capture the actual owner cookie, library-open witness, and real
    // settings bridge while borrowing the original AgentWindow briefly.
    let input=cx.update(|window,app|weak.update(app,|owner,cx|{
      let input=measure_input(owner,window,cx,&control)?;
      Some((input,may_present(owner,window,cx),window.is_window_active()))
    })).ok().and_then(|v|v.ok()).flatten();
    let Some((input,available,active))=input else{control.retire.set(true);continue};
    // Keep exact pinned HWND across reentrant creation and native close replay.
    if pinned.is_none(){
     pinned=cx.update(|window,_|control.binding.capture(window).ok()).ok().flatten();
    }
    if handoff{
      // A concealed form does not pin an obsolete library-open epoch.
      let same=runtime.as_mut().is_some_and(|r|cx.update(|window,app|weak.update(app,|owner,cx|r.bridge.current(owner,window,cx)&&control.binding.current_native_cookie(window).is_ok())).ok().and_then(|v|v.ok()).unwrap_or(false));
      if !same{control.retire.set(true);continue}
      // No native form is hidden while edited/dirty, waiting for delete
      // confirmation, or owning another dialog. Only after the existing
      // form collapses/returns may the old document receive review-ended.
      if !available||!active{executor.timer(Duration::from_millis(40)).await;continue}
      if let Some(mut old)=runtime.take(){
       let _=old.host.finish_review(&input.pinned,&control.binding);old.retire();
      }
      control.handoff.set(false);control.live.set(false);handoff=false;
      // Return to a completely new physical document + binding/bridge.
      // Never resurrect the old view or replay the reviewed command.
    }
    if runtime.is_none(){
      if !available||!active{executor.timer(Duration::from_millis(40)).await;continue}
      let bridge=cx.update(|window,app|weak.update(app,|owner,cx|NativeAgentSettingsBridge::new(owner,window,cx))).ok().and_then(|v|v.ok()).flatten();
      let Some(bridge)=bridge else{control.retire.set(true);continue};
      control.live.set(true);
      match Runtime::attach(&input,&control,bridge){Ok(r)=>runtime=Some(r),Err(_)=>{control.live.set(false);control.retire.set(true);continue}}
    }
    let r=runtime.as_mut().expect("actual settings runtime");
    let same=cx.update(|window,app|weak.update(app,|owner,cx|r.bridge.current(owner,window,cx)&&control.binding.current_native_cookie(window).is_ok())).ok().and_then(|v|v.ok()).unwrap_or(false);
    if !same||!available{control.retire.set(true);continue}
    // Pixel geometry and WebView event dispatch happen outside GPUI borrow.
    match r.show(&input,&control){
     Ok(true)=>{},_=>{control.retire.set(true);continue}
    }
    if let Some((job,rx))=r.pending.take(){
     if !job.current(){control.retire.set(true);continue}
     match rx.try_recv(){
      Ok(completion)=>{
       let snapshot=cx.update(|window,app|weak.update(app,|owner,cx|r.bridge.complete_read(owner,window,cx,completion))).ok().and_then(|v|v.ok()).flatten();
       let bytes=snapshot.and_then(|v|serde_json::to_vec(&v).ok());
       if !bytes.is_some_and(|b|r.host.complete_read(job,b).unwrap_or(false)){control.retire.set(true);continue}
      },
      Err(mpsc::TryRecvError::Empty)=>r.pending=Some((job,rx)),
      Err(mpsc::TryRecvError::Disconnected)=>{control.retire.set(true);continue},
     }
    }
    if let Some((job,rx))=r.pending_builtin.take(){
     if !job.current(){control.retire.set(true);continue}
     match rx.try_recv(){
      Ok(actual)=>{
       // Real worker result only. Never show success on a stale owner or
       // automatically resubmit if commit/delivery was uncertain.
       let result=match actual{NativeGlobalBuiltinPublication::Applied=>SettingsGlobalBuiltinResult::Applied,
         NativeGlobalBuiltinPublication::Rejected=>SettingsGlobalBuiltinResult::Rejected,NativeGlobalBuiltinPublication::Uncertain=>SettingsGlobalBuiltinResult::Uncertain};
       if !r.host.complete_global_builtin(job,result).unwrap_or(false){control.retire.set(true);continue}
      },
      Err(mpsc::TryRecvError::Empty)=>r.pending_builtin=Some((job,rx)),
      Err(mpsc::TryRecvError::Disconnected)=>{control.retire.set(true);continue},
     }
    }
    if let Some((job,rx))=r.pending_rules.take(){
     if !job.current(){control.retire.set(true);continue}
     match rx.try_recv(){
      Ok(actual)=>{
       // Real worker result only. Never show success on a stale owner or
       // automatically resubmit if commit/delivery was uncertain.
       let result=match actual{NativeGlobalRulesPublication::Applied=>SettingsGlobalRulesResult::Applied,
         NativeGlobalRulesPublication::Rejected=>SettingsGlobalRulesResult::Rejected,NativeGlobalRulesPublication::Uncertain=>SettingsGlobalRulesResult::Uncertain};
       if !r.host.complete_global_rules(job,result).unwrap_or(false){control.retire.set(true);continue}
      },
      Err(mpsc::TryRecvError::Empty)=>r.pending_rules=Some((job,rx)),
      Err(mpsc::TryRecvError::Disconnected)=>{control.retire.set(true);continue},
     }
    }
    if r.pending.is_none()&&r.pending_builtin.is_none()&&r.pending_rules.is_none(){
      if let Some(job)=r.host.take(){
       match job.request(){
        SettingsRequest::Read{..}=>{
         let read=cx.update(|window,app|weak.update(app,|owner,cx|{
          job.current().then(||r.bridge.begin_read(owner,window,cx,locale,NativeSettingsPresentation::NativeFormHandoff)).flatten()
         })).ok().and_then(|v|v.ok()).flatten();
         let Some(read)=read else{control.retire.set(true);continue};
         let (tx,rx)=mpsc::channel();
         executor.spawn(async move{let _=tx.send(read.run());}).detach();
         r.pending=Some((job,rx));
        },
        SettingsRequest::Review{review,..}=>{
         let direct=matches!(&review.command,SettingsCommand::ApplyProfileDefaults{..}|SettingsCommand::ApplyProfileConfiguration{..});
         let intent=job.intent_body().and_then(|raw|serde_json::from_slice::<NativeSettingsIntent>(raw).ok());
         let admission=intent.and_then(|intent|cx.update(|window,app|weak.update(app,|owner,cx|{
          job.current().then(||r.bridge.prepare(owner,window,cx,intent)).flatten()
         })).ok().and_then(|v|v.ok()).flatten());
         if matches!(&review.command,SettingsCommand::ApplyGlobalBuiltin{..}){
          let worker=admission.and_then(|admission|cx.update(|window,app|weak.update(app,|owner,cx|{
            if job.current(){admission.global_builtin_job(owner,window,cx)}else{None}
          })).ok().and_then(|v|v.ok()).flatten());
          if let Some(worker)=worker{
           let physical_current=job.worker_current();let (tx,rx)=mpsc::channel();
           executor.spawn(async move{let _=tx.send(worker.run(physical_current));}).detach();
           r.pending_builtin=Some((job,rx));
          }else if !r.host.complete_global_builtin(job,SettingsGlobalBuiltinResult::Rejected).unwrap_or(false){control.retire.set(true)}
          continue;
         }
         if matches!(&review.command,SettingsCommand::ApplyGlobalRules{..}){
          let worker=admission.and_then(|admission|cx.update(|window,app|weak.update(app,|owner,cx|{
            if job.current(){admission.global_rules_job(owner,window,cx)}else{None}
          })).ok().and_then(|v|v.ok()).flatten());
          if let Some(worker)=worker{
           let physical_current=job.worker_current();let (tx,rx)=mpsc::channel();
           executor.spawn(async move{let _=tx.send(worker.run(physical_current));}).detach();
           r.pending_rules=Some((job,rx));
          }else if !r.host.complete_global_rules(job,SettingsGlobalRulesResult::Rejected).unwrap_or(false){control.retire.set(true)}
          continue;
         }
         if direct{
          // This named Apply does not open a GPUI form or a second Save.
          // Exact move-only owner receipt checks current physical request
          // again immediately before the real existing local registry CAS.
          let actual=admission.and_then(|admission|cx.update(|window,app|weak.update(app,|owner,cx|{
            if job.current(){admission.apply_defaults(owner,window,cx)}else{NativeSettingsDefaultsOutcome::Rejected}
          })).ok().and_then(|v|v.ok())).unwrap_or(NativeSettingsDefaultsOutcome::Rejected);
          let result=match actual{NativeSettingsDefaultsOutcome::Applied{profile_revision}=>SettingsDefaultsResult::Applied{profile_revision},
            NativeSettingsDefaultsOutcome::Rejected=>SettingsDefaultsResult::Rejected,NativeSettingsDefaultsOutcome::Uncertain=>SettingsDefaultsResult::Uncertain};
          if !r.host.complete_defaults(job,result).unwrap_or(false){control.retire.set(true)}
          // Host emits exact result then queues a fresh real read; never
          // re-submit the Apply even if publication was uncertain.
          continue;
         }
         let Some(admission)=admission else{control.retire.set(true);continue};
         // Consume physical job and truly conceal the child HWND **before**
         // native handler. No renderer data ever mutates or saves a form.
         if !r.host.conceal_for_review(&input.pinned,&control.binding,job).unwrap_or(false){control.retire.set(true);continue}
         control.handoff.set(true);handoff=true;
         let outcome=cx.update(|window,app|weak.update(app,|owner,cx|admission.dispatch(owner,window,cx))).ok().and_then(|v|v.ok()).unwrap_or(NativeSettingsHandoffOutcome::Rejected);
         // Review ended is emitted only on actual form return. Rejected
         // preparation/handler retires without replay or invented success.
         if outcome!=NativeSettingsHandoffOutcome::FormOpened{control.retire.set(true);continue}
        },
       }
      }else if r.boot.elapsed()>Duration::from_secs(20)&&!r.host.has_snapshot(){control.retire.set(true);continue}
    }
    executor.timer(Duration::from_millis(40)).await;
   }
  }).detach();
 }
}
