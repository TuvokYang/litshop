//! Private native owner-only secret prompt and descriptor management.
//! The ordinary GPUI InputState mask still supports copy/cut/undo and exposes
//! text to its input handler. Never use that widget for a secret value.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use gpui_component::{Disableable,Sizable};
use gpui_component::button::{Button,ButtonVariants};
use litshop_plugins::{execution_secret_wire::{Receipt,Request},execution_result_guard::ResultGuard};
use litshop_research::{execution_secrets::{SecretManager,SecretDraft,SecretDescriptor,SecretValue,SecretStatus,StorageMode,ReviewedSecretFile},lifecycle_tools::{LifecycleLease,SecretRequestReview}};
use std::sync::Mutex;
use litshop_research::execution_secrets::{DotenvImportReview,DotenvEntryState,DotenvImportStatus};
use uuid::Uuid;

const MAX_SECRET:usize=4096;
const MAX_PENDING:usize=4;
fn denied()->anyhow::Error{anyhow!("Private execution-secret request denied or unavailable")}
fn wipe(bytes:&mut [u8]){
    // Do not let an optimizer eliminate the clearing of the live buffer.
    for b in bytes{unsafe{std::ptr::write_volatile(b,0);}}
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}
struct SecretBuffer(Vec<u8>);
impl Default for SecretBuffer{fn default()->Self{Self(Vec::with_capacity(MAX_SECRET))}}
impl Drop for SecretBuffer{fn drop(&mut self){wipe(&mut self.0)}}
impl SecretBuffer{
    fn append(&mut self,text:&str)->bool{
        if text.is_empty()||text.chars().any(char::is_control)||self.0.len().saturating_add(text.len())>MAX_SECRET{return false}
        self.0.extend_from_slice(text.as_bytes());true
    }
    fn backspace(&mut self){
        let n=std::str::from_utf8(&self.0).ok().and_then(|s|s.chars().next_back()).map(char::len_utf8).unwrap_or(0);
        if n>0{let end=self.0.len()-n;wipe(&mut self.0[end..]);self.0.truncate(end);}
    }
    fn clear(&mut self){wipe(&mut self.0);self.0.clear();}
    fn ready(&self)->bool{self.0.len()>=4}
    fn take(&mut self)->Result<SecretValue>{
        let bytes=std::mem::replace(&mut self.0,Vec::with_capacity(MAX_SECRET));
        let string=match String::from_utf8(bytes){Ok(s)=>s,Err(e)=>{wipe(&mut e.into_bytes());return Err(denied())}};
        SecretValue::from_owned(string).map_err(|_|denied())
    }
    fn masked(&self)->String{
        let n=std::str::from_utf8(&self.0).map(|s|s.chars().count()).unwrap_or(0);
        "•".repeat(n.min(30))
    }
}
struct SecretField{
    focus:gpui::FocusHandle,buffer:SecretBuffer,enabled:bool,
    _interceptor:gpui::Subscription,
}
impl SecretField{
    fn new(window:&mut Window,cx:&mut Context<Self>)->Self{
        let focus=cx.focus_handle();let target=focus.clone();let window_id=window.window_handle().window_id();
        let weak=cx.weak_entity();
        // Runs before keymap dispatch. No Copy, Cut, Undo, global shortcut or
        // general-purpose InputState ever sees the secret field's keystrokes.
        let interceptor=cx.intercept_keystrokes(move|event,window,app|{
            if window.window_handle().window_id()!=window_id||!target.is_focused(window){return}
            let k=&event.keystroke;
            if k.key=="tab"{return} // Allow moving between reviewed controls.
            let _=weak.update(app,|field,cx|{
                if !field.enabled{return}
                let command=k.modifiers.control||k.modifiers.platform;
                if command&&k.key.eq_ignore_ascii_case("v"){
                    // Explicit owner paste only, consume clipboard text rather
                    // than Clone/Debug the item. Never write/clear clipboard.
                    if let Some(item)=cx.read_from_clipboard(){
                        let mut entries=item.into_entries();
                        let first=entries.next();let second=entries.next();
                        let single=second.is_none();
                        for entry in first.into_iter().chain(second).chain(entries){
                            if let gpui::ClipboardEntry::String(value)=entry{
                                let mut text=value.into_text();
                                if single{field.buffer.append(&text);}
                                // String's UTF-8 is maintained by writing NUL
                                // bytes and immediately dropping the allocation.
                                unsafe{wipe(text.as_mut_vec())};
                            }
                        }
                    }
                }else if command||k.modifiers.alt{
                    // No clipboard export, selection, undo or hidden command.
                }else if k.key=="backspace"||k.key=="delete"{field.buffer.backspace();}
                else if let Some(text)=k.key_char.as_deref(){field.buffer.append(text);}
                else if k.key=="space"{field.buffer.append(" ");}
                cx.notify();
            });
            window.prevent_default();app.stop_propagation();
        });
        Self{focus,buffer:SecretBuffer::default(),enabled:true,_interceptor:interceptor}
    }
    fn ready(&self)->bool{self.enabled&&self.buffer.ready()}
    fn take(&mut self,cx:&mut Context<Self>)->Result<SecretValue>{let value=self.buffer.take();cx.notify();value}
    fn clear(&mut self,cx:&mut Context<Self>){self.buffer.clear();cx.notify();}
    fn set_enabled(&mut self,enabled:bool,cx:&mut Context<Self>){self.enabled=enabled;cx.notify();}
}
impl Render for SecretField{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let focused=self.focus.is_focused(window);let masked=self.buffer.masked();
        div().id("private-execution-secret-input").track_focus(&self.focus).tab_index(0)
            .h(px(34.)).w_full().flex().items_center().px_2().rounded_md().border_1()
            .border_color(rgb(if focused{ds::ACCENT}else{ds::LINE})).bg(rgb(ds::SURFACE))
            .on_mouse_down(gpui::MouseButton::Left,cx.listener(|field,_,window,cx|{if field.enabled{field.focus.focus(window);}cx.stop_propagation();}))
            .child(if masked.is_empty(){div().text_color(rgb(ds::MUTED)).child(i18n::text("secret.input"))}else{div().font_family("monospace").text_color(rgb(ds::INK)).child(masked)})
    }
}

#[derive(Clone)]
struct SharedSecrets {
    manager:Arc<Mutex<Option<SecretManager>>>,
    guard:ResultGuard,
    ready:Arc<AtomicBool>,
    os_vault:Arc<AtomicBool>,
}
struct SecretGlobal(SharedSecrets);
impl gpui::Global for SecretGlobal{}
fn refresh_guard(manager:&SecretManager,guard:&ResultGuard)->Result<()>{
    let matcher=Arc::new(manager.matcher_for_host().map_err(|_|denied())?);
    let projector=matcher.clone();let max_pattern_bytes=matcher.max_pattern_bytes();
    guard.replace_matcher_and_projector_with_bound(Arc::new(move|bytes:&[u8]|matcher.contains_bytes(bytes)),Arc::new(move|text:&str,scope|projector.project_text_for_scope(text,scope)),max_pattern_bytes);Ok(())
}
impl SharedSecrets{
    fn global(cx:&mut App)->Self{
        if !cx.has_global::<SecretGlobal>(){
            let shared=Self{manager:Arc::new(Mutex::new(None)),guard:ResultGuard::default(),ready:Arc::new(AtomicBool::new(false)),os_vault:Arc::new(AtomicBool::new(false))};
            // No loaded secret catalog yet. Keep ordinary nonsecret research
            // usable on a cold device; baseline ResultGuard still masks known
            // credential prefixes and rejects sensitive fields/locators. Only
            // a verified matcher can advertise secret requests or aliases.
            let worker=shared.clone();
            let _=std::thread::Builder::new().name("owner-secret-manager".into()).spawn(move||{
                if let Ok(manager)=SecretManager::open_default(){
                    if let Ok(mut slot)=worker.manager.lock(){
                        worker.os_vault.store(manager.storage_available(StorageMode::OsVault),Ordering::Release);
                        let protected=refresh_guard(&manager,&worker.guard).is_ok();
                        *slot=Some(manager);worker.ready.store(protected,Ordering::Release);
                    }
                }
            });
            cx.set_global(SecretGlobal(shared));
        }
        cx.global::<SecretGlobal>().0.clone()
    }
    fn ready(&self)->bool{self.ready.load(Ordering::Acquire)}
    fn owner_available(&self)->bool{self.manager.try_lock().is_ok_and(|slot|slot.is_some())}
    fn read<T>(&self,f:impl FnOnce(&SecretManager)->Result<T>)->Result<T>{
        let slot=self.manager.lock().map_err(|_|denied())?;
        f(slot.as_ref().ok_or_else(denied)?).map_err(|_|denied())
    }
    fn write<T>(&self,f:impl FnOnce(&mut SecretManager)->Result<T>)->Result<T>{
        let mut slot=self.manager.lock().map_err(|_|denied())?;
        let manager=slot.as_mut().ok_or_else(denied)?;
        self.guard.block();
        let result=f(manager).map_err(|_|denied());
        if refresh_guard(manager,&self.guard).is_err(){
            self.ready.store(false,Ordering::Release);
            // Commit may already have occurred. Do not claim credentials are
            // safe to use when the output guard could not be re-established.
            return Err(anyhow!("Secret catalog requires owner inspection; output guard unavailable"));
        }
        self.ready.store(true,Ordering::Release);
        result
    }
}
pub(super) fn shared_result_guard(cx:&mut App)->ResultGuard{SharedSecrets::global(cx).guard}
/// Only called for an explicit owner Compose/Send or task-instruction save.
/// Typing, draft rendering, AI output and provider callbacks cannot enroll a
/// credential. Detected unknown API tokens remain scoped and session-only.
pub(super) fn project_prompt(text:&str,project:Option<&str>,cx:&App)->Result<String>{
    let scope=project.map(Uuid::parse_str).transpose().map_err(|_|denied())?;
    let shared=&cx.try_global::<SecretGlobal>().ok_or_else(denied)?.0;
    if let Some(scope)=scope.filter(|id|!id.is_nil()).filter(|_|shared.ready()){
        let ranges=litshop_plugins::execution_result_guard::potential_credential_spans(text);
        // A malicious pasted document must not fill an unbounded owner catalog.
        // Known values in another scope are deliberately never enrolled again.
        if !ranges.is_empty(){
            let unknown=shared.read(|m|{let matcher=m.matcher_for_host()?;Ok(ranges.iter().take(4).any(|r|text.get(r.clone()).is_some_and(|t|!matcher.contains_bytes(t.as_bytes()))))}).unwrap_or(false);
            if unknown{
                let _=shared.write(|m|{
                    for range in ranges.into_iter().take(4){
                        let Some(token)=text.get(range)else{continue};
                        if token.contains('*')||token.contains("[credential")||m.matcher_for_host()?.contains_bytes(token.as_bytes()){continue}
                        let id=Uuid::new_v4().simple().to_string();
                        let draft=SecretDraft{name:format!("User API input {}",&id[..8]),purpose:"Owner-supplied API credential".into(),variable:format!("API_INPUT_{}",id[..16].to_ascii_uppercase()),projects:vec![scope]};
                        // Explicit user send is the enrollment action. No
                        // persistent value or network/execution grant follows.
                        if let Ok(value)=SecretValue::from_owned(token.to_owned()){
                            let _=m.register_ingress_session_secret(scope,draft,value,true);
                        }
                    }Ok(())
                }); // Always project, even if registration failed/capacity reached.
            }
        }
    }
    shared.guard.project_prompt_for_scope(text,scope)
}
/// Recheck the materialized request/display without enrolling referenced or
/// generated material. The session guard independently repeats this at send.
pub(super) fn project_outgoing(text:&str,project:Option<&str>,cx:&App)->Result<String>{
    let scope=project.map(Uuid::parse_str).transpose().map_err(|_|denied())?;
    cx.try_global::<SecretGlobal>().ok_or_else(denied)?.0.guard.project_prompt_for_scope(text,scope)
}
struct Pending{
    review:SecretRequestReview,live:Arc<AtomicBool>,reply:mpsc::SyncSender<Option<Receipt>>,
}
pub(super) struct SecretRequests{
    shared:SharedSecrets,tx:mpsc::SyncSender<Pending>,rx:mpsc::Receiver<Pending>,pending:VecDeque<Pending>,attempted:Option<String>,
}
impl SecretRequests{
    pub(super) fn new(cx:&mut App)->Self{let(tx,rx)=mpsc::sync_channel(MAX_PENDING);Self{shared:SharedSecrets::global(cx),tx,rx,pending:VecDeque::new(),attempted:None}}
    pub(super) fn guard(&self)->ResultGuard{self.shared.guard.clone()}
    pub(super) fn available(&self)->bool{self.shared.ready()}
    pub(super) fn attach(&self,life:LifecycleLease)->Result<LifecycleLease>{
        anyhow::ensure!(self.available(),"Private secret manager unavailable");
        let shared=self.shared.clone();let tx=self.tx.clone();
        life.with_secret_requests(move|review,current|{
            if !current()||!shared.ready(){return Err(denied())}
            let draft=draft_for(&review)?;
            shared.read(|m|m.validate_draft(&draft))?;
            if !current(){return Err(denied())}
            let (reply,rx)=mpsc::sync_channel(1);let live=Arc::new(AtomicBool::new(true));
            let deadline=review.deadline;
            tx.try_send(Pending{review,live:live.clone(),reply}).map_err(|_|denied())?;
            while current()&&Instant::now()<deadline&&live.load(Ordering::Acquire){
                match rx.recv_timeout(Duration::from_millis(50)){
                    Ok(response)=>{live.store(false,Ordering::Release);return if current(){Ok(response)}else{Err(denied())}},
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                }
            }
            live.store(false,Ordering::Release);Err(denied())
        })
    }
    pub(super) fn poll(&mut self)->bool{
        let mut changed=false;
        while let Ok(p)=self.rx.try_recv(){changed=true;if current(&p)&&self.pending.len()<MAX_PENDING{self.pending.push_back(p)}else{p.live.store(false,Ordering::Release);}}
        let old=self.pending.len();self.pending.retain(current);changed||old!=self.pending.len()
    }
    fn decide(&mut self,review:&SecretRequestReview,reply:Option<Receipt>)->Result<()>{
        let idx=self.pending.iter().position(|p|p.review.review_id==review.review_id&&p.review.binding==review.binding&&current(p)).ok_or_else(denied)?;
        if let Some(r)=&reply{r.validate(&review.request)?}
        let pending=self.pending.remove(idx).expect("checked secret request");
        pending.reply.try_send(reply).map_err(|_|denied())
    }
}
impl Drop for SecretRequests{fn drop(&mut self){for pending in &self.pending{pending.live.store(false,Ordering::Release);}}}
fn current(p:&Pending)->bool{p.live.load(Ordering::Acquire)&&Instant::now()<p.review.deadline}
fn draft_for(review:&SecretRequestReview)->Result<SecretDraft>{
    Ok(SecretDraft{name:review.request.name.clone(),purpose:review.request.purpose.clone(),variable:review.request.variable.clone(),
        projects:vec![Uuid::parse_str(review.binding.project.as_deref().ok_or_else(denied)?).map_err(|_|denied())?]})
}
fn receipt(d:SecretDescriptor)->Receipt{
    let status=match d.status{SecretStatus::Available=>"available",SecretStatus::Missing=>"missing",SecretStatus::Disabled=>"disabled",SecretStatus::BackendUnavailable=>"backend_unavailable"};
    Receipt{alias:d.alias,name:d.name,purpose:d.purpose,variable:d.variable,status:status.into(),available:d.enabled&&d.status==SecretStatus::Available}
}
struct RequestDialog{
    owner:DialogOwner<AgentWindow>,review:SecretRequestReview,live:Arc<AtomicBool>,shared:SharedSecrets,field:Entity<SecretField>,
    storage:StorageMode,saving:std::rc::Rc<Cell<bool>>,error:Option<&'static str>,file:Option<ReviewedSecretFile>,
}
impl RequestDialog{
    fn new(owner:DialogOwner<AgentWindow>,review:SecretRequestReview,live:Arc<AtomicBool>,shared:SharedSecrets,window:&mut Window,cx:&mut Context<Self>)->Self{
        let close=review.clone();
        let _=owner.on_closed(cx,move|agent,_,cx|{let _=agent.secret_requests.decide(&close,None);cx.notify();});
        let field=cx.new(|cx|SecretField::new(window,cx));
        cx.observe(&field,|_,_,cx|cx.notify()).detach();
        field.read(cx).focus.focus(window);
        let saving=std::rc::Rc::new(Cell::new(false));let veto=saving.clone();
        window.on_window_should_close(cx,move|w,cx|!veto.get()&&owned_dialog::prepare_child_close(w,cx));
        let executor=cx.background_executor().clone();
        cx.spawn_in(window,async move|weak,cx|loop{
            executor.timer(Duration::from_millis(100)).await;
            let result=cx.update(|window,app|weak.update(app,|d,cx|{if !d.current()&&!d.saving.get(){window.remove_window();return false}cx.notify();true}));
            if !matches!(result,Ok(Ok(true))){break}
        }).detach();
        Self{owner,review,live,shared,field,storage:StorageMode::SessionOnly,saving,error:None,file:None}
    }
    fn current(&self)->bool{self.live.load(Ordering::Acquire)&&Instant::now()<self.review.deadline}
    fn close(&self,window:&mut Window,cx:&mut Context<Self>){
        if self.saving.get(){return}
        window.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}});
    }
    fn choose_file(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.saving.get()||!self.current(){return}
        let _=crate::file_picker::request(crate::file_picker::Request::file().title(i18n::text("secret.file")),window,cx,|d,result,w,cx|{
            let Ok(Some(paths))=result else{return};let Some(path)=paths.into_iter().next() else{return};
            if !d.current()||d.saving.get(){return}
            let Ok(draft)=draft_for(&d.review)else{return};let shared=d.shared.clone();let busy=d.saving.clone();busy.set(true);
            let task=cx.background_executor().spawn(async move{shared.read(|m|m.prepare_secret_file(&path,draft))});
            cx.spawn_in(w,async move|weak,cx|{let result=task.await;
                let _=cx.update(|_,app|weak.update(app,|d,cx|{
                    d.saving.set(false);if !d.current(){return}
                    match result{Ok(review)=>{d.field.update(cx,|f,cx|{f.clear(cx);f.set_enabled(false,cx)});d.file=Some(review);d.error=None;},Err(_)=>{d.error=Some("secret.file-failed");}}
                    cx.notify();
                }));
            }).detach();cx.notify();
        });
    }
    fn save(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if !self.current()||self.saving.get()||!(self.field.read(cx).ready()||self.file.is_some()){return}
        let current=self.owner.update_entity(cx,|agent,_|agent.lifecycle_question_current(&self.review.binding)).unwrap_or(false);
        if !current{return}
        let Ok(draft)=draft_for(&self.review)else{return};
        let file=self.file.take();
        let value=if file.is_none(){match self.field.update(cx,|f,cx|f.take(cx)){Ok(v)=>Some(v),Err(_)=>{self.error=Some("secret.invalid");cx.notify();return}}}else{None};
        self.field.update(cx,|f,cx|f.set_enabled(false,cx));
        let shared=self.shared.clone();let storage=self.storage;let live=self.live.clone();let deadline=self.review.deadline;
        self.saving.set(true);self.error=None;
        let task=cx.background_executor().spawn(async move{
            shared.write(|m|{
                anyhow::ensure!(live.load(Ordering::Acquire)&&Instant::now()<deadline,"Request expired");
                match file{Some(review)=>m.import_reviewed_secret_file(review,true,storage),None=>m.insert(draft,value.ok_or_else(denied)?,storage)}
            }).map(receipt)
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|weak.update(app,|d,cx|{
                d.saving.set(false);d.field.update(cx,|f,cx|f.set_enabled(true,cx));
                match result{
                    Ok(receipt)=>{
                        let _=d.owner.update_entity(cx,|owner,cx|{
                            if owner.lifecycle_question_current(&d.review.binding){let _=owner.secret_requests.decide(&d.review,Some(receipt));}
                            cx.notify();
                        });
                        d.close(window,cx);
                    }
                    Err(_)=>{d.error=Some("secret.save-failed");cx.notify();}
                }
            }));
        }).detach();cx.notify();
    }
}
fn storage_controls<T:'static>(storage:StorageMode,os:bool,busy:bool,change:impl Fn(&mut T,StorageMode,&mut Context<T>)+'static+Clone,cx:&mut Context<T>)->Div{
    div().flex().items_center().gap_2()
        .child(Button::new("secret-session-only").small().outline().disabled(busy).label(i18n::compact("secret.session")).when(storage==StorageMode::SessionOnly,|b|b.child(ds::icon("check",ds::MUTED,12.)))
            .on_click(cx.listener({let change=change.clone();move|this,_,_,cx|change(this,StorageMode::SessionOnly,cx)})))
        .child(Button::new("secret-os-vault").small().outline().disabled(busy||!os).label(i18n::compact("secret.vault")).when(storage==StorageMode::OsVault,|b|b.child(ds::icon("check",ds::MUTED,12.)))
            .on_click(cx.listener(move|this,_,_,cx|change(this,StorageMode::OsVault,cx))))
}
impl Render for RequestDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let ready=self.current()&&!self.saving.get()&&(self.field.read(cx).ready()||self.file.is_some());
        let r=&self.review.request;
        div().size_full().min_h_0().flex().flex_col().gap_2().p_3().bg(rgb(ds::SURFACE))
            .child(div().text_sm().child(approval_visible(&r.name)))
            .child(div().text_sm().text_color(rgb(ds::MUTED)).child(approval_visible(&r.purpose)))
            .child(div().text_xs().font_family("monospace").child(approval_visible(&r.variable)))
            .child(div().flex().items_center().gap_2().child(div().flex_1().child(if self.file.is_some(){div().text_sm().child(i18n::text("secret.file-selected")).into_any_element()}else{self.field.clone().into_any_element()}))
                .child(Button::new("secret-file").small().ghost().disabled(self.saving.get()).label(i18n::compact("secret.file")).on_click(cx.listener(|d,_,w,cx|d.choose_file(w,cx)))))
            .child(storage_controls(self.storage,self.shared.os_vault.load(Ordering::Acquire),self.saving.get(),|d:&mut RequestDialog,mode,cx|{d.storage=mode;cx.notify();},cx))
            .children(self.error.map(|e|div().text_xs().text_color(rgb(ds::DANGER)).child(i18n::text(e))))
            .child(div().flex_1())
            .child(div().flex().items_center().justify_end().gap_2()
                .child(Button::new("secret-request-clear").small().ghost().disabled(self.saving.get()).label(i18n::compact("secret.clear")).on_click(cx.listener(|d,_,_,cx|{d.file=None;d.field.update(cx,|f,cx|{f.clear(cx);f.set_enabled(true,cx);});cx.notify();})))
                .child(Button::new("secret-request-cancel").small().outline().disabled(self.saving.get()).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,w,cx|d.close(w,cx))))
                .child(Button::new("secret-request-apply").small().outline().disabled(!ready).label(i18n::compact("study.create.apply")).on_click(cx.listener(|d,_,w,cx|d.save(w,cx)))))
    }
}

impl AgentWindow{
    pub(super) fn maybe_open_secret_request(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if owned_dialog::active(window,cx)||cx.active_window().is_none_or(|h|h.window_id()!=window.window_handle().window_id()){return}
        let Some(p)=self.secret_requests.pending.iter().find(|p|current(p)&&self.lifecycle_question_current(&p.review.binding))else{return};
        if self.secret_requests.attempted.as_ref()==Some(&p.review.review_id){return}
        let id=p.review.review_id.clone();self.secret_requests.attempted=Some(id.clone());
        cx.defer_in(window,move|agent,window,cx|{if let Err(_)=agent.open_secret_request(&id,window,cx){cx.notify();}});
    }
    fn open_secret_request(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let p=self.secret_requests.pending.iter().find(|p|p.review.review_id==id&&current(p)&&self.lifecycle_question_current(&p.review.binding)).ok_or_else(denied)?;
        let review=p.review.clone();let live=p.live.clone();let shared=self.secret_requests.shared.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("secret.request"),460.,275.).min_size(390.,250.).icon("shield"),
            move|owner,w,cx|RequestDialog::new(owner,review,live,shared,w,cx))?;
        Ok(())
    }
    pub(super) fn render_secret_request(&self,cx:&mut Context<Self>)->Option<Div>{
        let p=self.secret_requests.pending.iter().find(|p|current(p)&&self.lifecycle_question_current(&p.review.binding))?;
        let id=p.review.review_id.clone();let review=p.review.clone();
        Some(div().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE))
            .child(ds::icon("shield",ds::MUTED,16.)).child(div().flex_1().truncate().text_sm().child(i18n::text("secret.request")))
            .child(Button::new("secret-review-open").small().ghost().label(i18n::compact("secret.input")).on_click(cx.listener(move|this,_,w,cx|{let r=this.open_secret_request(&id,w,cx);this.report(r,cx);})))
            .child(Button::new("secret-review-cancel").small().ghost().label(i18n::compact("study.cancel")).on_click(cx.listener(move|this,_,_,cx|{let _=this.secret_requests.decide(&review,None);cx.notify();}))))
    }
}
struct SecretListDialog{
    shared:SharedSecrets,project:Option<project_review::ProjectBinding>,library:PathBuf,rows:Vec<SecretDescriptor>,busy:bool,error:Option<&'static str>,
    adding:bool,name:Entity<InputState>,purpose:Entity<InputState>,variable:Entity<InputState>,field:Entity<SecretField>,
    storage:StorageMode,delete:Option<(Uuid,u64)>,file:Option<ReviewedSecretFile>,dotenv:Option<DotenvImportReview>,dotenv_selected:BTreeSet<String>,
}
impl SecretListDialog{
    fn new(shared:SharedSecrets,project:Option<project_review::ProjectBinding>,library:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Self{
        let name=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("secret.name")));
        let purpose=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("secret.purpose")));
        let variable=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("secret.variable")));
        let field=cx.new(|cx|SecretField::new(window,cx));cx.observe(&field,|_,_,cx|cx.notify()).detach();
        let mut this=Self{shared,project,library,rows:vec![],busy:false,error:None,adding:false,name,purpose,variable,field,storage:StorageMode::SessionOnly,delete:None,file:None,dotenv:None,dotenv_selected:BTreeSet::new()};
        let weak=cx.weak_entity();window.on_window_should_close(cx,move|w,cx|weak.update(cx,|d,_|!d.busy).unwrap_or(false)&&owned_dialog::prepare_child_close(w,cx));
        this.refresh(window,cx);this
    }
    fn refresh(&mut self,window:&mut Window,cx:&mut Context<Self>){self.mutate(window,cx,|_|Ok(()),false,false);}
    fn mutate(&mut self,window:&mut Window,cx:&mut Context<Self>,f:impl FnOnce(&mut SecretManager)->Result<()>+Send+'static,write:bool,close_form:bool){
        if self.busy{return}self.busy=true;self.error=None;
        let shared=self.shared.clone();let task=cx.background_executor().spawn(async move{
            if write{shared.write(f)?;}shared.read(|m|m.descriptors())
        });
        cx.spawn_in(window,async move|weak,cx|{let result=task.await;let _=cx.update(|_,app|weak.update(app,|d,cx|{
            d.busy=false;match result{Ok(rows)=>{d.rows=rows;d.delete=None;if close_form{d.adding=false;}},Err(_)=>d.error=Some("secret.save-failed")};cx.notify();
        }));}).detach();cx.notify();
    }
    fn draft(&self,cx:&App)->Result<SecretDraft>{
        let p=self.project.as_ref().ok_or_else(denied)?;
        let id=Uuid::parse_str(&p.id).map_err(|_|denied())?;
        Ok(SecretDraft{name:self.name.read(cx).value().trim().into(),purpose:self.purpose.read(cx).value().trim().into(),variable:self.variable.read(cx).value().trim().into(),projects:vec![id]})
    }
    fn save(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy{return} let Ok(draft)=self.draft(cx)else{return};let storage=self.storage;
        if let Some(file)=self.file.take(){self.mutate(window,cx,move|m|m.import_reviewed_secret_file(file,true,storage).map(|_|()),true,true);}
        else if let Ok(value)=self.field.update(cx,|f,cx|f.take(cx)){self.mutate(window,cx,move|m|m.insert(draft,value,storage).map(|_|()),true,true);}
    }
    fn choose_file(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy{return}let Ok(draft)=self.draft(cx)else{return};
        let _=crate::file_picker::request(crate::file_picker::Request::file().title(i18n::text("secret.file")),window,cx,move|d,result,w,cx|{
            let Ok(Some(paths))=result else{return};let Some(path)=paths.into_iter().next() else{return};
            if d.busy||!d.adding{return}d.busy=true;let shared=d.shared.clone();
            let task=cx.background_executor().spawn(async move{shared.read(|m|m.prepare_secret_file(&path,draft))});
            cx.spawn_in(w,async move|weak,cx|{let result=task.await;let _=cx.update(|_,app|weak.update(app,|d,cx|{
                d.busy=false;match result{Ok(file)=>{d.field.update(cx,|f,cx|f.clear(cx));d.file=Some(file);},Err(_)=>d.error=Some("secret.file-failed")};cx.notify();
            }));}).detach();cx.notify();
        });
    }
    fn choose_dotenv(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||self.adding||self.dotenv.is_some(){return}
        let Some(binding)=self.project.clone()else{return};let library=self.library.clone();
        let outcome=crate::file_picker::request(crate::file_picker::Request::file().title(i18n::text("secret.dotenv")),window,cx,move|d,result,w,cx|{
            let Ok(Some(paths))=result else{return};let Some(path)=paths.into_iter().next() else{return};
            if d.busy||d.adding||d.project.as_ref()!=Some(&binding){return}d.busy=true;let shared=d.shared.clone();
            let task=cx.background_executor().spawn(async move{
                let p=litshop_research::study_project::StudyProject::open(&binding.root,&library).map_err(|_|denied())?;
                let current=p.snapshot().map_err(|_|denied())?;
                anyhow::ensure!(current.id==binding.id&&current.generation==binding.generation,"Research changed");
                shared.read(|m|m.prepare_dotenv_import(&path,&p))
            });
            cx.spawn_in(w,async move|weak,cx|{let result=task.await;let _=cx.update(|_,app|weak.update(app,|d,cx|{
                d.busy=false;match result{Ok(review)=>{d.dotenv=Some(review);d.dotenv_selected.clear();d.error=None},Err(_)=>d.error=Some("secret.file-failed")};cx.notify();
            }));}).detach();cx.notify();
        });
        if outcome.is_err(){self.error=Some("secret.file-failed");cx.notify();}
    }
    fn import_dotenv(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||self.dotenv_selected.is_empty(){return}let Some(review)=self.dotenv.take()else{return};
        let selected=std::mem::take(&mut self.dotenv_selected).into_iter().collect::<Vec<_>>();let storage=self.storage;
        self.mutate(window,cx,move|m|{let receipt=m.import_reviewed_dotenv(review,&selected,true,storage)?;
            anyhow::ensure!(receipt.status==DotenvImportStatus::Imported&&receipt.descriptors.len()==selected.len(),"Credential batch incomplete; inspect manager");Ok(())},true,false);
    }
    fn close(&self,window:&mut Window,cx:&mut Context<Self>){if !self.busy{window.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}});}}
}
impl Render for SecretListDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let mut body=div().size_full().min_h_0().flex().flex_col().gap_2().p_3().bg(rgb(ds::SURFACE));
        if let Some(review)=&self.dotenv{
            if let Some(p)=&self.project{body=body.child(div().text_sm().child(approval_visible(&p.name)));}
            let entries=review.entries().to_vec();
            body=body.child(div().id("dotenv-review-entries").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().children(entries.into_iter().enumerate().map(|(i,e)|{
                let selected=self.dotenv_selected.contains(&e.name);let ready=e.state==DotenvEntryState::Ready;let name=e.name.clone();
                div().flex().items_center().gap_2().border_b_1().border_color(rgb(ds::LINE)).py_1()
                    .child(div().flex_1().text_xs().font_family("monospace").child(approval_visible(&e.name)))
                    .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(match e.state{DotenvEntryState::Ready=>"secret.available",DotenvEntryState::Empty=>"secret.empty",DotenvEntryState::AlreadyPresent=>"secret.existing",_=>"secret.invalid"})))
                    .child(Button::new(("dotenv-select",i)).small().ghost().disabled(!ready||self.busy).label(if selected{"✓"}else{"□"}).on_click(cx.listener(move|d,_,_,cx|{if !d.dotenv_selected.remove(&name){d.dotenv_selected.insert(name.clone());}cx.notify();})))
            }))).child(storage_controls(self.storage,self.shared.os_vault.load(Ordering::Acquire),self.busy,|d:&mut SecretListDialog,mode,cx|{d.storage=mode;cx.notify()},cx));
        }else if self.adding{
            if let Some(p)=&self.project{body=body.child(div().text_sm().child(approval_visible(&p.name)));}
            if self.file.is_none(){body=body.child(Input::new(&self.name)).child(Input::new(&self.purpose)).child(Input::new(&self.variable)).child(self.field.clone());}
            else{body=body.child(div().text_sm().child(i18n::text("secret.file-selected"))).child(div().text_xs().child(approval_visible(self.name.read(cx).value().as_ref()))).child(div().text_xs().child(approval_visible(self.variable.read(cx).value().as_ref())));}
            body=body.child(Button::new("owner-secret-file").small().ghost().disabled(self.busy).label(i18n::compact("secret.file")).on_click(cx.listener(|d,_,w,cx|d.choose_file(w,cx))))
                .child(storage_controls(self.storage,self.shared.os_vault.load(Ordering::Acquire),self.busy,|d:&mut SecretListDialog,mode,cx|{d.storage=mode;cx.notify()},cx));
        }else{
            let rows=self.rows.clone();
            body=body.child(div().id("owner-secret-rows").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1().children(rows.into_iter().enumerate().map(|(i,d)|{
                let id=d.id;let rev=d.revision;let enabled=d.enabled;
                div().flex().items_center().gap_2().border_b_1().border_color(rgb(ds::LINE)).py_2()
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child(approval_visible(&d.name))).child(div().text_xs().text_color(rgb(ds::MUTED)).child(approval_visible(&d.purpose))).child(div().text_xs().font_family("monospace").child(approval_visible(&d.variable))).child(div().text_xs().child(i18n::text(match d.status{SecretStatus::Available=>"secret.available",SecretStatus::Missing=>"secret.missing",SecretStatus::Disabled=>"secret.disabled",SecretStatus::BackendUnavailable=>"secret.unavailable"}))))
                .child(Button::new(("owner-secret-toggle",i)).small().ghost().disabled(self.busy||self.delete.is_some()).label(i18n::compact(if enabled{"secret.disable"}else{"secret.enable"})).on_click(cx.listener(move|s,_,w,cx|s.mutate(w,cx,move|m|m.set_enabled(id,rev,!enabled).map(|_|()),true,false))))
                .child(Button::new(("owner-secret-remove",i)).small().ghost().disabled(self.busy||self.delete.is_some()).label(i18n::compact("agent.remove")).on_click(cx.listener(move|s,_,_,cx|{s.delete=Some((id,rev));cx.notify();})))
            })));
        }
        if let Some(err)=self.error{body=body.child(div().text_xs().text_color(rgb(ds::DANGER)).child(i18n::text(err)));}
        if self.dotenv.is_some(){body=body.child(div().flex().justify_end().gap_2()
            .child(Button::new("dotenv-cancel").small().outline().disabled(self.busy).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,_,cx|{d.dotenv=None;d.dotenv_selected.clear();cx.notify();})))
            .child(Button::new("dotenv-import").small().outline().disabled(self.busy||self.dotenv_selected.is_empty()).label(i18n::compact("study.create.apply")).on_click(cx.listener(|d,_,w,cx|d.import_dotenv(w,cx)))));}
        else if self.adding{body=body.child(div().flex_1()).child(div().flex().justify_end().gap_2()
            .child(Button::new("owner-secret-add-cancel").small().outline().disabled(self.busy).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,_,cx|{d.file=None;d.field.update(cx,|f,cx|f.clear(cx));d.adding=false;cx.notify();})))
            .child(Button::new("owner-secret-add-apply").small().outline().disabled(self.busy||!(self.file.is_some()||self.field.read(cx).ready())).label(i18n::compact("study.create.apply")).on_click(cx.listener(|d,_,w,cx|d.save(w,cx)))));
        }else if let Some((id,rev))=self.delete{body=body.child(div().flex().justify_end().gap_2().child(i18n::text("secret.confirm-delete"))
            .child(Button::new("owner-secret-delete-cancel").small().outline().disabled(self.busy).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,_,cx|{d.delete=None;cx.notify();})))
            .child(Button::new("owner-secret-delete-confirm").small().outline().disabled(self.busy).label(i18n::compact("agent.remove")).on_click(cx.listener(move|d,_,w,cx|d.mutate(w,cx,move|m|m.remove(id,rev),true,false)))));
        }else{body=body.child(div().flex().justify_end().gap_2()
            .child(Button::new("owner-dotenv-import").small().outline().disabled(self.busy||self.project.is_none()).label(i18n::compact("secret.dotenv")).on_click(cx.listener(|d,_,w,cx|d.choose_dotenv(w,cx))))
            .child(Button::new("owner-secret-add").small().outline().disabled(self.busy||self.project.is_none()).label(i18n::compact("agent.new")).on_click(cx.listener(|d,_,w,cx|{d.adding=true;for e in [&d.name,&d.purpose,&d.variable]{e.update(cx,|s,cx|s.set_value("",w,cx));}cx.notify();})))
            .child(Button::new("owner-secret-close").small().outline().disabled(self.busy).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,w,cx|d.close(w,cx)))));}
        body
    }
}
impl AgentWindow{
    pub(super) fn open_secret_manager(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let shared=self.secret_requests.shared.clone();anyhow::ensure!(shared.owner_available(),i18n::text("secret.unavailable"));
        let project=self.project_ui.current_binding();let library=self.library_root.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("secret.manager"),520.,420.).min_size(420.,340.).icon("shield"),move|_,w,cx|SecretListDialog::new(shared,project,library,w,cx))?;Ok(())
    }
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn cold_unavailable_manager_preserves_nonsecret_prompt_and_withholds_api_prefix(){
        let guard=ResultGuard::default();
        assert_eq!(guard.project_prompt_for_scope("Summarize the paper",None).unwrap(),"Summarize the paper");
        let fixture="sk-proj-TESTabcd98765EFGHIJ4KLMNOP98";
        let projected=guard.project_prompt_for_scope(fixture,None).unwrap();
        assert!(!projected.contains(fixture));assert!(projected.contains("******"));assert!(!projected.contains("secret:"));
    }
    #[test]fn secure_buffer_masks_and_drops_without_history(){
        let mut b=SecretBuffer::default();assert!(b.append("fixture-key-123"));
        assert_eq!(b.masked(),"•".repeat(15));assert!(!b.append("\n"));
        b.backspace();assert_eq!(b.masked(),"•".repeat(14));b.clear();assert!(!b.ready());assert_eq!(b.masked(),"");
        assert!(b.append("abcd"));assert!(b.take().is_ok());assert!(!b.ready());
    }
}

// Dedicated native-only literature API credential acquisition. Reuses the
// private input buffer and single owner-held SecretManager; never an ordinary
// text field or a model-facing tool credential.
#[derive(Clone)]
pub(crate) struct LiteratureApiAccess(SharedSecrets);
impl LiteratureApiAccess {
    pub(crate) fn new(cx:&mut App)->Self{Self(SharedSecrets::global(cx))}
    pub(crate) fn prepare(&self,query:litshop_capture::literature_search::LiteratureQuery,route:litshop_network::ResolvedRoute)->Result<litshop_research::execution_secrets::LiteratureApiReview>{
        anyhow::ensure!(self.0.ready(),i18n::text("acquisition.api.unavailable"));
        self.0.read(|m|m.prepare_literature_search(query,route)).map_err(|_|anyhow!(i18n::text("acquisition.api.unavailable")))
    }
    pub(crate) fn execute(&self,review:litshop_research::execution_secrets::LiteratureApiReview,cancel:&AtomicBool)->Result<litshop_capture::literature_search::SearchPage>{
        anyhow::ensure!(self.0.ready()&&!cancel.load(Ordering::Acquire),i18n::text("acquisition.cancelled"));
        let grant=self.0.read(|m|m.approve_literature_search(review,true))?;
        let page=grant.execute(cancel)?;
        self.0.guard.check_json(&serde_json::to_value(&page)?)?;Ok(page)
    }
}
pub(crate) fn open_literature_api_key<T:'static>(provider:litshop_capture::literature_search::SearchProvider,library:PathBuf,window:&mut Window,cx:&mut Context<T>)->Result<()> {
    anyhow::ensure!(provider.requires_api_key(),"Provider credential not required");
    let shared=SharedSecrets::global(cx);
    owned_dialog::open(window,cx,DialogSpec::new(i18n::text("acquisition.api.credential"),470.,285.).min_size(390.,250.).icon("shield"),move|_,w,cx|LiteratureCredentialDialog::new(provider,library,shared,w,cx))?;Ok(())
}
struct LiteratureCredentialDialog{
    provider:litshop_capture::literature_search::SearchProvider,library:PathBuf,shared:SharedSecrets,field:Entity<SecretField>,storage:StorageMode,busy:bool,error:bool,
}
impl LiteratureCredentialDialog{
    fn new(provider:litshop_capture::literature_search::SearchProvider,library:PathBuf,shared:SharedSecrets,window:&mut Window,cx:&mut Context<Self>)->Self{
        let field=cx.new(|cx|SecretField::new(window,cx));cx.observe(&field,|_,_,cx|cx.notify()).detach();field.read(cx).focus.focus(window);
        let weak=cx.weak_entity();window.on_window_should_close(cx,move|w,cx|weak.update(cx,|d,_|!d.busy).unwrap_or(false)&&owned_dialog::prepare_child_close(w,cx));
        Self{provider,library,shared,field,storage:StorageMode::SessionOnly,busy:false,error:false}
    }
    fn save(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||!self.field.read(cx).ready(){return}let Ok(value)=self.field.update(cx,|f,cx|f.take(cx))else{self.error=true;cx.notify();return};
        self.busy=true;self.error=false;let provider=self.provider;let shared=self.shared.clone();let storage=self.storage;
        self.field.update(cx,|f,cx|f.set_enabled(false,cx));
        let task=cx.background_executor().spawn(async move{shared.write(|m|m.register_literature_api_key(provider,value,storage,true).map(|_|()))});
        cx.spawn_in(window,async move|weak,cx|{let result=task.await;let _=cx.update(|window,app|weak.update(app,|d,cx|{
            d.busy=false;d.field.update(cx,|f,cx|f.set_enabled(true,cx));if result.is_ok(){window.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}})}else{d.error=true;cx.notify();}
        }));}).detach();cx.notify();
    }
    fn manage(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy{return}let shared=self.shared.clone();let library=self.library.clone();self.field.update(cx,|f,cx|f.clear(cx));
        let _=owned_dialog::open(window,cx,DialogSpec::new(i18n::text("secret.manager"),520.,420.).min_size(420.,340.).icon("shield"),move|_,w,cx|SecretListDialog::new(shared,None,library,w,cx));
    }
}
impl Render for LiteratureCredentialDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().gap_2().p_3().bg(rgb(ds::SURFACE))
            .child(div().text_sm().child(self.provider.label()))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(self.provider.endpoint()))
            .child(div().text_sm().child(i18n::text("acquisition.api.credential.help")))
            .child(self.field.clone())
            .child(storage_controls(self.storage,self.shared.os_vault.load(Ordering::Acquire),self.busy,|d:&mut LiteratureCredentialDialog,mode,cx|{d.storage=mode;cx.notify();},cx))
            .children(self.error.then(||div().text_xs().text_color(rgb(ds::DANGER)).child(i18n::text("acquisition.api.unavailable"))))
            .child(div().flex_1())
            .child(div().flex().items_center().justify_end().gap_2()
                .child(Button::new("literature-api-manage").small().outline().disabled(self.busy).label(i18n::compact("secret.manager")).on_click(cx.listener(|d,_,w,cx|d.manage(w,cx))))
                .child(Button::new("literature-api-cancel").small().outline().disabled(self.busy).label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,w,cx|{if !d.busy{w.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}});}})))
                .child(Button::new("literature-api-apply").small().outline().disabled(self.busy||!self.field.read(cx).ready()).label(i18n::compact("study.create.apply")).on_click(cx.listener(|d,_,w,cx|d.save(w,cx)))))
    }
}
