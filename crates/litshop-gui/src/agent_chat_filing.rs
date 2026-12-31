//! Local organization only. A catalog row is not a remote session, permission,
//! provider history proof or executable. Disk I/O never runs inside GPUI's render callback.
use super::*;
use litshop_research::agent_chat_catalog::{ChatBody, ChatCatalog, ChatPresence, ChatProject, ChatRecord};
use litshop_research::study_project::StudyProject;
use std::time::{Duration,Instant};

fn project(p:&project_review::ProjectBinding)->ChatProject{
    ChatProject{id:p.id.clone(),root:p.root.clone(),generation:p.generation}
}
fn bound(p:&ChatProject,current:&project_review::ProjectBinding)->bool{
    p.id==current.id&&p.root==current.root
}
#[derive(Clone,PartialEq,Eq,Default)]
struct Stamp { draft:String, count:usize, last_len:usize, workspace_policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy> }
impl Stamp {
    fn from_body(body:&ChatBody)->Self{ Self{draft:body.draft.clone(),count:body.messages.len(),last_len:body.messages.last().map_or(0,|m|m.1.len()),workspace_policy:body.workspace_policy} }
}
struct Flight{rx:mpsc::Receiver<Result<(ChatRecord,Option<Arc<ChatPresence>>,Option<PathBuf>)>>,stamp:Stamp,destination:Option<project_review::ProjectBinding>}
#[derive(Default)]
pub(super) struct Filing {
    saved:BTreeMap<String,ChatRecord>,
    leases:BTreeMap<String,Arc<ChatPresence>>,
    inflight:BTreeMap<String,Flight>,
    snapshot:BTreeMap<String,Stamp>,
    dirty:BTreeMap<String,Instant>,
    failed:BTreeSet<String>,
    listing:Option<(ChatProject,mpsc::Receiver<Result<Vec<ChatRecord>>>)>,
    listed:Option<ChatProject>,
    rows:Vec<ChatRecord>,
    independent_rows:Vec<ChatRecord>,
    independent_listing:Option<mpsc::Receiver<Result<Vec<ChatRecord>>>>,
    independent_listed:bool,
    page:usize,
    force_flush:bool,
    closing_window:bool,
}
impl Filing {
    fn pending_io(&self)->bool{self.listing.is_some()||self.independent_listing.is_some()||!self.inflight.is_empty()||!self.dirty.is_empty()}
    fn frozen(&self,id:&str)->bool{self.failed.contains(id)||self.inflight.get(id).is_some_and(|f|f.destination.is_some())}
    fn start(&mut self,id:&str,stamp:Stamp,dest:Option<project_review::ProjectBinding>,f:impl FnOnce()->Result<(ChatRecord,Option<Arc<ChatPresence>>,Option<PathBuf>)>+Send+'static)->Result<()>{
        anyhow::ensure!(!self.inflight.contains_key(id),i18n::text("study.busy"));
        let(tx,rx)=mpsc::sync_channel(1);
        std::thread::Builder::new().name("research-chat-save".into()).spawn(move||{let _=tx.send(f());})?;
        self.inflight.insert(id.to_owned(),Flight{rx,stamp,destination:dest});Ok(())
    }
    fn invalidate_list(&mut self){self.listed=None;self.independent_listed=false;}
}
fn stamp(c:&Conversation,cx:&App)->Stamp{
    Stamp{draft:c.composer.read(cx).value().to_string(),count:c.messages.len(),last_len:c.messages.last().map_or(0,|m|m.1.len()),workspace_policy:Some(c.workspace_policy)}
}
fn body(c:&Conversation,marker:&Stamp)->ChatBody{
    let title=c.messages.first().map(|_|conversation_title(c)).or_else(||marker.draft.split_whitespace().next().map(|t|t.chars().take(32).collect())).unwrap_or_else(||i18n::compact("agent.chat").to_string());
    ChatBody{title,draft:marker.draft.clone(),messages:c.messages.clone(),workspace_policy:Some(c.workspace_policy)}
}
impl AgentWindow{
    /// Poll independently of paint. An in-flight read is not a new frame:
    /// publish its completion/error or a change in the pending indicator.
    pub(super) fn update_filing(&mut self,cx:&mut Context<Self>)->bool{
        if self.config_open{return false;}
        let was_pending=self.chat_filing.pending_io();
        let mut done=Vec::new();
        for (id,flight) in &self.chat_filing.inflight {
            match flight.rx.try_recv(){Ok(result)=>done.push((id.clone(),result)),Err(mpsc::TryRecvError::Disconnected)=>done.push((id.clone(),Err(anyhow::anyhow!(i18n::text("study.worker-failed"))))),Err(mpsc::TryRecvError::Empty)=>{}}
        }
        let mut changed=!done.is_empty();
        for (id,result) in done{
            let flight=self.chat_filing.inflight.remove(&id).unwrap();
            match result{
                Ok((row,lease,workspace))=>{
                    if let Some(lease)=lease{self.chat_filing.leases.insert(id.clone(),lease);}if row.readonly{self.chat_filing.leases.remove(&id);}
                    if let Some(workspace)=workspace{if let Some(c)=self.conversations.get_mut(&id){c.independent=true;c.independent_workspace=Some(workspace);}}
                    if row.is_independent(){self.chat_filing.independent_rows.retain(|r|r.id!=row.id);self.chat_filing.independent_rows.insert(0,row.clone());self.chat_filing.independent_rows.truncate(128);}
                    if let Some(target)=flight.destination{
                        if let Some(c)=self.conversations.get_mut(&id){
                            c.revoke_research();c.independent=false;c.independent_workspace=None;c.owner_project=Some(target.clone());c.catalog_readonly=row.readonly;
                            c.project_binding=None;c.workspace_grant=false;c.research_mode=ResearchMode::None;c.research_scope=ResearchScopeChoice::Library;
                            c.public_search=None;c.public_context=None;c.mcp_selections.clear();c.mcp_context=None;c.browser_share=None;c.browser_context=None;
                            c.last_completed_normal_turn=None;
                        }
                        self.project_ui.reveal_sidebar_project(&target);
                        self.chat_filing.invalidate_list();
                    }
                    if let Some(c)=self.conversations.get_mut(&id){c.prompt_draft.flush_message_links(&id,&row.body.messages);}
                    self.chat_filing.snapshot.insert(id.clone(),flight.stamp);
                    self.chat_filing.saved.insert(id,row);
                },
                Err(error)=>{ self.chat_filing.failed.insert(id);self.error=Some(format!("{error:#}")); }
            }
        }
        let current=self.project_ui.current_binding();
        if let Some((which,rx))=&self.chat_filing.listing{
            let result=match rx.try_recv(){Ok(result)=>Some(result),Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!(i18n::text("study.worker-failed")))),Err(mpsc::TryRecvError::Empty)=>None};
            if let Some(result)=result{
                changed=true;
                let matches=current.as_ref().is_some_and(|p|bound(which,p));
                let which=which.clone();self.chat_filing.listing=None;
                if matches{
                    self.chat_filing.listed=Some(which);self.chat_filing.page=0;
                    match result{Ok(rows)=>self.chat_filing.rows=rows,Err(e)=>{self.chat_filing.rows.clear();self.error=Some(format!("{e:#}"));}}
                }
            }
        }
        if let Some(current)=current{
            let key=project(&current);
            if self.chat_filing.listing.is_none()&&self.chat_filing.listed.as_ref()!=Some(&key){
                let (tx,rx)=mpsc::sync_channel(1);let target=key.clone();
                match std::thread::Builder::new().name("research-chat-list".into()).spawn(move||{let result=ChatCatalog::device().and_then(|db|db.list_project(&target));let _=tx.send(result);}) {
                    Ok(_)=>self.chat_filing.listing=Some((key,rx)),Err(e)=>{changed=true;self.chat_filing.listed=Some(key);self.error=Some(e.to_string());}
                }
            }
        }
        if let Some(rx)=&self.chat_filing.independent_listing{
            let result=match rx.try_recv(){Ok(r)=>Some(r),Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!(i18n::text("study.worker-failed")))),Err(mpsc::TryRecvError::Empty)=>None};
            if let Some(result)=result{
                changed=true;self.chat_filing.independent_listing=None;self.chat_filing.independent_listed=true;
                match result{Ok(rows)=>self.chat_filing.independent_rows=rows,Err(e)=>{self.chat_filing.independent_rows.clear();self.error=Some(format!("{e:#}"));}}
            }
        }
        if !self.chat_filing.independent_listed&&self.chat_filing.independent_listing.is_none(){
            let(tx,rx)=mpsc::sync_channel(1);
            match std::thread::Builder::new().name("independent-chat-list".into()).spawn(move||{let _=tx.send(ChatCatalog::device().and_then(|db|db.list_independent(128)));}){
                Ok(_)=>self.chat_filing.independent_listing=Some(rx),Err(_)=>{self.chat_filing.independent_listed=true;changed=true;}
            }
        }
        self.chat_filing.leases.retain(|id,_|self.conversations.contains_key(id));
        self.chat_filing.saved.retain(|id,_|self.conversations.contains_key(id));
        self.chat_filing.snapshot.retain(|id,_|self.conversations.contains_key(id));
        self.chat_filing.dirty.retain(|id,_|self.conversations.contains_key(id));
        let now=Instant::now();
        for(id,c)in &self.conversations{
            let owner=c.owner_project.as_ref();
            if owner.is_none()&&!c.independent{continue;}
            if c.independent&&owner.is_some(){continue;}
            if c.test_only||c.catalog_readonly||c.local_history.is_some()||self.chat_filing.failed.contains(id)||self.chat_filing.inflight.contains_key(id){continue;}
            let marker=stamp(c,cx);
            if self.chat_filing.snapshot.get(id)==Some(&marker){self.chat_filing.dirty.remove(id);continue;}
            let saved=self.chat_filing.saved.get(id);
            // Message history is flushed at each committed turn; only a typing
            // burst is debounced. A queued snapshot never overwrites a newer edit.
            if !self.chat_filing.force_flush&&saved.is_some_and(|row|row.body.messages.len()==marker.count)
                && now.duration_since(*self.chat_filing.dirty.entry(id.clone()).or_insert(now))<Duration::from_millis(300){continue;}
            self.chat_filing.dirty.remove(id);
            // The already loaded record is the immutable in-memory prefix.
            // File writes only submit its new suffix plus editable metadata.
            // Never pretend an edited old message is a legitimate append.
            if saved.is_some_and(|row|!c.messages.starts_with(&row.body.messages)){
                changed=true;self.chat_filing.failed.insert(id.clone());
                self.error=Some(i18n::text("agent.chat.history-changed").into());continue;
            }
            let existing=self.chat_filing.leases.get(id).cloned();
            let cursor=saved.map(|r|(r.revision,r.body.messages.len()));
            let p=owner.map(project);let mut payload=body(c,&marker);let key=id.clone();let library=self.library_root.clone();
            // Drafts remain unmodified in the editor. Persist only a projected
            // copy, never an unregistered raw key while the owner is typing.
            if c.independent{
                let guard=self.manager.result_guard();
                let safe=guard.project_prompt(&payload.draft).and_then(|draft|guard.project_prompt(&payload.title).map(|title|(draft,title)));
                match safe{Ok((draft,title))=>{payload.draft=draft;payload.title=title;},Err(_)=>{if self.chat_filing.force_flush{self.chat_filing.failed.insert(id.clone());}else{self.chat_filing.dirty.insert(id.clone(),now);}continue;}}
            }
            if let Err(e)=self.chat_filing.start(id,marker,None,move||{
                let mut db=ChatCatalog::device()?;
                let lease=match existing{Some(lease)=>lease,None=>Arc::new(db.hold(&key)?)};
                let row=if let Some((rev,count))=cursor{
                    let tail=payload.messages.get(count..).context("Saved conversation cursor changed")?;
                    let receipt=db.append_held(&lease,rev,count,&payload.title,&payload.draft,payload.workspace_policy,tail)?;
                    anyhow::ensure!(receipt.message_count==payload.messages.len(),"Saved conversation cursor differs");
                    ChatRecord{id:receipt.id,revision:receipt.revision,project:receipt.project,readonly:false,body:payload}
                }else if let Some(p)=p.as_ref(){db.insert(&key,p,&payload)?}else{db.insert_independent_in(&key,&payload,&library)?};
                let workspace=if row.is_independent(){Some(db.independent_workspace(&key)?)}else{None};
                Ok((row,Some(lease),workspace))
            }){changed=true;self.chat_filing.failed.insert(id.clone());self.error=Some(format!("{e:#}"));}
        }
        self.chat_filing.force_flush=false;
        changed || was_pending!=self.chat_filing.pending_io()
    }
    pub(super) fn dirty_chat_pending(&self,id:&str)->bool{
        self.chat_filing.inflight.contains_key(id)||self.chat_filing.dirty.contains_key(id)||self.chat_filing.failed.contains(id)
    }
    pub(crate) fn may_close_filed_window(&mut self,window:&mut Window,cx:&mut Context<Self>)->bool{
        if self.config_open{return true;}
        self.chat_filing.force_flush=true;self.update_filing(cx);
        if !self.chat_filing.failed.is_empty(){
            if self.chat_filing.closing_window{return false;}
            self.chat_filing.closing_window=true;
            let confirm=window.prompt(gpui::PromptLevel::Warning,i18n::text("agent.chat.close-unsaved"),None,
                &[gpui::PromptButton::cancel(i18n::compact("agent.cancel")),gpui::PromptButton::new(i18n::compact("agent.close-chat"))],cx);
            let handle=window.window_handle();
            cx.spawn(async move|weak,cx|{let discard=confirm.await==Ok(1);
                let _=weak.update(cx,|this,cx|{this.chat_filing.closing_window=false;cx.notify();});
                if discard{let _=handle.update(cx,|_,window,_|window.remove_window());}
            }).detach();return false;
        }
        if self.chat_filing.inflight.is_empty()&&self.chat_filing.dirty.is_empty(){return true;}
        if self.chat_filing.closing_window{return false;}
        self.chat_filing.closing_window=true;
        let handle=window.window_handle();let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(35)).await;
            let Ok((ready,failed))=weak.update(cx,|this,cx|{
                this.chat_filing.force_flush=true;this.update_filing(cx);
                let done=this.chat_filing.inflight.is_empty()&&this.chat_filing.dirty.is_empty();
                let failed=!this.chat_filing.failed.is_empty();
                if done||failed{this.chat_filing.closing_window=false;}cx.notify();(done,failed)
            })else{break;};
            if failed{break;}
            if ready {let _=handle.update(cx,|_,window,_|window.remove_window());break;}
        }).detach();false
    }
    pub(super) fn move_chat_to_project(&mut self,id:&str,target:project_review::ProjectBinding)->Result<()>{
        use litshop_plugins::acp_queue::QueueEntryState as Q;
        anyhow::ensure!(self.conversation_navigation_enabled()&&!self.closing_conversations.contains(id)&&self.project_ui.contains_sidebar_project(&target),i18n::text("study.stale"));
        let c=self.conversations.get(id).context(i18n::text("study.not-found"))?;
        anyhow::ensure!(!c.independent,i18n::text("agent.independent.move-workspace"));
        let queued=self.manager.queue_status(id).is_some_and(|q|q.entries.iter().any(|e|matches!(e.state,Q::Pending|Q::Retained|Q::Dispatching{..}|Q::Uncertain{..})));
        anyhow::ensure!(!c.busy&&!c.connected&&!queued&&!c.prompt_draft.busy&&c.xml_worker.is_none()&&c.turn.is_none()&&!self.chat_filing.frozen(id)&&!self.chat_filing.dirty.contains_key(id)&&!self.chat_filing.inflight.contains_key(id),i18n::text("agent.chat.move-idle"));
        let current=self.chat_filing.saved.get(id).cloned();
        anyhow::ensure!(current.is_some()||c.local_history.is_some(),i18n::text("study.busy"));
        let marker=current.as_ref().map(|r|Stamp::from_body(&r.body)).unwrap_or_default();
        let payload=current.as_ref().map(|r|r.body.clone()).unwrap_or_else(||body(c,&marker));
        let readonly=c.catalog_readonly||c.local_history.is_some()||c.profile_id.is_some()||!c.messages.is_empty();
        let existing=self.chat_filing.leases.get(id).cloned();let to=project(&target);let library=self.library_root.clone();let key=id.to_owned();
        self.chat_filing.start(id,marker,Some(target),move||{
            let store=StudyProject::open(&to.root,&library)?;
            let snapshot=store.snapshot()?;
            anyhow::ensure!(snapshot.id==to.id&&snapshot.generation==to.generation,i18n::text("study.stale"));
            let mut db=ChatCatalog::device()?;
            let lease=match existing{Some(lease)=>lease,None=>Arc::new(db.hold(&key)?)};
            let prior=if let Some(record)=current{record}else{
                // Only a local read-only import may reach this path. A failed
                // second step leaves an intact unowned record, never a live grant.
                match db.get(&key)? {Some(r) if r.readonly&&r.project.is_none()&&r.body==payload=>r,Some(_)=>anyhow::bail!(i18n::text("study.stale")),None=>db.import_legacy(&key,&payload)?}
            };
            let row=db.associate_held(&lease,prior.revision,prior.project.as_ref(),&to,readonly,&payload)?;
            Ok((row,Some(lease),None))
        })
    }
    pub(super) fn open_catalog_chat(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let owner=self.project_ui.current_binding().context(i18n::text("study.choose"))?;
        if self.conversations.contains_key(id){self.select_conversation(id);self.leave_project_view();return Ok(());}
        anyhow::ensure!(self.conversations.len()<MAX_CONVERSATIONS,i18n::text("agent.limit"));
        let row=self.chat_filing.rows.iter().find(|r|r.id==id&&r.project.as_ref().is_some_and(|p|bound(p,&owner))).cloned().context(i18n::text("study.stale"))?;
        let mut c=Conversation::new(id.to_owned(),"",window,cx);
        let p=row.project.as_ref().context(i18n::text("study.stale"))?;
        c.owner_project=Some(project_review::ProjectBinding{generation:p.generation,..owner});
        c.messages=row.body.messages.clone();c.workspace_policy=row.body.workspace_policy.unwrap_or_else(litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy);c.catalog_readonly=row.readonly||!c.messages.is_empty();
        c.composer.update(cx,|s,cx|s.set_value(row.body.draft.clone(),window,cx));
        let marker=Stamp::from_body(&row.body);
        if !c.catalog_readonly {
            let key=id.to_owned();let rev=row.revision;
            self.chat_filing.start(id,marker.clone(),None,move||{
                let db=ChatCatalog::device()?;let lease=Arc::new(db.hold(&key)?);
                let latest=db.get(&key)?.filter(|r|r.revision==rev).context(i18n::text("study.stale"))?;
                Ok((latest,Some(lease),None))
            })?;
        }
        self.chat_filing.snapshot.insert(id.to_owned(),marker);
        self.chat_filing.saved.insert(id.to_owned(),row);self.conversations.insert(id.to_owned(),c);
        self.select_conversation(id);self.leave_project_view();Ok(())
    }
    pub(super) fn open_independent_chat(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        if self.conversations.contains_key(id){self.select_conversation(id);self.leave_project_view();return Ok(());}
        anyhow::ensure!(self.conversations.len()<MAX_CONVERSATIONS,i18n::text("agent.limit"));
        let row=self.chat_filing.independent_rows.iter().find(|r|r.id==id&&r.is_independent()).cloned().context(i18n::text("study.stale"))?;
        let mut c=Conversation::new(id.to_owned(),"",window,cx);c.independent=true;c.messages=row.body.messages.clone();
        c.workspace_policy=row.body.workspace_policy.unwrap_or_else(litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy);
        c.composer.update(cx,|s,cx|s.set_value(row.body.draft.clone(),window,cx));
        let key=id.to_owned();let rev=row.revision;let marker=Stamp::from_body(&row.body);
        self.chat_filing.start(id,marker.clone(),None,move||{
            let db=ChatCatalog::device()?;let lease=Arc::new(db.hold(&key)?);
            let latest=db.get(&key)?.filter(|r|r.revision==rev&&r.is_independent()).context(i18n::text("study.stale"))?;
            let workspace=db.independent_workspace(&key)?;
            Ok((latest,Some(lease),Some(workspace)))
        })?;
        self.chat_filing.snapshot.insert(id.to_owned(),marker);self.chat_filing.saved.insert(id.to_owned(),row);
        self.conversations.insert(id.to_owned(),c);self.select_conversation(id);self.leave_project_view();Ok(())
    }
    pub(super) fn render_independent_history(&self,cx:&mut Context<Self>)->Div{
        let mut rows=div().w_full().min_w_0().flex().flex_col();
        for row in self.chat_filing.independent_rows.iter().filter(|r|r.is_independent()&&!self.conversations.contains_key(&r.id)){
            let id=row.id.clone();let label=approval_visible(&row.body.title);
            rows=rows.child(div().id(SharedString::from(format!("independent-chat-{id}"))).tab_index(0).h(px(26.)).flex().items_center().gap_1().px_1().min_w_0().rounded_sm().cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))
                .child(ds::icon("chat",ds::MUTED,14.)).child(div().min_w_0().truncate().text_sm().child(label))
                .on_click(cx.listener(move|this,_,window,cx|{if this.conversation_navigation_enabled(){let r=this.open_independent_chat(&id,window,cx);this.report(r,cx);}})));
        }
        rows
    }
    pub(super) fn render_stored_chat_rows(&self,root:&Path,id:&str,cx:&mut Context<Self>)->Div{
        let matches=|r:&&ChatRecord|r.project.as_ref().is_some_and(|p|p.root==root&&p.id==id)&&!self.conversations.contains_key(&r.id);
        let count=self.chat_filing.rows.iter().filter(matches).count();
        let page=self.chat_filing.page.min(count.saturating_sub(1)/16);
        let mut rows=div().w_full().min_w_0().flex().flex_col();
        for record in self.chat_filing.rows.iter().filter(matches).skip(page*16).take(16){
            let key=record.id.clone();let label=approval_visible(&record.body.title);
            rows=rows.child(div().id(SharedString::from(format!("archived-chat-{key}"))).tab_index(0).h(px(26.)).flex().items_center().gap_1().px_1().min_w_0().rounded_sm().cursor_pointer()
                .hover(|s|s.bg(rgb(ds::HOVER))).child(ds::icon("chat",ds::MUTED,14.)).child(div().min_w_0().truncate().text_sm().child(label))
                .on_click(cx.listener(move|this,_,window,cx|{let r=this.open_catalog_chat(&key,window,cx);this.report(r,cx);})));
        }
        if count>16{rows=rows.child(div().flex().items_center()
            .children((page>0).then(||ds::chat_action("chat-archive-prev","chevron-left",i18n::action("agent.history-view"),true).on_click(cx.listener(move|this,_,_,cx|{this.chat_filing.page=page-1;cx.notify();}))))
            .children(((page+1)*16<count).then(||ds::chat_action("chat-archive-next","chevron-right",i18n::action("agent.history-view"),true).on_click(cx.listener(move|this,_,_,cx|{this.chat_filing.page=page+1;cx.notify();})))));}
        rows
    }
    pub(super) fn held_chat_presence(&self,id:&str)->Option<Arc<ChatPresence>>{self.chat_filing.leases.get(id).cloned()}
    pub(super) fn writable_chat(&self,c:&Conversation)->bool{
        !c.catalog_readonly&&c.local_history.is_none()&&(!c.independent||c.independent_workspace.is_some())&&self.chat_filing.leases.contains_key(&c.id)&&!self.chat_filing.frozen(&c.id)
    }
}
