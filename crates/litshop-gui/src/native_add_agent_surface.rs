//! Physical, dedicated Add Agent child inside the existing OwnedDialog frame.
//! Native path selection, candidate/install/auth reviews and actual registry
//! Save remain the original AgentWindow's business handlers.
use super::*;
use super::catalog_ui::native_add_agent_draft::{NativeAddAgentDraftOwner,NativeAddAgentIntent,NativeAddAgentOutcome};
use litshop_native_webview_host_poc::{protocol::AddAgentRequest,windows_host::{AddAgentSurface,CapturedOwnerWindow,OwnerBinding,WebContext}};
use std::{cell::Cell,rc::Rc,time::{Duration,Instant}};
use uuid::Uuid;
#[derive(Default)]
struct Control{binding:Rc<OwnerBinding>,started:Cell<bool>,live:Cell<bool>,retire:Cell<bool>,details:Cell<bool>}
#[derive(Default)]
pub(super) struct NativeAddOwnerSurface(Rc<Control>);
impl NativeAddOwnerSurface{
 pub(super) fn presenting(&self)->bool{self.0.live.get()}
 pub(super) fn details_visible(&self)->bool{self.0.details.get()&&!self.0.retire.get()}
 pub(super) fn return_from_details(&self){self.0.details.set(false)}
 pub(super) fn close_may_proceed(&self)->bool{
  let c=&self.0;
  if !c.live.get()&&(c.binding.ordinary_close_ready()||c.binding.cleanup_uncertain()){return true}
  c.retire.set(true);let _=c.binding.defer_forwarded_close();let _=c.binding.conceal_surface();false
 }
}
struct Input{pin:CapturedOwnerWindow,rect:[f64;4],scale:f64,available:bool,active:bool}
struct Runtime{
 bridge:NativeAddAgentDraftOwner,host:AddAgentSurface,context:Option<WebContext>,profile:Option<tempfile::TempDir>,
 geometry:Option<([f64;4],f64)>,boot:Instant,
}
impl Runtime{
 fn attach(input:&Input,c:&Control,bridge:NativeAddAgentDraftOwner)->Result<Self>{
  let profile=tempfile::Builder::new().prefix("litshop-add-agent-").tempdir()?;
  let mut context=WebContext::new(Some(profile.path().to_path_buf()));
  let binding=format!("{}{}",Uuid::new_v4().simple(),Uuid::new_v4().simple());
  let host=match unsafe{AddAgentSurface::attach(&input.pin,&c.binding,&mut context,binding,bridge.scope())}{
   Ok(h)=>h,Err(_)=>{drop(context);if c.binding.cleanup_uncertain(){let _=profile.keep();}else{let _=profile.close();}return Err(anyhow!("Add Agent surface unavailable"))}
  };
  Ok(Self{bridge,host,context:Some(context),profile:Some(profile),geometry:None,boot:Instant::now()})
 }
 fn show(&mut self,input:&Input,c:&Control)->Result<bool>{
  let shape=(input.rect,input.scale);
  if self.geometry!=Some(shape){
   self.host.show(&input.pin,&c.binding,input.rect,input.scale).map_err(|_|anyhow!("Add Agent child bounds unavailable"))?;
   self.geometry=Some(shape);
  }
  self.host.tick(&input.pin,&c.binding).map_err(|_|anyhow!("Add Agent document unavailable"))
 }
 /// After conceal success, destroy COM child and private profile before the
 /// actual picker/review. Do not retire bridge yet: its exact move-only
 /// handoff is still needed. Drop/retire later revokes any unused receipt.
 fn close_surface(&mut self)->bool{
  let closed=self.host.close().is_ok();self.context.take();
  if let Some(profile)=self.profile.take(){if closed{let _=profile.close();}else{let _=profile.keep();}}
  closed
 }
 fn retire(mut self,c:&Control){
  self.bridge.retire();let _=c.binding.conceal_surface();self.close_surface();
 }
}
impl Drop for Runtime{fn drop(&mut self){if self.profile.is_some(){self.bridge.retire();self.close_surface();}}}
impl AgentWindow{
 pub(super) fn start_native_add_surface(&mut self,window:&Window,cx:&mut Context<Self>){
  if !self.add_profile_dialog||!self.embedded||self.add_receipt.is_none(){return}
  let c=self.native_add_surface.0.clone();if c.started.replace(true){return}
  let executor=cx.background_executor().clone();
  cx.spawn_in(window,async move|weak,cx|{
   let mut runtime:Option<Runtime>=None;
   let mut pinned:Option<CapturedOwnerWindow>=None;
   let begin=Instant::now();
   loop{
    executor.timer(Duration::from_millis(40)).await;
    if weak.upgrade().is_none()||!c.binding.owner_window_live(){c.retire.set(true)}
    if c.retire.get()||c.binding.deferred_close_pending(){
     if let Some(r)=runtime.take(){r.retire(&c)}c.live.set(false);c.details.set(false);
     if c.binding.deferred_close_pending(){if let Some(pin)=pinned.as_ref(){if c.binding.replay_deferred_close(pin).is_err(){continue}}}
     let _=cx.update(|_,app|weak.update(app,|_,cx|cx.notify()));break
    }
    if c.binding.close_dispatch_pending(){continue}
    let captured=cx.update(|window,app|weak.update(app,|owner,cx|{
     if !owner.add_profile_dialog||!owner.embedded||owner.add_committed||owner.add_close_pending||owner.closing.load(Ordering::Acquire){return None}
     let vp=window.viewport_size();let header=f64::from(f32::from(crate::window_chrome::header_height()));
     let pin=c.binding.capture(window).ok()?;
     let available=NativeAddAgentDraftOwner::can_present(owner,window,cx)&&!c.details.get();
     Some(Input{pin,rect:[0.,header,f64::from(f32::from(vp.width)),f64::from(f32::from(vp.height))-header],
      scale:f64::from(window.scale_factor()),available,active:window.is_window_active()})
    })).ok().and_then(|v|v.ok()).flatten();
    let Some(input)=captured else{
     if pinned.is_none()&&begin.elapsed()<Duration::from_secs(2){continue}
     c.retire.set(true);continue
    };
    if pinned.is_none(){pinned=cx.update(|window,_|c.binding.capture(window).ok()).ok().flatten();}
    if runtime.is_none(){
     // Actual file_picker::active is set synchronously by its owner request;
     // all native catalog jobs/dialogs/auth keep can_present false. Explicit
     // manual path/argv stays native until user clicks the return action.
     if !input.available||!input.active{continue}
     let bridge=cx.update(|window,app|weak.update(app,|owner,cx|NativeAddAgentDraftOwner::new(owner,window,cx))).ok().and_then(|v|v.ok()).flatten();
     let Some(bridge)=bridge else{c.retire.set(true);continue};
     c.live.set(true);
     match Runtime::attach(&input,&c,bridge){
      Ok(r)=>{runtime=Some(r);let _=cx.update(|_,app|weak.update(app,|_,cx|cx.notify()));}
      Err(_)=>{c.live.set(false);c.retire.set(true);continue}
     }
    }
    let r=runtime.as_mut().expect("actual Add Agent surface");
    if !input.available{c.retire.set(true);continue}
    if !r.show(&input,&c).unwrap_or(false){c.retire.set(true);continue}
    if let Some(job)=r.host.take(){
     match job.request(){
      AddAgentRequest::Read{..}=>{
       let value=cx.update(|window,app|weak.update(app,|owner,cx|{
        if !job.current()||c.binding.current_native_cookie(window).is_err(){return None}
        r.bridge.read(owner,window,cx)
       })).ok().and_then(|v|v.ok()).flatten();
       if !value.is_some_and(|v|r.host.complete_read(job,v).unwrap_or(false)){c.retire.set(true)}
      },
      AddAgentRequest::Command{..}=>{
       // Require the exact current physical receipt and corresponding
       // actual draft witness before hiding the surface. This does no I/O.
       let prepared=job.intent_body().and_then(NativeAddAgentIntent::decode).and_then(|intent|{
        cx.update(|window,app|weak.update(app,|owner,cx|{
         if !job.current()||c.binding.current_native_cookie(window).is_err(){return None}
         r.bridge.prepare(owner,window,cx,intent)
        })).ok().and_then(|v|v.ok()).flatten()
       });
       let Some(admission)=prepared else{c.retire.set(true);continue};
       let manual=admission.manual_details();
       if !r.host.conceal_for_handoff(&input.pin,&c.binding,job).unwrap_or(false){c.retire.set(true);continue}
       if !r.close_surface(){c.retire.set(true);continue}
       c.live.set(false);
       // Native close can be reentrant while Wry destroys the surface. A
       // deferred owner close wins over any not-yet-dispatched action.
       if c.retire.get()||c.binding.deferred_close_pending()||c.binding.close_dispatch_pending(){continue}
       c.details.set(manual);
       let result=cx.update(|window,app|weak.update(app,|owner,cx|{
        if c.binding.current_native_cookie(window).is_err(){return NativeAddAgentOutcome::Rejected}
        admission.dispatch(owner,window,cx)
       })).ok().and_then(|v|v.ok()).unwrap_or(NativeAddAgentOutcome::Rejected);
       // Old bridge/physical document retired; next mount receives a new
       // scope and fresh witness, never a consumed action or old draft.
       drop(runtime.take());
       if result!=NativeAddAgentOutcome::NativeForm{c.retire.set(true);c.details.set(false)}
       let _=cx.update(|_,app|weak.update(app,|_,cx|cx.notify()));
      },
     }
    }else if r.boot.elapsed()>Duration::from_secs(20)&&!r.host.has_snapshot(){c.retire.set(true)}
   }
  }).detach();
 }
}
