//! Actual owned child of the current sealed-result Detail. The parent retains
//! its verified ResultSelection and single Controller/library writer. The
//! native child has no second lookup service, workspace or archive authority.
use super::*;
use litshop_native_webview_host_poc::{protocol::{ArchivedTaskCommand,ArchivedTaskRequest},windows_host::{ArchivedTaskJob,ArchivedTaskSurface,CapturedOwnerWindow,OwnerBinding,WebContext}};
use std::{cell::Cell,rc::Rc,time::{Duration,Instant}};
use uuid::Uuid;
#[derive(Default)]
struct Control{binding:Rc<OwnerBinding>,live:Cell<bool>,retire:Cell<bool>}
struct Child{
 owner:DialogOwner<Dialog>,result_view:String,control:Rc<Control>,failed:bool,
}
fn before_close(control:&Control,window:&Window,cx:&mut App)->bool{
 if control.live.get()||!(control.binding.ordinary_close_ready()||control.binding.cleanup_uncertain()){
  control.retire.set(true);let _=control.binding.defer_forwarded_close();let _=control.binding.conceal_surface();return false;
 }
 owned_dialog::prepare_child_close(window,cx)
}
impl Drop for Child{fn drop(&mut self){self.control.retire.set(true);}}
impl Render for Child{
 fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{
  div().size_full().flex().items_center().justify_center().bg(rgb(BG)).child(muted(if self.failed{
   local_result("归档任务成果暂不可用，请关闭后重试。","Archived task artifacts are unavailable. Close and reopen the result.")
  }else{label("result.loading")}))
 }
}
struct Input{pin:CapturedOwnerWindow,rect:[f64;4],scale:f64,active:bool}
struct Runtime{
 host:ArchivedTaskSurface,context:Option<WebContext>,profile:Option<tempfile::TempDir>,
 geometry:Option<([f64;4],f64)>,boot:Instant,pending:Option<ArchivedTaskJob>,
}
impl Runtime{
 fn attach(input:&Input,c:&Control,scope:&str)->Result<Self>{
  let profile=tempfile::Builder::new().prefix("litshop-archived-task-").tempdir()?;
  let mut context=WebContext::new(Some(profile.path().to_path_buf()));
  let binding=format!("{}{}",Uuid::new_v4().simple(),Uuid::new_v4().simple());
  let host=match unsafe{ArchivedTaskSurface::attach(&input.pin,&c.binding,&mut context,binding,scope.to_owned())}{
   Ok(h)=>h,Err(_)=>{drop(context);if c.binding.cleanup_uncertain(){let _=profile.keep();}else{let _=profile.close();}return Err(anyhow!("Archived task surface unavailable"))}
  };
  Ok(Self{host,context:Some(context),profile:Some(profile),geometry:None,boot:Instant::now(),pending:None})
 }
 fn show(&mut self,input:&Input,c:&Control)->Result<bool>{
  let shape=(input.rect,input.scale);
  if self.geometry!=Some(shape){
   self.host.show(&input.pin,&c.binding,input.rect,input.scale).map_err(|_|anyhow!("Archived task child bounds unavailable"))?;
   self.geometry=Some(shape);
  }
  self.host.tick(&input.pin,&c.binding).map_err(|_|anyhow!("Archived task document unavailable"))
 }
 fn shutdown(&mut self){
  self.pending.take();let closed=self.host.close().is_ok();self.context.take();
  if let Some(profile)=self.profile.take(){if closed{let _=profile.close();}else{let _=profile.keep();}}
 }
 fn retire(mut self,c:&Control){let _=c.binding.conceal_surface();self.shutdown();}
}
impl Drop for Runtime{fn drop(&mut self){if self.profile.is_some(){self.shutdown()}}}

impl Dialog{
 pub(super) fn open_archived_task_surface(&mut self,window:&mut Window,cx:&mut Context<Self>){
  if self.busy()||self.screen!=Screen::Detail||!self.current_library(cx)||owned_dialog::active(window,cx){return}
  let Some(detail)=self.detail.as_ref()else{return};
  self.task_artifacts.bind(detail);self.task_artifact_page=0;
  let Some(view)=self.task_artifacts.projection(detail,0)else{return};
  let result_view=view.result_view;
  if let Err(e)=owned_dialog::open(window,cx,DialogSpec::new(local_result("归档任务成果","Archived task artifacts"),660.,520.).min_size(440.,340.),
   move|owner,w,cx|Child::new(owner,result_view,w,cx)){
   self.task_artifacts.clear();self.fail(e,cx);
  }
 }
 fn archive_view_current(&self,scope:&str,cx:&App)->bool{
  self.screen==Screen::Detail&&self.current_identity(cx)&&self.detail.as_ref().is_some_and(|d|self.task_artifacts.witness(d,scope))
 }
 fn retire_archive_view(&mut self,scope:&str,cx:&mut Context<Self>){
  if self.detail.as_ref().is_some_and(|d|self.task_artifacts.witness(d,scope)){
   self.task_artifacts.clear();self.task_artifact_page=0;cx.notify();
  }
 }
 fn archive_projection(&self,scope:&str,cx:&App)->Option<task_artifacts::Projection>{
  if !self.archive_view_current(scope,cx){return None}
  self.task_artifacts.projection(self.detail.as_ref()?,self.task_artifact_page)
 }
 /// Closed typed request; no renderer path, permission flag, project ID,
 /// raw task identity, or result discovery crosses the physical child.
 fn archive_dispatch(&mut self,job:&ArchivedTaskJob,scope:&str,cx:&mut Context<Self>)->Option<bool>{
  if !job.current()||self.busy()||!self.current_library(cx)||!self.archive_view_current(scope,cx)||job.request().result_view()!=scope{return None}
  let p=self.archive_projection(scope,cx)?;
  match job.request(){
   ArchivedTaskRequest::Initial{..} if p.page==0&&p.attempt.is_none()=>Some(false),
   ArchivedTaskRequest::Command{command:ArchivedTaskCommand::Page{page},..}=>{
    if *page>=p.total.div_ceil(task_artifacts::TASK_PAGE)||p.page.abs_diff(*page)!=1{return None}
    self.task_artifact_page=*page;Some(false)
   },
   ArchivedTaskRequest::Command{command:ArchivedTaskCommand::Select{task_choice},..}=>{
    if !p.tasks.iter().any(|t|t.id==*task_choice&&t.selectable){return None}
    self.select_archived_task_artifacts_guarded(task_artifacts::Intent::Select{result_view:scope.into(),task_choice:task_choice.clone()},job.worker_current(),cx).then_some(true)
   },
   ArchivedTaskRequest::Command{command:ArchivedTaskCommand::Read{attempt_view,file_choice},..}=>{
    if !p.attempt.is_some_and(|a|a.id==*attempt_view&&a.availability==task_artifacts::Availability::Ready&&a.files.iter().any(|f|f.id==*file_choice&&f.can_read)){return None}
    self.read_archived_task_artifact_guarded(task_artifacts::Intent::Read{result_view:scope.into(),attempt_view:attempt_view.clone(),file_choice:file_choice.clone()},job.worker_current(),cx).then_some(true)
   },_=>None,
  }
 }
}
impl Child{
 fn new(owner:DialogOwner<Dialog>,scope:String,w:&mut Window,cx:&mut Context<Self>)->Self{
  let control=Rc::new(Control::default());
  let c=control.clone();w.on_window_should_close(cx,move|window,cx|before_close(&c,window,cx));
  let cleanup=scope.clone();let failed=owner.on_closed(cx,move|parent,_,cx|parent.retire_archive_view(&cleanup,cx)).is_err();
  let child=Self{owner,result_view:scope,control,failed};if !failed{child.start(w,cx)}child
 }
 fn start(&self,w:&Window,cx:&mut Context<Self>){
  let c=self.control.clone();let owner=self.owner.clone();let scope=self.result_view.clone();let executor=cx.background_executor().clone();
  cx.spawn_in(w,async move|weak,cx|{
   let mut runtime:Option<Runtime>=None;let mut pinned:Option<CapturedOwnerWindow>=None;let begin=Instant::now();
   loop{
    executor.timer(Duration::from_millis(40)).await;
    if weak.upgrade().is_none()||!c.binding.owner_window_live(){c.retire.set(true)}
    if c.retire.get()||c.binding.deferred_close_pending(){
     if let Some(r)=runtime.take(){r.retire(&c)}c.live.set(false);
     let _=cx.update(|_,app|owner.update_entity(app,|parent,cx|parent.retire_archive_view(&scope,cx)));
     if c.binding.deferred_close_pending(){if let Some(pin)=pinned.as_ref(){if c.binding.replay_deferred_close(pin).is_err(){continue}}}
     let _=cx.update(|_,app|weak.update(app,|child,cx|{child.failed=true;cx.notify()}));break
    }
    if c.binding.close_dispatch_pending(){continue}
    let captured=cx.update(|window,app|{
     if !owner.is_current(app)||!owner.weak_entity().upgrade().is_some_and(|entity|entity.read(app).archive_view_current(&scope,app)){return None}
     let vp=window.viewport_size();let header=f64::from(f32::from(crate::window_chrome::header_height()));
     let pin=c.binding.capture(window).ok()?;
     Some(Input{pin,rect:[0.,header,f64::from(f32::from(vp.width)),f64::from(f32::from(vp.height))-header],scale:f64::from(window.scale_factor()),active:window.is_window_active()})
    }).ok().flatten();
    let Some(input)=captured else{if pinned.is_none()&&begin.elapsed()<Duration::from_secs(2){continue}c.retire.set(true);continue};
    if pinned.is_none(){pinned=cx.update(|window,_|c.binding.capture(window).ok()).ok().flatten();}
    if runtime.is_none(){
     if !input.active{continue}
     c.live.set(true);match Runtime::attach(&input,&c,&scope){Ok(r)=>runtime=Some(r),Err(_)=>{c.live.set(false);c.retire.set(true);continue}}
    }
    let r=runtime.as_mut().expect("actual archive surface");
    if !r.show(&input,&c).unwrap_or(false){c.retire.set(true);continue}
    if let Some(job)=r.pending.take(){
     if !job.current(){c.retire.set(true);continue}
     // Parent's existing poll consumes its writer result and installs the
     // exact attempt receipt. Only the terminal resulting projection is sent.
     let status=cx.update(|_,app|owner.update_entity(app,|parent,cx|{
      if !job.current()||!parent.archive_view_current(&scope,cx){return None}
      if parent.busy(){return Some(None)}
      let p=parent.archive_projection(&scope,cx)?;
      if p.attempt.as_ref().is_none_or(|a|matches!(a.availability,task_artifacts::Availability::Preparing|task_artifacts::Availability::Reading)){return None}
      Some(Some(p))
     })).ok().and_then(|v|v.ok()).flatten();
     match status{
      Some(None)=>r.pending=Some(job),
      Some(Some(p))=>{if !serde_json::to_value(p).ok().is_some_and(|v|r.host.complete(job,v).unwrap_or(false)){c.retire.set(true)}},
      None=>c.retire.set(true),
     }
     continue;
    }
    if let Some(job)=r.host.take(){
     if !matches!(job.request(),ArchivedTaskRequest::Initial{..})&&!input.active{c.retire.set(true);continue}
     let issued=cx.update(|_,app|owner.update_entity(app,|parent,cx|parent.archive_dispatch(&job,&scope,cx))).ok().and_then(|v|v.ok()).flatten();
     match issued{
      Some(true)=>r.pending=Some(job),
      Some(false)=>{
       let actual=cx.update(|_,app|owner.update_entity(app,|parent,cx|parent.archive_projection(&scope,cx))).ok().and_then(|v|v.ok()).flatten();
       if !actual.and_then(|p|serde_json::to_value(p).ok()).is_some_and(|v|r.host.complete(job,v).unwrap_or(false)){c.retire.set(true)}
      },
      None=>c.retire.set(true),
     }
    }else if r.boot.elapsed()>Duration::from_secs(20)&&!r.host.has_snapshot(){c.retire.set(true)}
   }
  }).detach();
 }
}
