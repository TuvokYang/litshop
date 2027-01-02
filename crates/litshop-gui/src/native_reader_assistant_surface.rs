//! One physical WebView attached to the existing owned Dialog. No second
//! ReaderAssistantRuntime or generic route. Exact native reviews are still
//! the original GPUI controls: physically retire before they become visible.
use super::*;
use litshop_native_webview_host_poc::{protocol::ReaderAssistantRequest,windows_host::{CapturedOwnerWindow,OwnerBinding,ReaderAssistantSurface,WebContext}};
use std::{cell::Cell,rc::{Rc,Weak},collections::BTreeMap};
use uuid::Uuid;

#[derive(Default)]
struct Control{binding:Rc<OwnerBinding>,live:Cell<bool>,retire:Cell<bool>}
/// Retained by Dialog until the actual close replay arrives.
#[derive(Default)]
pub(super) struct NativeReaderAssistantControl(Rc<Control>);
#[derive(Default)]
struct Owners(BTreeMap<u64,Weak<Control>>);
impl gpui::Global for Owners{}
/// Close the child HWND before the real owned dialog releases its parent's
/// modality. Forwarded WM_CLOSE is replayed by exact owner cookie only.
pub(super) fn before_close(window:&Window,cx:&App)->bool{
 let id=window.window_handle().window_id().as_u64();
 let Some(c)=cx.try_global::<Owners>().and_then(|v|v.0.get(&id)).and_then(Weak::upgrade)else{return true};
 if !c.live.get()&&(c.binding.ordinary_close_ready()||c.binding.cleanup_uncertain()){return true}
 c.retire.set(true);let _=c.binding.defer_forwarded_close();let _=c.binding.conceal_surface();false
}
struct Input{pin:CapturedOwnerWindow,rect:[f64;4],scale:f64,scope:String,available:bool,active:bool,generation:u64}
fn input(owner:&mut Dialog,window:&Window,cx:&mut Context<Dialog>,control:&Control)->Option<Input>{
 if !owner.owner_current(window,cx){return None}
 let vp=window.viewport_size();let header=f64::from(f32::from(crate::window_chrome::header_height()));
 let pin=control.binding.capture(window).ok()?;
 // Existing prompt/launch review, missing model Settings guidance and actual
 // retryable save failure stay in the native child. Summary has no migrated
 // input/command surface. Never render a disabled fake review in Angular.
 let available=owner.purpose!=ReaderAssistantKind::Summary&&owner.launch.is_none()&&owner.prompt.is_none()
  &&!(owner.profiles_loaded&&owner.selected.is_none())
  &&!(owner.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())&&!owner.saved&&!owner.saving);
 Some(Input{pin,rect:[0.,header,f64::from(f32::from(vp.width)),f64::from(f32::from(vp.height))-header],
  scale:f64::from(window.scale_factor()),scope:owner.owner_gate.scope().to_string(),available,active:window.is_window_active(),generation:owner.owner_generation})
}
struct Runtime{host:ReaderAssistantSurface,context:Option<WebContext>,profile:Option<tempfile::TempDir>,geometry:Option<([f64;4],f64)>,boot:Instant,last:Option<u64>}
impl Runtime{
 fn attach(input:&Input,control:&Control)->Result<Self>{
  let profile=tempfile::Builder::new().prefix("litshop-native-reader-assistant-").tempdir()?;
  let mut context=WebContext::new(Some(profile.path().to_owned()));
  let binding=format!("{}{}",Uuid::new_v4().simple(),Uuid::new_v4().simple());
  let host=match unsafe{ReaderAssistantSurface::attach(&input.pin,&control.binding,&mut context,binding,input.scope.clone())}{
   Ok(host)=>host,
   Err(_)=>{drop(context);if control.binding.cleanup_uncertain(){let _=profile.keep();}return Err(anyhow::anyhow!("Reading assistant native surface unavailable"))}
  };
  Ok(Self{host,context:Some(context),profile:Some(profile),geometry:None,boot:Instant::now(),last:None})
 }
 fn show(&mut self,input:&Input,control:&Control)->Result<bool>{
  let shape=(input.rect,input.scale);
  if self.geometry!=Some(shape){
   self.host.show(&input.pin,&control.binding,input.rect,input.scale).map_err(|_|anyhow::anyhow!("Reading assistant bounds unavailable"))?;
   self.geometry=Some(shape);
  }
  self.host.tick(&input.pin,&control.binding).map_err(|_|anyhow::anyhow!("Reading assistant document unavailable"))
 }
 fn shutdown(&mut self)->bool{
  let closed=self.host.close().is_ok();self.context.take();
  if let Some(profile)=self.profile.take(){if closed{let _=profile.close();}else{let _=profile.keep();}}
  closed
 }
 fn retire(mut self,control:&Control)->bool{
  let _=control.binding.conceal_surface();self.shutdown()
 }
}
impl Drop for Runtime{
 fn drop(&mut self){
  // Unexpected entity/OS destruction uses the same quarantine path.
  if self.profile.is_some(){let _=self.shutdown();}
 }
}
impl Dialog{
 pub(super) fn start_reader_assistant_surface(&self,window:&Window,cx:&mut Context<Self>){
  if self.purpose==ReaderAssistantKind::Summary{return}
  let control=self.native_surface.0.clone();
  if !cx.has_global::<Owners>(){cx.set_global(Owners::default())}
  let id=window.window_handle().window_id().as_u64();let owners=cx.global_mut::<Owners>();
  owners.0.retain(|_,v|v.strong_count()!=0);owners.0.insert(id,Rc::downgrade(&control));
  let executor=cx.background_executor().clone();
  cx.spawn_in(window,async move|weak,cx|{
   let mut runtime:Option<Runtime>=None;let mut pinned:Option<CapturedOwnerWindow>=None;
   let start=Instant::now();
   loop{
    // The owned-dialog registry is not bound until the constructor returns.
    // Wait before trying to capture; don't admit an unbound initial child.
    executor.timer(Duration::from_millis(40)).await;
    if weak.upgrade().is_none()||!control.binding.owner_window_live(){control.retire.set(true)}
    if control.retire.get()||control.binding.deferred_close_pending(){
     if let Some(r)=runtime.take(){r.retire(&control);}control.live.set(false);
     if control.binding.deferred_close_pending(){if let Some(pin)=pinned.as_ref(){
      if control.binding.replay_deferred_close(pin).is_err(){continue}
     }}
     break
    }
    if control.binding.close_dispatch_pending(){continue}
    let captured=cx.update(|w,app|weak.update(app,|owner,cx|{
     if !owner.owner.is_current(cx){return None}
     input(owner,w,cx,&control)
    })).ok().and_then(|v|v.ok()).flatten();
    let Some(input)=captured else{
     if pinned.is_none()&&start.elapsed()<Duration::from_secs(2){continue}
     control.retire.set(true);continue
    };
    if pinned.is_none(){pinned=cx.update(|w,_|control.binding.capture(w).ok()).ok().flatten();}
    if !input.available{
     if let Some(r)=runtime.take(){
      let closed=r.retire(&control);control.live.set(false);
      let _=cx.update(|_,app|weak.update(app,|owner,_|owner.invalidate_owner_offer()));
      if !closed{control.retire.set(true)}
     }
     continue
    }
    if runtime.is_none(){
     if !input.active{continue}
     control.live.set(true);
     match Runtime::attach(&input,&control){Ok(r)=>runtime=Some(r),Err(_)=>{control.live.set(false);control.retire.set(true);continue}}
    }
    let r=runtime.as_mut().expect("live reading surface");
    // All COM and child HWND operations are outside current GPUI borrows.
    if !r.show(&input,&control).unwrap_or(false){control.retire.set(true);continue}
    if let Some(job)=r.host.take(){
     match job.request(){
      ReaderAssistantRequest::Read{..}=>{
       // Current exact owner must still be valid even on an unchanged
       // snapshot. Avoid repeatedly serializing the entire long transcript.
       let previous=r.last;
       let actual=cx.update(|w,app|weak.update(app,|owner,cx|->Result<_>{
        anyhow::ensure!(job.current()&&owner.owner_current(w,cx),"Reading owner changed");
        let generation=owner.owner_generation;
        let snapshot=if previous==Some(generation){None}else{Some(owner.owner_projection(w,cx)?)};
        Ok((generation,snapshot))
       })).ok().and_then(|v|v.ok()).and_then(|v|v.ok());
       let Some((generation,snapshot))=actual else{control.retire.set(true);continue};
       if !r.host.complete_read(job,snapshot).unwrap_or(false){control.retire.set(true);continue}
       r.last=Some(generation);
      },
      ReaderAssistantRequest::Command{..}=>{
       let accepted=job.intent_body().is_some_and(|raw|cx.update(|w,app|weak.update(app,|owner,cx|{
        job.current()&&owner.owner_command(w,cx,raw).is_ok()
       })).ok().and_then(|v|v.ok()).unwrap_or(false));
       if !r.host.complete_command(job,accepted).unwrap_or(false){control.retire.set(true);continue}
       // Recompute exact authority, never replay a request or trust an old
       // projection after accepted/declined action.
       r.last=None;
      },
     }
    }else if r.boot.elapsed()>Duration::from_secs(20)&&!r.host.has_snapshot(){control.retire.set(true)}
   }
  }).detach();
 }
}
