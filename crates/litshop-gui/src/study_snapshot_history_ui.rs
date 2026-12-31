//! Actual device snapshot catalog. Browse is read-only while research runs;
//! maintenance is independently fenced and uses the original immutable pin.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use gpui_component::{button::{Button,ButtonVariants},Disableable,Sizable};
use litshop_research::{
    execution_secrets::SecretMatcher,
    study_workspace::RelativePath,
    workspace_snapshot_owner::{OwnerSnapshotLease,OwnerChatSnapshotLease,ChatSnapshotBinding},
    workspace_snapshot_runtime::{default_snapshot_store_path,default_chat_snapshot_store_path,prepare_default_chat_snapshot_store_path,open_default_snapshot_store},
    workspace_snapshot_routing::{open_for_version,open_for_new},
    workspace_snapshots::{SnapshotHistory,SnapshotSummary,SnapshotVersion,SnapshotEntryKind,SnapshotOrigin,SnapshotToolCategory,RestoreChange,RestoreReceipt,SnapshotFileMetadata},
};
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::Duration};
use uuid::Uuid;
const HISTORY_LIMIT:usize=128;
const ENTRIES_PAGE:usize=24;
const MAX_SELECTED:usize=256;
type MatcherFactory=Arc<dyn Fn()->Result<Arc<SecretMatcher>>+Send+Sync>;
#[derive(Clone)]
enum Target {
    Research {project:project_review::ProjectBinding, library:PathBuf},
    Chat(ChatSnapshotBinding),
}
#[derive(Clone)]
struct Binding {target:Target,id:Uuid,store:PathBuf}
enum MaintenanceLease{Research(OwnerSnapshotLease),Chat(OwnerChatSnapshotLease)}
impl MaintenanceLease{
    fn workspace(&self)->&litshop_research::study_workspace::WorkspaceLease{match self{Self::Research(r)=>r.workspace(),Self::Chat(c)=>c.workspace()}}
    fn current(&self)->Result<()>{match self{Self::Research(r)=>r.current(),Self::Chat(c)=>c.current()}}
    fn verify_selection(&self)->Result<()>{match self{Self::Research(r)=>r.verify_selection(),Self::Chat(c)=>c.verify_selection()}}
}
impl Binding {
    fn project(&self)->Result<StudyProject>{
        let Target::Research{project,library}=&self.target else{return Err(anyhow!("Not a research binding"))};
        let current=StudyProject::open(&project.root,library)?;
        let snapshot=current.snapshot()?;
        anyhow::ensure!(snapshot.id==project.id&&snapshot.generation==project.generation,i18n::text("study.stale"));
        Ok(current)
    }
    fn history(&self)->Result<Option<SnapshotHistory>>{
        match &self.target{Target::Research{..}=>{self.project()?;},Target::Chat(chat)=>chat.verify()?}
        match std::fs::symlink_metadata(&self.store){
            Ok(_)=>SnapshotHistory::open(&self.store,self.id).map(Some),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e.into()),
        }
    }
    fn maintenance(&self)->Result<MaintenanceLease>{
        match &self.target{
            Target::Research{project,..}=>OwnerSnapshotLease::acquire(self.project()?,self.id,project.generation,true).map(MaintenanceLease::Research),
            Target::Chat(chat)=>chat.acquire(true).map(MaintenanceLease::Chat),
        }
    }
    fn task_titles(&self)->BTreeMap<Uuid,String>{
        let Target::Research{project,..}=&self.target else{return BTreeMap::new()};
        litshop_research::study_scheduler::read_study_dashboard(&project.root.join("schedule")).ok()
            .map(|d|d.schedule.tasks.into_iter().filter_map(|t|Uuid::parse_str(&t.id).ok().map(|id|(id,t.title))).collect()).unwrap_or_default()
    }
}
enum Reply{
    Preview{changes:Vec<RestoreChange>, unsupported:BTreeSet<String>},
    Captured,
    Restored(RestoreReceipt),
    Refused,
}
struct Worker{
    cancel:Arc<AtomicBool>,
    confirm:Option<mpsc::SyncSender<()>>,
    receive:mpsc::Receiver<Reply>,
}
impl Drop for Worker {fn drop(&mut self){self.cancel.store(true,Ordering::Release);}}
struct HistoryDialog{
    owner:DialogOwner<AgentWindow>, binding:Binding, matcher:MatcherFactory,
    summaries:Vec<SnapshotSummary>, task_titles:BTreeMap<Uuid,String>, pending_safety:BTreeSet<Uuid>,
    selected:Option<Uuid>, version:Option<SnapshotVersion>,
    paths:BTreeSet<String>, page:usize,
    loading:bool, worker:Option<Worker>, preview:Option<(Vec<RestoreChange>,BTreeSet<String>)>,
    saving:std::rc::Rc<Cell<bool>>, notice:Option<&'static str>, receipt:Option<RestoreReceipt>,
}
impl AgentWindow{
    pub(super) fn open_snapshot_history(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.conversation_navigation_enabled(),i18n::text("study.busy"));
        let project=self.project_ui.current_binding().context(i18n::text("study.stale"))?;
        let id=Uuid::parse_str(&project.id)?;
        let binding=Binding{target:Target::Research{project,library:self.library_root.clone()},id,store:default_snapshot_store_path(id)?};
        self.open_bound_snapshot_history(binding,window,cx)
    }
    pub(in crate::agent_ui) fn open_chat_snapshot_history(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.conversation_navigation_enabled()&&self.active==id,i18n::text("study.stale"));
        let c=self.conversations.get(id).context(i18n::text("study.not-found"))?;
        anyhow::ensure!(c.independent&&c.owner_project.is_none()&&self.writable_chat(c),i18n::text("study.stale"));
        let root=c.independent_workspace.clone().context(i18n::text("study.stale"))?;
        let presence=self.held_chat_presence(id).context(i18n::text("study.stale"))?;
        let chat=ChatSnapshotBinding::prepare(presence,root,self.library_root.clone())?;
        let id=chat.id();
        self.open_bound_snapshot_history(Binding{target:Target::Chat(chat),id,store:default_chat_snapshot_store_path(id)?},window,cx)
    }
    fn open_bound_snapshot_history(&mut self,binding:Binding,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let matcher:MatcherFactory=Arc::new(super::super::execution_secret_ui::snapshot_matcher_factory(cx));
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("snapshot.history.title"),790.,480.).min_size(620.,360.).icon("history"),
            move|owner,w,cx|HistoryDialog::new(owner,binding,matcher,w,cx))?;
        Ok(())
    }
}
impl HistoryDialog{
    fn new(owner:DialogOwner<AgentWindow>,binding:Binding,matcher:MatcherFactory,window:&mut Window,cx:&mut Context<Self>)->Self{
        let saving=std::rc::Rc::new(Cell::new(false));let veto=saving.clone();
        window.on_window_should_close(cx,move|w,cx|!veto.get()&&owned_dialog::prepare_child_close(w,cx));
        let mut this=Self{owner,binding,matcher,summaries:vec![],task_titles:BTreeMap::new(),pending_safety:BTreeSet::new(),selected:None,version:None,paths:BTreeSet::new(),page:0,loading:false,worker:None,preview:None,saving,notice:None,receipt:None};
        this.refresh(window,cx);this
    }
    fn close(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.saving.get(){return}self.worker.take();
        window.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}});
    }
    fn refresh(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.loading||self.worker.is_some(){return}
        self.loading=true;self.selected=None;self.version=None;self.paths.clear();self.preview=None;self.page=0;
        let binding=self.binding.clone();
        let work=cx.background_executor().spawn(async move{
            let history=binding.history()?;
            let (summaries,pending)=match history{Some(h)=>(h.recent(HISTORY_LIMIT)?,h.restore_operations()?.into_iter().filter(|r|r.state!="complete").map(|r|r.recovery_snapshot).collect()),None=>(vec![],BTreeSet::new())};
            // Task titles are looked up only in this selected research. Missing
            // historical labels stay absent rather than exposing raw UUIDs.
            let titles=binding.task_titles();
            Ok::<_,anyhow::Error>((summaries,titles,pending))
        });
        cx.spawn_in(window,async move|weak,cx|{
            let output=work.await;let _=cx.update(|_,app|{let _=weak.update(app,|this,cx|{
                this.loading=false;
                match output{Ok((summaries,titles,pending))=>{this.summaries=summaries;this.task_titles=titles;this.pending_safety=pending;},Err(_)=>{this.summaries.clear();this.pending_safety.clear();this.notice=Some("snapshot.history.load-failed");}}
                cx.notify();
            });});
        }).detach();cx.notify();
    }
    fn choose(&mut self,id:Uuid,window:&mut Window,cx:&mut Context<Self>){
        if self.loading||self.worker.is_some()||!self.summaries.iter().any(|s|s.snapshot_id==id){return}
        self.selected=Some(id);self.version=None;self.paths.clear();self.page=0;self.preview=None;self.loading=true;self.notice=None;
        let binding=self.binding.clone();let job=cx.background_executor().spawn(async move{
            binding.history()?.context("Snapshot catalog unavailable")?.version(id)
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=job.await;let _=cx.update(|_,app|{let _=weak.update(app,|this,cx|{
                this.loading=false;if this.selected==Some(id){match result{Ok(v)=>this.version=Some(v),Err(_)=>this.notice=Some("snapshot.history.load-failed")}}cx.notify();
            });});
        }).detach();cx.notify();
    }
    fn owner_idle(&self,cx:&mut Context<Self>)->Result<()>{
        self.owner.update_entity(cx,|agent,_|{
            anyhow::ensure!(agent.conversation_navigation_enabled(),i18n::text("study.stale"));
            match &self.binding.target{
                Target::Research{project,..}=>{
                    anyhow::ensure!(agent.project_ui.current_binding().as_ref()==Some(project),i18n::text("study.stale"));
                    anyhow::ensure!(!agent.conversations.values().any(|c|c.sidebar_project().is_some_and(|p|p.id==project.id&&p.root==project.root)&&(c.busy||c.connected)),i18n::text("study.archive.history-stop-active"));
                    agent.scheduler_ui.release_idle_for_archive(&project.root)
                },
                Target::Chat(chat)=>{
                    use litshop_plugins::acp_queue::QueueEntryState as Q;
                    let id=chat.chat_id();
                    let c=agent.conversations.get(id).context(i18n::text("study.stale"))?;
                    let current=agent.held_chat_presence(id).context(i18n::text("study.stale"))?;
                    let queued=agent.manager.queue_status(id).is_some_and(|q|q.entries.iter().any(|e|matches!(e.state,Q::Pending|Q::Retained|Q::Dispatching{..}|Q::Uncertain{..})));
                    anyhow::ensure!(chat.matches_presence(&current)&&c.independent&&c.owner_project.is_none()&&c.independent_workspace.as_deref()==Some(chat.workspace_root())&&agent.writable_chat(c),i18n::text("study.stale"));
                    anyhow::ensure!(!c.busy&&!c.connected&&!queued&&!c.prompt_draft.busy&&c.xml_worker.is_none()&&c.turn.is_none()&&!agent.closing_conversations.contains(id)&&c.independent_lease.is_none()&&!c.subagent_worker_active(),i18n::text("snapshot.history.busy"));
                    Ok(())
                },
            }
        })?
    }
    fn begin(&mut self,restore:bool,window:&mut Window,cx:&mut Context<Self>){
        if self.worker.is_some()||self.loading||self.saving.get(){return}
        let selection=if restore{
            let Some(id)=self.selected else{return};
            if self.paths.is_empty(){return}
            let paths=self.paths.iter().map(|p|RelativePath::new(p)).collect::<Result<Vec<_>>>();
            match paths{Ok(p)=>Some((id,p)),Err(_)=>return}
        } else{None};
        if self.owner_idle(cx).is_err(){self.notice=Some("snapshot.history.busy");cx.notify();return}
        let (tx,rx)=mpsc::sync_channel(4);let (approve_tx,approve_rx)=mpsc::sync_channel(1);
        let cancel=Arc::new(AtomicBool::new(false));let cancelled=cancel.clone();let factory=self.matcher.clone();let binding=self.binding.clone();
        let spawned=std::thread::Builder::new().name("owner-snapshot-maintenance".into()).spawn(move||{
            let result=(||->Result<()>{
                let owner=binding.maintenance()?;
                let lease=owner.workspace();
                let guard=||!cancelled.load(Ordering::Acquire)&&owner.current().is_ok();
                let matcher=factory()?;
                if let Some((id,paths))=selection{
                    let mut store=open_for_version(&binding.store,lease,id)?;
                    store.set_secret_matcher(matcher);
                    let preview=store.preview_restore(lease,id,&paths,&guard)?;
                    let changes=preview.changes().to_vec();
                    let unsupported=preview.unsupported().iter().cloned().collect::<BTreeSet<_>>();
                    let has_changes=!changes.is_empty()&&unsupported.is_empty();
                    tx.send(Reply::Preview{changes,unsupported})?;
                    if !has_changes{return Ok(())}
                    // The exact preview, same backend instance and exclusive
                    // lease remain on this worker. Closing/cancelling drops
                    // all authority; neither another task nor an ID can apply.
                    loop{
                        if !guard(){return Ok(())}
                        match approve_rx.recv_timeout(Duration::from_millis(200)){
                            Ok(())=>break,
                            Err(mpsc::RecvTimeoutError::Timeout)=>continue,
                            Err(mpsc::RecvTimeoutError::Disconnected)=>return Ok(()),
                        }
                    }
                    owner.verify_selection()?;
                    store.set_secret_matcher(factory()?);
                    let receipt=store.apply_restore(lease,preview,true,&guard)?;
                    tx.send(Reply::Restored(receipt))?;
                }else{
                    let mut store=match &binding.target{
                        Target::Research{..}=>open_default_snapshot_store(lease)?,
                        Target::Chat(_)=>{
                            let root=prepare_default_chat_snapshot_store_path(lease)?;
                            anyhow::ensure!(root==binding.store,"Chat snapshot namespace changed");
                            open_for_new(&root,lease)?
                        },
                    };
                    store.set_origin(SnapshotOrigin::Manual);
                    store.set_secret_matcher(matcher);
                    store.capture(lease,&guard)?;
                    tx.send(Reply::Captured)?;
                }
                Ok(())
            })();
            if result.is_err() {let _=tx.send(Reply::Refused);}
        });
        if spawned.is_err(){self.notice=Some("snapshot.history.operation-failed");cx.notify();return}
        self.preview=None;self.receipt=None;self.notice=None;
        self.worker=Some(Worker{cancel,confirm:Some(approve_tx),receive:rx});self.saving.set(!restore);
        let executor=cx.background_executor().clone();
        cx.spawn_in(window,async move|weak,cx|loop{
            executor.timer(Duration::from_millis(100)).await;
            let update=cx.update(|window,app|weak.update(app,|this,cx|this.poll_worker(window,cx)));
            if !matches!(update,Ok(Ok(true))){break}
        }).detach();cx.notify();
    }
    fn poll_worker(&mut self,window:&mut Window,cx:&mut Context<Self>)->bool{
        let Some(worker)=self.worker.as_mut()else{return false};
        match worker.receive.try_recv(){
            Err(mpsc::TryRecvError::Empty)=>return true,
            Ok(Reply::Preview{changes,unsupported})=>{
                let waiting=!changes.is_empty()&&unsupported.is_empty();
                self.preview=Some((changes,unsupported));self.page=0;cx.notify();
                if waiting{return true}
                self.worker.take();self.saving.set(false);return false
            },
            Ok(Reply::Captured)=>self.notice=Some("snapshot.history.captured"),
            Ok(Reply::Restored(receipt))=>{self.receipt=Some(receipt);self.notice=Some("snapshot.history.restored");},
            Ok(Reply::Refused)|Err(mpsc::TryRecvError::Disconnected)=>self.notice=Some(if self.saving.get(){"snapshot.history.operation-failed"}else{"snapshot.history.preview-failed"}),
        }
        self.worker.take();self.saving.set(false);self.refresh(window,cx);false
    }
    fn confirm(&mut self,cx:&mut Context<Self>){
        if !self.owner.is_current(cx)||self.saving.get()||!self.preview.as_ref().is_some_and(|(changes,blocked)|!changes.is_empty()&&blocked.is_empty()){return}
        if let Some(sent)=self.worker.as_mut().and_then(|w|w.confirm.take()){
            if sent.send(()).is_ok(){self.saving.set(true);}else{self.notice=Some("snapshot.history.operation-failed");}
        }
        cx.notify();
    }
}
fn backend_label(value:&str)->&str{match value{"native-v1"|"native"=>"Native","layerfs"=>"LayerFS",_=>"?"}}
fn date(ms:i64)->String{chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms).map(|d|d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()}
fn size_label(n:u64)->String{if n>=1<<30{format!("{:.2} GiB",n as f64/(1u64<<30) as f64)}else if n>=1<<20{format!("{:.2} MiB",n as f64/(1u64<<20) as f64)}else if n>=1<<10{format!("{:.2} KiB",n as f64/(1u64<<10) as f64)}else{format!("{n} B")}}
fn origin(o:&SnapshotOrigin)->(&'static str,Option<Uuid>){
    match o{
        SnapshotOrigin::Manual=>("snapshot.history.manual",None),
        SnapshotOrigin::AgentMutation{task_id,category}=>(
            match category{SnapshotToolCategory::Write=>"snapshot.history.write",SnapshotToolCategory::Delete=>"snapshot.history.delete",SnapshotToolCategory::CreateDirectory=>"snapshot.history.mkdir",SnapshotToolCategory::Restore=>"snapshot.history.restore-before"},*task_id),
        SnapshotOrigin::AgentRun{task_id}=>("snapshot.history.run-before",*task_id),
        SnapshotOrigin::RestoreSafety{..}=>("snapshot.history.restore-safety",None),
    }
}
fn kind(k:&SnapshotEntryKind)->String{
    match k{
        SnapshotEntryKind::File{bytes,sha256}=>format!("{}  {}",size_label(*bytes),sha256.get(..12).unwrap_or("")),
        SnapshotEntryKind::Directory=>i18n::compact("snapshot.history.directory").into(),
        SnapshotEntryKind::DependencyLink{link}=>format!("{} {}",i18n::compact("snapshot.history.link"),link.target_path.as_deref().map(approval_visible).unwrap_or_default()),
        SnapshotEntryKind::Missing=>i18n::compact("snapshot.history.missing").into(),
    }
}
fn metadata(value:Option<&SnapshotFileMetadata>)->String{
    let Some(m)=value else{return String::new()};
    let time=chrono::DateTime::<chrono::Utc>::from_timestamp(m.modified_unix_seconds,m.modified_nanoseconds)
        .map(|d|d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.9f").to_string()).unwrap_or_default();
    match m.unix_mode{Some(mode)=>format!("{mode:04o}  {time}"),None=>time}
}
fn sm(text:impl Into<SharedString>)->Div{div().text_xs().text_color(rgb(ds::MUTED)).child(text.into())}
impl Render for HistoryDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let busy=self.loading||self.worker.is_some();
        let list=div().w(px(248.)).flex_shrink_0().min_h_0().flex().flex_col().border_r_1().border_color(rgb(ds::LINE))
            .child(div().h(px(36.)).px_2().flex().items_center().justify_between().child(i18n::text("snapshot.history.title"))
                .child(Button::new("snapshot-history-refresh").small().ghost().disabled(busy).label(i18n::compact("snapshot.history.refresh")).on_click(cx.listener(|this,_,w,cx|{this.notice=None;this.refresh(w,cx)}))))
            .children((self.summaries.len()==HISTORY_LIMIT).then(||div().px_2().child(sm(i18n::text("snapshot.history.recent-limit")))))
            .child(div().id("snapshot-history-list").flex_1().min_h_0().overflow_y_scroll().px_2().gap_1().flex().flex_col()
                .children(self.summaries.iter().enumerate().map(|(index,row)|{
                    let id=row.snapshot_id;let selected=self.selected==Some(id);
                    let reason=row.origin.as_ref().map(origin);
                    div().id(("snapshot-history-row",index)).min_h(px(50.)).px_2().py_1().rounded_md().flex().flex_col().min_w_0()
                        .when(selected,|d|d.bg(rgb(ds::SIDEBAR))).when(!busy,|d|d.cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))))
                        .child(div().flex().gap_2().items_center().justify_between().child(div().text_sm().child(date(row.created_ms))).child(sm(backend_label(&row.backend).to_owned())))
                        .child(sm(format!("{} {} · {}",row.files,i18n::compact("snapshot.history.files"),size_label(row.bytes.max(0) as u64))))
                        .children(self.pending_safety.contains(&id).then(||sm(i18n::text("snapshot.history.pending"))))
                        .children((row.known_matcher==Some(false)).then(||sm(i18n::text("snapshot.history.basic-filter"))))
                        .children(reason.map(|(key,task)|{let title=task.and_then(|id|self.task_titles.get(&id)).map(|s|approval_visible(s));sm(match title{Some(t)=>format!("{} · {t}",i18n::text(key)),None=>i18n::text(key).into()})}))
                        .on_click(cx.listener(move|this,_,w,cx|this.choose(id,w,cx)))
                }))
                .children((!self.loading&&self.summaries.is_empty()).then(||div().p_2().child(sm(i18n::text("snapshot.history.empty"))))));
        let mut detail=div().flex_1().min_w_0().min_h_0().flex().flex_col().p_3().gap_2();
        if let Some((changes,unsupported))=&self.preview{
            let pages=changes.len().div_ceil(ENTRIES_PAGE).max(1);let start=self.page.min(pages-1)*ENTRIES_PAGE;
            detail=detail.child(div().flex().items_center().justify_between()
                .child(i18n::text("snapshot.history.preview"))
                .child(sm(format!("{} {}",changes.len(),i18n::compact("snapshot.history.changes"))))
                .child(div().flex().gap_1().items_center()
                    .child(Button::new("snapshot-preview-prev").small().ghost().disabled(self.saving.get()||self.page==0).label(i18n::compact("snapshot.history.prev")).on_click(cx.listener(|this,_,_,cx|{this.page=this.page.saturating_sub(1);cx.notify();})))
                    .child(sm(format!("{}/{}",self.page.min(pages-1)+1,pages)))
                    .child(Button::new("snapshot-preview-next").small().ghost().disabled(self.saving.get()||self.page+1>=pages).label(i18n::compact("snapshot.history.next")).on_click(cx.listener(move|this,_,_,cx|{this.page=(this.page+1).min(pages-1);cx.notify();})))))
                .child(sm(i18n::text(if unsupported.is_empty(){"snapshot.history.recovery-kept"}else{"snapshot.history.unsupported"})))
                .child(div().id("snapshot-restore-changes").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                    .children(changes.iter().skip(start).take(ENTRIES_PAGE).map(|change|{
                        div().w_full().min_w_0().px_2().py_1().rounded_md().bg(rgb(ds::SIDEBAR))
                            .flex().flex_col().gap_1()
                            .child(div().text_sm().child(approval_visible(&change.path)))
                            .child(div().flex().min_w_0().items_center().gap_2()
                                .child(div().flex_1().min_w_0().child(sm(kind(&change.before))))
                                .child(ds::icon("chevron-right",ds::MUTED,14.))
                                .child(div().flex_1().min_w_0().child(sm(kind(&change.after)))))
                            .children((change.before_metadata!=change.after_metadata&&change.after_metadata.is_some()).then(||div().flex().items_center().gap_2().min_w_0()
                                .child(div().flex_1().min_w_0().child(sm(metadata(change.before_metadata.as_ref()))))
                                .child(ds::icon("chevron-right",ds::MUTED,14.))
                                .child(div().flex_1().min_w_0().child(sm(metadata(change.after_metadata.as_ref()))))))
                            .children(unsupported.contains(&change.path).then(||div().text_xs().text_color(rgb(ds::DANGER)).child(i18n::text("snapshot.history.unsupported"))))
                    })))
                .children(changes.is_empty().then(||sm(i18n::text("snapshot.history.no-changes"))));
        } else if let Some(v)=&self.version{
            let total=v.manifest.entries.len();let pages=total.div_ceil(ENTRIES_PAGE).max(1);let start=self.page.min(pages-1)*ENTRIES_PAGE;
            detail=detail.child(div().flex().items_center().justify_between().gap_2()
                .child(sm(format!("{} {} · {} {}",total,i18n::compact("snapshot.history.entries"),self.paths.len(),i18n::compact("snapshot.history.selected"))))
                .child(div().flex().gap_1().items_center()
                    .child(Button::new("snapshot-entries-prev").small().ghost().disabled(busy||self.page==0).label(i18n::compact("snapshot.history.prev")).on_click(cx.listener(|this,_,_,cx|{this.page=this.page.saturating_sub(1);cx.notify();})))
                    .child(sm(format!("{}/{}",self.page.min(pages-1)+1,pages)))
                    .child(Button::new("snapshot-entries-next").small().ghost().disabled(busy||self.page+1>=pages).label(i18n::compact("snapshot.history.next")).on_click(cx.listener(move|this,_,_,cx|{this.page=(this.page+1).min(pages-1);cx.notify();})))))
                .child(div().id("snapshot-entries").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                    .children(v.manifest.entries.iter().skip(start).take(ENTRIES_PAGE).enumerate().map(|(index,e)|{
                        let path=e.path.clone();let checked=self.paths.contains(&e.path);
                        div().id(("snapshot-entry",index+start)).min_h(px(32.)).px_1().py_1().w_full().min_w_0().flex().items_center().gap_2().rounded_sm()
                            .when(!busy,|d|d.cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))))
                            .child(div().size(px(16.)).flex_shrink_0().flex().items_center().justify_center().rounded_sm().border_1().border_color(rgb(ds::LINE)).children(checked.then(||ds::icon("check",ds::MUTED,13.))))
                            .child(div().flex_1().min_w_0().text_sm().child(approval_visible(&e.path)))
                            .child(sm(kind(&e.kind)))
                            .on_click(cx.listener(move|this,_,_,cx|{
                                if !this.loading&&this.worker.is_none(){
                                    if !this.paths.remove(&path)&&this.paths.len()<MAX_SELECTED{this.paths.insert(path.clone());}
                                    if this.paths.len()==MAX_SELECTED{this.notice=Some("snapshot.history.selection-limit");}else if this.notice==Some("snapshot.history.selection-limit"){this.notice=None;}
                                    cx.notify();
                                }
                            }))
                    })));
        } else {detail=detail.child(div().flex_1().child(sm(i18n::text(if self.loading{"snapshot.history.loading"}else{"snapshot.history.choose"}))));}
        let can_confirm=self.worker.is_some()&&!self.saving.get()&&self.preview.as_ref().is_some_and(|(a,b)|!a.is_empty()&&b.is_empty());
        let footer=div().h(px(42.)).flex_shrink_0().px_3().gap_2().w_full().flex().items_center()
            .child(div().flex_1().min_w_0().children(self.notice.map(|key|sm(i18n::text(key)))))
            .children(self.receipt.as_ref().map(|r|sm(format!("{} {}",r.changed_paths.len(),i18n::compact("snapshot.history.changes")))))
            .child(Button::new("snapshot-history-capture").small().outline().label(i18n::compact("snapshot.history.capture")).disabled(busy).on_click(cx.listener(|this,_,w,cx|this.begin(false,w,cx))))
            .child(Button::new("snapshot-history-close").small().outline().label(i18n::compact("study.cancel")).disabled(self.saving.get()).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
            .child(Button::new("snapshot-history-restore").small().outline()
                .label(i18n::compact(if can_confirm{"snapshot.history.confirm"}else{"snapshot.history.preview"}))
                .disabled(!can_confirm&&(busy||self.paths.is_empty()||self.preview.is_some()))
                .on_click(cx.listener(move|this,_,w,cx|{if can_confirm{this.confirm(cx)}else{this.begin(true,w,cx)}})));
        div().size_full().min_h_0().min_w_0().flex().flex_col().bg(rgb(ds::SURFACE)).text_sm()
            .child(div().flex_1().min_h_0().w_full().flex().child(list).child(detail)).child(footer)
    }
}
