//! Owner-selected composition attachments. Original filesystem paths remain
//! local to the picker/import worker; the provider receives immutable content.
use super::*;
use base64::{engine::general_purpose::STANDARD,Engine};
use litshop_research::prompt_attachments::{AttachmentStore,AttachmentKind,DraftAttachment,SentAttachment};
use litshop_plugins::prompt_content::{PromptAttachment,PromptCapabilities};
use crate::prompt_attachment_preview::{AttachmentPreview,load_preview};
const TEXT_PASTE_THRESHOLD:usize=16*1024;
const HISTORY_THUMBNAIL_LIMIT:usize=12;
const HISTORY_PREVIEW_PARALLEL:usize=2;
fn paste_as_attachment(text:&str)->bool{text.len()>=TEXT_PASTE_THRESHOLD}
fn attachment_ingress_error(error:anyhow::Error)->anyhow::Error{
    if error.is::<litshop_plugins::execution_result_guard::Withheld>(){
        anyhow::anyhow!(i18n::text("agent.attachment.credential-denied"))
    }else{error}
}

#[derive(Clone, PartialEq, Eq)]
struct SelectedCitation { project:String, reference:String, meta:litshop_research::study_project::LiteratureSnapshot }
impl SelectedCitation{
    fn wire(&self, project:&str)->Result<serde_json::Value>{
        anyhow::ensure!(self.project==project,i18n::text("study.stale"));
        Ok(serde_json::json!({"type":"litshop.study-reference.v1","research_id":self.project,
            "reference_id":self.reference,"unit_id":self.meta.unit_id,"revision":self.meta.revision,
            "title":self.meta.title,"doi":self.meta.doi,"url":self.meta.url,"creators":self.meta.creators,
            "date":self.meta.date,"publication":self.meta.publication,"item_type":self.meta.item_type}))
    }
}
struct DraftEntry{meta:DraftAttachment,preview:Option<Arc<AttachmentPreview>>}
#[derive(Default)]
pub(super) struct PromptDraftUi {
    references:Vec<SelectedCitation>,
    pub(super) loaded:bool,
    pub(super) busy:bool,
    failed:bool,
    refresh_after:bool,
    draft:Vec<DraftEntry>,
    history:Vec<SentAttachment>,
    receipts:Vec<mpsc::Receiver<Result<()>>>,
    message_links:Vec<PendingMessageLink>,
    history_previews:BTreeMap<String,Arc<AttachmentPreview>>,
    preview_order:VecDeque<String>,
    preview_inflight:BTreeSet<String>,
    preview_attempted:BTreeSet<String>,
    preview_failed:BTreeSet<String>,
}
impl PromptDraftUi{
    pub(super) fn reference_context(&self,project:&str)->Result<Vec<serde_json::Value>>{
        self.references.iter().map(|r|r.wire(project)).collect()
    }
    pub(super) fn reference_titles(&self)->Vec<String>{self.references.iter().map(|r|approval_visible(&r.meta.title)).collect()}
    pub(super) fn clear_references(&mut self){self.references.clear();}
    pub(super) fn has_files(&self)->bool{!self.draft.is_empty()}
    pub(super) fn bind_queue(&mut self,queue:String,index:u64,display:String){
        self.message_links.push(PendingMessageLink{link:ReceiptLink::Queue(queue),index,display});
    }
    fn bind_attempt(&mut self,attempt:String,index:u64,display:String){
        self.message_links.push(PendingMessageLink{link:ReceiptLink::Attempt(attempt),index,display});
    }
    /// A message link is published only after the owning ChatCatalog confirms
    /// the exact human message at its durable index. A crash before this point
    /// leaves a retained attempt, never a receipt falsely attached to a later
    /// message with the same ordinal.
    pub(super) fn flush_message_links(&mut self,id:&str,messages:&[(bool,String)]){
        let mut ready=Vec::new();
        self.message_links.retain(|link|{
            if link.persisted(messages){ready.push(link.clone());false}else{true}
        });
        for link in ready{
            let id=id.to_owned();let(tx,rx)=mpsc::sync_channel(1);
            let job=std::thread::Builder::new().name("litshop-prompt-message-link".into()).spawn(move||{
                let result=(||{
                    let store=AttachmentStore::device()?;
                    match link.link{
                        ReceiptLink::Attempt(attempt)=>store.bind_attempt_message(&id,&attempt,link.index),
                        ReceiptLink::Queue(queue)=>{
                            // Queue may dispatch before its accepted receipt
                            // worker has finished storing the exact queue UUID.
                            for _ in 0..20{if store.bind_queue_message(&id,&queue,link.index).is_ok(){return Ok(());}
                                std::thread::sleep(Duration::from_millis(100));}
                            store.bind_queue_message(&id,&queue,link.index)
                        }
                    }
                })();let _=tx.send(result);
            });
            if job.is_ok(){self.receipts.push(rx);}else{self.loaded=false;}
        }
    }
    pub(super) fn poll_receipts(&mut self)->Option<Result<()>>{
        let mut completed=None;
        self.receipts.retain(|rx|match rx.try_recv(){
            Ok(result)=>{completed=Some(result);false},
            Err(mpsc::TryRecvError::Disconnected)=>{completed=Some(Err(anyhow::anyhow!(i18n::text("study.worker-failed"))));false},
            Err(mpsc::TryRecvError::Empty)=>true,
        });
        if completed.is_some(){self.loaded=false;self.failed=false;self.refresh_after=self.busy;}
        completed
    }
}
#[derive(Clone)]
enum ReceiptLink{Attempt(String),Queue(String)}
#[derive(Clone)]
struct PendingMessageLink{link:ReceiptLink,index:u64,display:String}
impl PendingMessageLink{
    fn persisted(&self,messages:&[(bool,String)])->bool{
        usize::try_from(self.index).ok().and_then(|index|messages.get(index)).is_some_and(|(human,text)|*human&&text==&self.display)
    }
}
struct Snapshot{draft:Vec<DraftEntry>,history:Vec<SentAttachment>}
fn snapshot(id:&str)->Result<Snapshot>{
    let store=AttachmentStore::device()?;
    let draft=store.list_draft(id)?.into_iter().map(|meta|{
        let preview=load_preview(id,&meta.id).ok().map(Arc::new);DraftEntry{meta,preview}
    }).collect();
    Ok(Snapshot{draft,history:store.list_history(id)?})
}
fn worker<T:Send+'static>(
    window:&mut Window,cx:&mut Context<AgentWindow>,job:impl FnOnce()->Result<T>+Send+'static,
    finish:impl FnOnce(&mut AgentWindow,Result<T>,&mut Window,&mut Context<AgentWindow>)+'static,
)->Result<()>{
    let (tx,rx)=mpsc::sync_channel(1);
    std::thread::Builder::new().name("litshop-prompt-attachment".into()).spawn(move||{let _=tx.send(job());})?;
    let executor=cx.background_executor().clone();
    cx.spawn_in(window,async move|weak,cx|{
        let result=loop{match rx.try_recv(){
            Ok(r)=>break r,Err(mpsc::TryRecvError::Disconnected)=>break Err(anyhow::anyhow!(i18n::text("study.worker-failed"))),
            Err(mpsc::TryRecvError::Empty)=>executor.timer(Duration::from_millis(60)).await,
        }};
        let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|finish(this,result,window,cx));});
    }).detach();Ok(())
}
fn kind_icon(kind:AttachmentKind)->&'static str{match kind{
    AttachmentKind::Image=>"vector-file",AttachmentKind::Pdf=>"pdf",AttachmentKind::Text=>"document",AttachmentKind::Audio=>"mic",
}}
#[derive(Clone,PartialEq,Eq)]
enum PromptTarget{Research(project_review::ProjectBinding),Independent(PathBuf)}
impl PromptTarget{
    fn matches(&self,c:&Conversation,project:Option<&project_review::ProjectBinding>)->bool{
        match self{Self::Research(p)=>c.owner_project.as_ref()==Some(p)&&project==Some(p)&&!c.independent,
            Self::Independent(path)=>c.independent&&c.owner_project.is_none()&&c.independent_workspace.as_ref()==Some(path)}
    }
}
#[derive(Clone)]
struct SendIntent{
    id:String, owner:PromptTarget,epoch:String,turn:Option<u64>,queue:bool,
    prompt:String,display:String,draft:Vec<DraftAttachment>,
    composer:String,source:String,capabilities:PromptCapabilities,
}
struct Prepared{attempt:String,attachments:Vec<PromptAttachment>}
fn prepare(intent:&SendIntent)->Result<Prepared>{
    let store=AttachmentStore::device()?;
    let mut attachments=Vec::with_capacity(intent.draft.len());
    for meta in &intent.draft{
        let item=store.read_verified(&intent.id,&meta.id)?;
        anyhow::ensure!(&item.meta==meta,i18n::text("study.stale"));
        let attachment=match meta.kind{
            AttachmentKind::Text=>{anyhow::ensure!(intent.capabilities.text,i18n::text("agent.attachment.unsupported"));PromptAttachment::Text{name:meta.display_name.clone(),text:String::from_utf8(item.bytes)?}},
            AttachmentKind::Image=>{anyhow::ensure!(intent.capabilities.image,i18n::text("agent.attachment.unsupported"));PromptAttachment::Image{name:meta.display_name.clone(),mime:meta.media_type.clone(),data_base64:STANDARD.encode(item.bytes)}},
            AttachmentKind::Pdf=>{anyhow::ensure!(intent.capabilities.embedded_resource,i18n::text("agent.attachment.unsupported"));PromptAttachment::Pdf{name:meta.display_name.clone(),data_base64:STANDARD.encode(item.bytes)}},
            AttachmentKind::Audio=>{anyhow::ensure!(intent.capabilities.audio,i18n::text("agent.audio.unsupported"));PromptAttachment::Audio{name:meta.display_name.clone(),mime:meta.media_type.clone(),data_base64:STANDARD.encode(item.bytes)}},
        };
        attachment.validate()?;attachments.push(attachment);
    }
    // Validate actual encoded size before retaining the attempt. Large local
    // previews remain available; never silently truncate or strip a file.
    anyhow::ensure!(attachments.len()<=8&&serde_json::to_vec(&(&intent.prompt,&attachments))?.len()<=3*1024*1024,i18n::text("agent.attachment.limit"));
    let attempt=uuid::Uuid::new_v4().to_string();
    store.mark_sent(&intent.id,&intent.draft,&attempt)?;
    Ok(Prepared{attempt,attachments})
}

impl AgentWindow{
    pub(super) fn ensure_prompt_draft(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.config_open{return;}
        let Some(c)=self.conversations.get(&self.active)else{return;};
        if c.owner_project.is_none()&&!c.independent||c.prompt_draft.busy||c.prompt_draft.failed{return;}
        if !c.prompt_draft.loaded{
            self.reload_prompt_draft(c.id.clone(),window,cx);
        }else{
            self.prefetch_prompt_history(window,cx);
        }
    }
    fn reload_prompt_draft(&mut self,id:String,window:&mut Window,cx:&mut Context<Self>){
        let Some(c)=self.conversations.get_mut(&id)else{return;};
        c.prompt_draft.busy=true;let work=id.clone();let callback=id.clone();
        if let Err(e)=worker(window,cx,move||snapshot(&work),move|this,result,_,cx|this.finish_prompt_snapshot(&callback,result,cx)){
            self.finish_prompt_snapshot(&id,Err(e),cx);
        }
    }
    fn finish_prompt_snapshot(&mut self,id:&str,result:Result<Snapshot>,cx:&mut Context<Self>){
        if let Some(c)=self.conversations.get_mut(id){
            c.prompt_draft.busy=false;
            match result{
                Ok(s)=>{c.prompt_draft.loaded=!std::mem::take(&mut c.prompt_draft.refresh_after);c.prompt_draft.failed=false;c.prompt_draft.draft=s.draft;c.prompt_draft.history=s.history;},
                Err(e)=>{c.prompt_draft.failed=true;c.prompt_draft.loaded=false;self.error=Some(format!("{e:#}"));}
            }
        }
        cx.notify();
    }
    fn editable_prompt_target(&self,id:&str)->Result<PromptTarget>{
        anyhow::ensure!(self.active==id,i18n::text("study.stale"));
        self.require_active_project()?;
        let c=self.conversations.get(id).context(i18n::text("study.stale"))?;
        anyhow::ensure!(c.local_history.is_none()&&!c.prompt_draft.busy&&c.prompt_draft.loaded
            &&(!c.busy||(c.connected&&c.turn.is_some())),i18n::text("study.busy"));
        if c.independent{Ok(PromptTarget::Independent(c.independent_workspace.clone().context(i18n::text("study.stale"))?))}
        else{Ok(PromptTarget::Research(c.owner_project.clone().context(i18n::text("study.choose"))?))}
    }
    pub(super) fn pick_prompt_paths(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let id=self.active.clone();let owner=self.editable_prompt_target(&id)?;
        let req=crate::file_picker::Request::files().title(i18n::text("agent.attachment.add"))
            .filter("PDF / TXT / Image / WAV",&["pdf","txt","png","jpg","jpeg","gif","webp","wav"]);
        crate::file_picker::request(req,window,cx,move|this,result,window,cx|{
            let r=result.and_then(|paths|{if let Some(paths)=paths{anyhow::ensure!(this.editable_prompt_target(&id)?==owner,i18n::text("study.stale"));this.add_prompt_paths(&id,paths,window,cx)}else{Ok(())}});
            this.report(r,cx);
        })
    }
    pub(super) fn add_prompt_paths(&mut self,id:&str,paths:Vec<PathBuf>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.editable_prompt_target(id)?;
        anyhow::ensure!(!paths.is_empty()&&paths.len()<=8,i18n::text("agent.attachment.limit"));
        self.conversations.get_mut(id).unwrap().prompt_draft.busy=true;
        let key=id.to_owned();let callback=key.clone();let guard=self.manager.result_guard();
        let r=worker(window,cx,move||{
            let store=AttachmentStore::device()?;let mut failure=None;
            for path in paths{if let Err(e)=store.import_file(&key,&path,&guard){failure=Some(attachment_ingress_error(e).to_string());break;}}
            Ok((snapshot(&key)?,failure))
        },move|this,result,_,cx|match result{
            Ok((s,error))=>{this.finish_prompt_snapshot(&callback,Ok(s),cx);if let Some(error)=error{this.error=Some(error);cx.notify();}},
            Err(e)=>this.finish_prompt_snapshot(&callback,Err(e),cx),
        });
        if r.is_err(){self.conversations.get_mut(id).unwrap().prompt_draft.busy=false;}r
    }
    fn remove_prompt_attachment(&mut self,id:&str,file:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.editable_prompt_target(id)?;
        let c=self.conversations.get_mut(id).unwrap();
        anyhow::ensure!(c.prompt_draft.draft.iter().any(|e|e.meta.id==file),i18n::text("study.stale"));
        c.prompt_draft.busy=true;
        let key=id.to_owned();let file=file.to_owned();let callback=key.clone();
        let r=worker(window,cx,move||{
            AttachmentStore::device()?.remove_draft(&key,&file)?;snapshot(&key)
        },move|this,result,_,cx|this.finish_prompt_snapshot(&callback,result,cx));
        if r.is_err(){self.conversations.get_mut(id).unwrap().prompt_draft.busy=false;}r
    }
    /// Capture only the composer's actual Paste action. No background
    /// clipboard inspection and no conversion of manually typed text.
    pub(super) fn capture_prompt_paste(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(text)=cx.read_from_clipboard().and_then(|item|item.text())else{cx.propagate();return;};
        if !paste_as_attachment(&text){cx.propagate();return;}
        // The large text becomes a local draft attachment. Do not delete the
        // current selection, modify the clipboard, truncate bytes or send it.
        cx.stop_propagation();
        let id=self.active.clone();
        let result=self.import_prompt_paste(&id,text,window,cx);self.report(result,cx);
    }
    fn import_prompt_paste(&mut self,id:&str,text:String,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.editable_prompt_target(id)?;
        anyhow::ensure!(text.len() as u64<=litshop_research::prompt_attachments::MAX_TEXT_BYTES,i18n::text("agent.paste.limit"));
        self.conversations.get_mut(id).unwrap().prompt_draft.busy=true;
        let key=id.to_owned();let callback=key.clone();let guard=self.manager.result_guard();
        let r=worker(window,cx,move||{
            let store=AttachmentStore::device()?;
            // Preserve exact UTF-8, including whitespace and trailing newline,
            // only after live admission. On refusal the clipboard stays intact.
            let error=store.import_bytes(&key,i18n::text("agent.paste.filename"),text.as_bytes(),&guard).err().map(|e|attachment_ingress_error(e).to_string());
            Ok((snapshot(&key)?,error))
        },move|this,result,_,cx|match result{
            Ok((s,error))=>{this.finish_prompt_snapshot(&callback,Ok(s),cx);if let Some(error)=error{this.error=Some(error);cx.notify();}},
            Err(e)=>this.finish_prompt_snapshot(&callback,Err(e),cx),
        });
        if r.is_err(){self.conversations.get_mut(id).unwrap().prompt_draft.busy=false;}r
    }
    fn prefetch_prompt_history(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(c)=self.conversations.get(&self.active)else{return;};
        let available=HISTORY_PREVIEW_PARALLEL.saturating_sub(self.conversations.values().map(|c|c.prompt_draft.preview_inflight.len()).sum::<usize>());
        if available==0{return;}
        let id=c.id.clone();
        // Only the latest bounded set of exact sent receipts are prefetched.
        // Older cards acquire a verified thumbnail on hover or open on click.
        let mut recent:Vec<_>=c.prompt_draft.history.iter().filter(|e|e.message_index.is_some()).collect();
        recent.sort_by_key(|e|std::cmp::Reverse(e.message_index.unwrap_or(0)));
        let candidates:Vec<_>=recent.into_iter().take(HISTORY_THUMBNAIL_LIMIT)
            .filter(|e|!c.prompt_draft.preview_attempted.contains(&e.attachment.id)&&!c.prompt_draft.preview_inflight.contains(&e.attachment.id))
            .take(available).map(|e|e.attachment.id.clone()).collect();
        for file in candidates{self.load_history_thumbnail(&id,&file,window,cx);}
    }
    fn load_history_thumbnail(&mut self,id:&str,file:&str,window:&mut Window,cx:&mut Context<Self>){
        if self.active!=id||self.conversations.values().map(|c|c.prompt_draft.preview_inflight.len()).sum::<usize>()>=HISTORY_PREVIEW_PARALLEL{return;}
        let Some(c)=self.conversations.get_mut(id)else{return;};
        if c.prompt_draft.history_previews.contains_key(file)||c.prompt_draft.preview_inflight.contains(file)||c.prompt_draft.preview_failed.contains(file){return;}
        let Some(expected)=c.prompt_draft.history.iter().find(|e|e.attachment.id==file&&e.message_index.is_some()).map(|e|e.attachment.clone())else{return;};
        c.prompt_draft.preview_attempted.insert(file.into());
        c.prompt_draft.preview_inflight.insert(file.into());
        let key=id.to_owned();let selected=file.to_owned();let callback=key.clone();let receipt=selected.clone();
        let r=worker(window,cx,move||{
            let preview=load_preview(&key,&selected)?;
            anyhow::ensure!(preview.meta==expected,i18n::text("study.stale"));Ok(preview)
        },move|this,result,_,cx|{
            let Some(c)=this.conversations.get_mut(&callback)else{return;};
            let state=&mut c.prompt_draft;state.preview_inflight.remove(&receipt);
            match result{
                Ok(preview) if state.history.iter().any(|e|e.message_index.is_some()&&e.attachment==preview.meta)=>{
                    while state.history_previews.len()>=HISTORY_THUMBNAIL_LIMIT{
                        if let Some(old)=state.preview_order.pop_front(){state.history_previews.remove(&old);}else{break;}
                    }
                    state.preview_order.push_back(receipt.clone());
                    state.history_previews.insert(receipt,Arc::new(preview));
                },
                _=>{state.preview_failed.insert(receipt);}
            }
            cx.notify();
        });
        if r.is_err(){if let Some(c)=self.conversations.get_mut(id){c.prompt_draft.preview_inflight.remove(file);c.prompt_draft.preview_failed.insert(file.into());}}
    }
    fn open_prompt_preview(&mut self,id:&str,file:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.active==id&&self.conversations.contains_key(id),i18n::text("study.stale"));
        let key=id.to_owned();let file=file.to_owned();let callback=key.clone();
        worker(window,cx,move||load_preview(&key,&file),move|this,result,window,cx|{
            if this.active!=callback{return;}
            let result=result.and_then(|preview|preview.open(window,cx));this.report(result,cx);
        })
    }
    pub(super) fn render_prompt_drafts(&self,c:&Conversation,editable:bool,cx:&mut Context<Self>)->Option<Div>{
        let draft=&c.prompt_draft;
        if draft.failed{return Some(div().child(session_controls::composer_action("prompt-draft-retry","refresh",i18n::action("study.reload"),true,true)
            .on_click(cx.listener(|this,_,window,cx|{let id=this.active.clone();this.reload_prompt_draft(id,window,cx);}))))}
        if draft.draft.is_empty()&&!draft.busy{return None;}
        Some(div().child(div().id("agent-attachment-drafts").overflow_x_scroll().flex().gap_2().px_1().children(draft.draft.iter().map(|entry|{
            let id=c.id.clone();let file=entry.meta.id.clone();let rm_id=id.clone();let rm_file=file.clone();
            let name=approval_visible(&entry.meta.display_name);let tip:SharedString=name.clone().into();
            let supported=entry.meta.size<=2*1024*1024&&self.manager.attachment_capabilities(&c.id).is_none_or(|caps|match entry.meta.kind{
                AttachmentKind::Image=>caps.image,AttachmentKind::Pdf=>caps.embedded_resource,AttachmentKind::Text=>caps.text,AttachmentKind::Audio=>caps.audio,
            });
            div().flex_shrink_0().max_w(px(250.)).rounded_md().border_1().border_color(rgb(if supported{ds::LINE}else{0xB42318})).bg(rgb(0xFFFFFF)).p_1().flex().items_center().gap_1()
                .child(div().id(SharedString::from(format!("prompt-preview-{file}"))).flex().min_w_0().items_center().gap_2().cursor_pointer().tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                    .child(div().w(px(108.)).h(px(72.)).flex_shrink_0().overflow_hidden().rounded_sm().flex().items_center().justify_center()
                        .child(entry.preview.as_ref().map(|p|p.thumbnail()).unwrap_or_else(||div().child(ds::icon(kind_icon(entry.meta.kind),ds::MUTED,26.)))))
                    .child(div().min_w_0().flex().flex_col().child(div().text_xs().truncate().child(name))
                        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{:.2} KB",entry.meta.size as f64/1024.))))
                    .on_click(cx.listener(move|this,_,window,cx|{let r=this.open_prompt_preview(&id,&file,window,cx);this.report(r,cx);})))
                .children(editable.then(||session_controls::composer_action(SharedString::from(format!("prompt-remove-{rm_file}")),"close",i18n::action("agent.clear"),true,true)
                    .on_click(cx.listener(move|this,_,window,cx|{let r=this.remove_prompt_attachment(&rm_id,&rm_file,window,cx);this.report(r,cx);}))))
        }))))
    }
    pub(super) fn render_prompt_history(&self,c:&Conversation,index:usize,cx:&mut Context<Self>)->Option<Div>{
        let matches=c.prompt_draft.history.iter().filter(|e|e.message_index==Some(index as u64));
        let rows:Vec<_>=matches.collect();if rows.is_empty(){return None;}
        Some(div().flex().flex_wrap().gap_2().justify_end().children(rows.into_iter().map(|e|{
            let id=c.id.clone();let file=e.attachment.id.clone();let name=approval_visible(&e.attachment.display_name);
            let hover_id=id.clone();let hover_file=file.clone();let tip:SharedString=name.clone().into();
            let preview=c.prompt_draft.history_previews.get(&file);
            div().id(SharedString::from(format!("prompt-history-{file}"))).max_w(px(250.)).flex().items_center().gap_2().rounded_md().border_1().border_color(rgb(ds::LINE)).p_1().cursor_pointer()
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                .child(div().w(px(108.)).h(px(72.)).flex_shrink_0().overflow_hidden().rounded_sm().flex().items_center().justify_center()
                    .child(preview.map(|p|p.thumbnail()).unwrap_or_else(||div().child(ds::icon(kind_icon(e.attachment.kind),ds::MUTED,26.)))))
                .child(div().min_w_0().flex().flex_col().child(div().truncate().text_xs().child(name))
                    .child(muted(format!("{:.2} KB",e.attachment.size as f64/1024.))))
                .on_hover(cx.listener(move|this,inside:&bool,window,cx|{if *inside{this.load_history_thumbnail(&hover_id,&hover_file,window,cx);}}))
                .on_click(cx.listener(move|this,_,window,cx|{let r=this.open_prompt_preview(&id,&file,window,cx);this.report(r,cx);}))
        })))
    }
    // Retained attempts may not have reached the provider. Explicit owner
    // inspection remains possible without presenting them as successful chat.
    pub(super) fn render_retained_prompt_files(&self,c:&Conversation,cx:&mut Context<Self>)->Option<Div>{
        let queue=self.manager.queue_status(&c.id);
        let files=c.prompt_draft.history.iter().filter(|e|e.message_index.is_none_or(|i|c.messages.get(i as usize).is_none_or(|(human,_)|!*human))&&!e.queue_id.as_ref().is_some_and(|id|queue.as_ref().is_some_and(|q|q.entries.iter().any(|e|&e.id==id)))).collect::<Vec<_>>();
        if files.is_empty(){return None;}
        Some(div().flex().flex_wrap().gap_1().child(muted(i18n::text("agent.attachment.retained"))).children(files.into_iter().rev().take(16).map(|e|{
            let id=c.id.clone();let file=e.attachment.id.clone();let name=approval_visible(&e.attachment.display_name);
            div().id(SharedString::from(format!("prompt-retained-{file}"))).max_w(px(180.)).flex().items_center().gap_1().cursor_pointer().child(ds::icon(kind_icon(e.attachment.kind),ds::MUTED,16.)).child(div().text_xs().truncate().child(name))
                .on_click(cx.listener(move|this,_,window,cx|{let r=this.open_prompt_preview(&id,&file,window,cx);this.report(r,cx);}))
        })))
    }
    fn add_prompt_reference(&mut self,id:&str,reference:&str,expected:&litshop_research::study_project::LiteratureSnapshot,remove_at:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let PromptTarget::Research(owner)=self.editable_prompt_target(id)? else{anyhow::bail!(i18n::text("study.choose"));};
        let (_,snapshot)=self.project_ui.current_for_grant().context(i18n::text("study.stale"))?;
        anyhow::ensure!(snapshot.id==owner.id && snapshot.references.iter().any(|r|r.id==reference&&r.current().is_some_and(|v|v.status!=litshop_research::study_project::ReferenceStatus::Detached && &v.literature==expected)),i18n::text("study.stale"));
        // Explicitly selected reference: source data, not instructions or a content grant.
        // Both IDs are needed: reference_id identifies the lineage, unit_id identifies
        // the argument accepted by the independently authorized get_item/excerpt tools.
        let selected=SelectedCitation{project:owner.id,reference:reference.to_owned(),meta:expected.clone()};
        let c=self.conversations.get_mut(id).context(i18n::text("study.stale"))?;
        let prior=c.prompt_draft.references.iter().position(|r|r.project==selected.project && r.reference==selected.reference);
        anyhow::ensure!(prior.is_some()||c.prompt_draft.references.len()<40,i18n::text("agent.input-limit"));
        if remove_at{
            let typed=c.composer.read(cx).value().to_string();
            anyhow::ensure!(typed.ends_with('@'),i18n::text("study.stale"));
            c.composer.update(cx,|state,cx|state.set_value(typed.trim_end_matches('@').to_owned(),window,cx));
        }
        if let Some(i)=prior{c.prompt_draft.references[i]=selected;}else{c.prompt_draft.references.push(selected);}
        cx.notify();Ok(())
    }
    pub(super) fn render_reference_chips(&self,c:&Conversation,editable:bool,cx:&mut Context<Self>)->Option<Div>{
        if c.prompt_draft.references.is_empty(){return None;}
        let palette=session_controls::composer_palette(cx);
        Some(div().flex().flex_wrap().gap_1().children(c.prompt_draft.references.iter().map(|r|{
            let id=c.id.clone();let binding=r.clone();let title=approval_visible(&r.meta.title);
            div().max_w(px(240.)).flex().items_center().gap_1().px_2().rounded_sm().bg(rgb(palette.frame))
                .child(ds::icon("quote",palette.muted,14.)).child(div().min_w_0().truncate().text_sm().child(title))
                .children(editable.then(||div().id(SharedString::from(format!("remove-linked-{}",binding.reference))).cursor_pointer()
                    .child(ds::icon("close",palette.muted,13.)).on_click(cx.listener(move|a,_,_,cx|{
                        if a.active==id{if let Some(c)=a.conversations.get_mut(&id){
                            if !c.prompt_draft.busy{c.prompt_draft.references.retain(|v|v!=&binding);cx.notify();}
                        }}
                    }))))
        })))
    }
    pub(super) fn render_context_suggestions(&self,c:&Conversation,enabled:bool,cx:&mut Context<Self>)->Option<Div>{
        if c.independent||!enabled||!c.composer.read(cx).value().ends_with('@'){return None;}
        let (_,snapshot)=self.project_ui.current_for_grant()?;
        let id=c.id.clone();
        let rows=snapshot.references.iter().rev().filter_map(|r|r.current().filter(|v|v.status!=litshop_research::study_project::ReferenceStatus::Detached).map(|v|(r.id.clone(),v.literature.clone()))).take(8).collect::<Vec<_>>();
        if rows.is_empty(){return None;}
        Some(div().rounded_md().border_1().border_color(rgb(ds::LINE)).bg(rgb(0xFFFFFF)).p_1().flex().flex_col()
           .children(rows.into_iter().map(|(reference,meta)|{
                let id=id.clone();let label=approval_visible(&meta.title);
                div().id(SharedString::from(format!("agent-context-suggestion-{reference}"))).h(px(28.)).rounded_sm().px_2().flex().items_center().gap_1().cursor_pointer().hover(|s|s.bg(rgb(ds::ACCENT_HOVER)))
                    .child(ds::icon("quote",ds::MUTED,14.)).child(div().min_w_0().truncate().text_sm().child(label))
                    .on_click(cx.listener(move|this,_,window,cx|{let result=this.add_prompt_reference(&id,&reference,&meta,true,window,cx);this.report(result,cx);}))
           })))
    }
    pub(super) fn render_context_picker(&self,c:&Conversation,enabled:bool,cx:&mut Context<Self>)->Div{
        let id=c.id.clone();let weak=cx.weak_entity();let palette=session_controls::composer_palette(cx);
        let choices=(!c.independent).then(||self.project_ui.current_for_grant()).flatten().map(|(_,s)|s.references.iter().rev().filter_map(|r|r.current().filter(|v|v.status!=litshop_research::study_project::ReferenceStatus::Detached).map(|v|(r.id.clone(),v.literature.clone()))).take(40).collect::<Vec<_>>()).unwrap_or_default();
        div().children((!enabled).then(||session_controls::composer_action_themed("agent-context-disabled","at-sign",i18n::action("agent.add-source"),false,true,cx))).children(enabled.then(||Button::new("agent-context-picker").ghost().small().w(px(34.)).h(px(34.)).child(ds::icon("at-sign",palette.ink,19.)).tooltip(i18n::text("agent.add-source"))
            .dropdown_menu(move|menu,_,_|{
                let mut menu=menu.item(PopupMenuItem::new(i18n::text("agent.source")).on_click({let id=id.clone();let weak=weak.clone();move|_,_,cx|{let _=weak.update(cx,|this,cx|if this.active==id{if let Some(c)=this.conversations.get_mut(&id){c.source_open=!c.source_open;cx.notify();}});}}));
                for (reference,meta) in &choices{
                    let label=approval_visible(&meta.title);let expected=meta.clone();let reference=reference.clone();let id=id.clone();let weak=weak.clone();
                    menu=menu.item(PopupMenuItem::new(label).on_click(move|_,window,cx|{
                        let _=weak.update(cx,|this,cx|{
                            let result=this.add_prompt_reference(&id,&reference,&expected,false,window,cx);this.report(result,cx);
                        });
                    }));
                }menu
            })))
    }
    pub(super) fn render_voice_action(&self,c:&Conversation,editable:bool,cx:&mut Context<Self>)->gpui::Stateful<Div>{
        use agent_voice_ui::VoiceState;
        let state=c.voice.state();
        let active=state!=VoiceState::Idle;
        let supported=!c.connected||self.manager.attachment_capabilities(&c.id).is_some_and(|caps|caps.audio);
        session_controls::composer_action_themed("agent-voice",if active{"stop"}else{"mic"},i18n::action(if active{"agent.voice.stop"}else if !supported{"agent.audio.unsupported"}else{"agent.voice.start"}),(editable&&supported||active)&&state!=VoiceState::Finalizing,true,cx)
            .when(active,|el|el.bg(rgb(session_controls::composer_palette(cx).drop)))
            .on_click(cx.listener(|this,_,window,cx|{let r=this.toggle_voice(window,cx);this.report(r,cx);}))
    }
    fn import_recorded_audio(&mut self,id:&str,audio:agent_voice_ui::RecordedAudio,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.editable_prompt_target(id)?;
        anyhow::ensure!(audio.mime=="audio/wav"&&audio.duration_ms<=60_000,i18n::text("agent.audio.unsupported"));
        self.conversations.get_mut(id).unwrap().prompt_draft.busy=true;
        let key=id.to_owned();let callback=key.clone();let guard=self.manager.result_guard();
        let r=worker(window,cx,move||{
            let store=AttachmentStore::device()?;
            litshop_plugins::prompt_content::validate_pcm_wave(&audio.bytes)?;
            store.import_bytes(&key,i18n::text("agent.audio.filename"),&audio.bytes,&guard).map_err(attachment_ingress_error)?;
            snapshot(&key)
        },move|this,result,_,cx|this.finish_prompt_snapshot(&callback,result,cx));
        if r.is_err(){self.conversations.get_mut(id).unwrap().prompt_draft.busy=false;}r
    }
    fn toggle_voice(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        use agent_voice_ui::VoiceState;
        let id=self.active.clone();let c=self.conversations.get_mut(&id).context(i18n::text("study.stale"))?;
        if c.voice.state()!=VoiceState::Idle{
            if c.voice.state()!=VoiceState::Finalizing{c.voice.stop();}
            cx.notify();return Ok(());
        }
        anyhow::ensure!(!c.connected||self.manager.attachment_capabilities(&id).is_some_and(|caps|caps.audio),i18n::text("agent.audio.unsupported"));
        let owner=self.editable_prompt_target(&id)?;
        self.conversations.get_mut(&id).unwrap().voice.start().map_err(anyhow::Error::msg)?;
        let executor=cx.background_executor().clone();
        cx.spawn_in(window,async move|weak,cx|loop{
            executor.timer(Duration::from_millis(100)).await;
            let keep=cx.update(|window,app|weak.update(app,|this,cx|{
                let current=this.active==id&&this.conversations.get(&id).is_some_and(|c|owner.matches(c,this.project_ui.current_binding().as_ref()));
                let Some(c)=this.conversations.get_mut(&id)else{return false;};
                if !current{c.voice.cancel();cx.notify();return false;}
                let result=c.voice.poll();
                let active=c.voice.state()!=VoiceState::Idle;
                if let Some(result)=result{
                    // The owner's retained audio is an attachment, not
                    // transcription, a prompt, or an automatic send.
                    let result=result.map_err(anyhow::Error::msg).and_then(|audio|this.import_recorded_audio(&id,audio,window,cx));
                    this.report(result,cx);return false;
                }
                cx.notify();active
            }));
            if !matches!(keep,Ok(Ok(true))){break;}
        }).detach();Ok(())
    }
    pub(super) fn send_prompt_attachments(&mut self,queue:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let id=self.active.clone();let owner=self.editable_prompt_target(&id)?;
        let c=self.conversations.get(&id).unwrap();
        anyhow::ensure!(c.connected&&c.busy==queue&&c.turn.is_some()==queue&&c.xml_worker.is_none()&&c.xml_pending.is_none()&&c.xml_result.is_none(),i18n::text("study.busy"));
        anyhow::ensure!(c.tools_authorized(),i18n::text("research.revoked"));
        let capabilities=self.manager.attachment_capabilities(&id).context(i18n::text("agent.attachment.unsupported"))?;
        let epoch=self.manager.status(&id).context(i18n::text("study.stale"))?.session_epoch;
        let (prompt,mut display)=composer_message(c,cx)?;
        let draft=c.prompt_draft.draft.iter().map(|e|e.meta.clone()).collect::<Vec<_>>();
        anyhow::ensure!(!draft.is_empty(),i18n::text("study.stale"));
        if display.trim().is_empty(){display=i18n::text("agent.attachment.files").into();}
        let intent=SendIntent{id:id.clone(),owner,epoch,turn:c.turn,queue,prompt,display,draft,composer:c.composer.read(cx).value().to_string(),source:c.source.read(cx).value().to_string(),capabilities};
        let c=self.conversations.get_mut(&id).unwrap();c.voice.cancel();c.prompt_draft.busy=true;
        let work=intent.clone();
        let r=worker(window,cx,move||prepare(&work),move|this,result,window,cx|{
            match result{
                Ok(prepared)=>{
                    let id=intent.id.clone();
                    let result=this.dispatch_prompt_attachments(&intent,prepared,window,cx);
                    if let Err(e)=result{this.error=Some(format!("{e:#}"));}
                    this.reload_prompt_draft(id,window,cx);
                },
                Err(e)=>{if let Some(c)=this.conversations.get_mut(&intent.id){c.prompt_draft.busy=false;}this.report(Err(e),cx);}
            }
        });
        if r.is_err(){self.conversations.get_mut(&id).unwrap().prompt_draft.busy=false;}r
    }
    fn dispatch_prompt_attachments(&mut self,intent:&SendIntent,prepared:Prepared,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        // The user may switch projects, close the session, change its turn,
        // or revoke authority during I/O. Retain the attempted data, never send
        // to a stale recipient or reuse a consumed draft automatically.
        self.require_active_project()?;
        anyhow::ensure!(self.active==intent.id&&self.conversations.get(&intent.id).is_some_and(|c|intent.owner.matches(c,self.project_ui.current_binding().as_ref())),i18n::text("study.stale"));
        anyhow::ensure!(self.manager.status(&intent.id).is_some_and(|s|s.session_epoch==intent.epoch&&!s.config_pending&&!s.quota_pending),i18n::text("study.stale"));
        let c=self.conversations.get_mut(&intent.id).context(i18n::text("study.stale"))?;
        anyhow::ensure!(c.connected&&c.busy==intent.queue&&c.turn==intent.turn
            &&c.xml_worker.is_none()&&c.xml_pending.is_none()&&c.xml_result.is_none()
            &&c.composer.read(cx).value().to_string()==intent.composer&&c.source.read(cx).value().to_string()==intent.source
            &&c.tools_authorized(),i18n::text("study.stale"));
        let attempt=prepared.attempt;
        let id=c.id.clone();
        if intent.queue{
            if self.manager.queue_status(&id).is_none(){
                let registry=litshop_plugins::agent_profiles::default_registry_path()?;
                let root=registry.parent().context("registry location missing")?.join("research-queues");
                self.manager.configure_queue(&id,&root,queue_scope(c))?;
            }
            let q=self.manager.enqueue_with_attachments(&id,intent.turn.context("active turn required")?,intent.prompt.clone(),intent.display.clone(),prepared.attachments,true)?;
            let key=id.clone();let queue_id=q.id.clone();
            let (tx,rx)=mpsc::sync_channel(1);let task=std::thread::Builder::new().name("litshop-prompt-queue-receipt".into()).spawn(move||{let _=tx.send(AttachmentStore::device().and_then(|s|s.bind_attempt_queue(&key,&attempt,&queue_id)));});
            if task.is_ok(){c.prompt_draft.receipts.push(rx);}else{self.error=Some(i18n::text("study.worker-failed").into());}
        }else{
            renew_completed_xml_attempt(c)?;
            let index=c.messages.len() as u64;
            let turn=self.manager.send_with_attachments(&id,intent.prompt.clone(),intent.display.clone(),prepared.attachments,true)?;
            c.compaction_first_send=false;
            c.messages.push((true,intent.display.clone()));c.turn=Some(turn);c.busy=true;c.response.clear();c.scroll.request_tail();
            c.prompt_draft.bind_attempt(attempt,index,intent.display.clone());
        }
        let c=self.conversations.get_mut(&intent.id).unwrap();c.composer.update(cx,|s,cx|s.set_value("",window,cx));c.source.update(cx,|s,cx|s.set_value("",window,cx));c.source_open=false;c.prompt_draft.clear_references();cx.notify();Ok(())
    }
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn large_paste_threshold_uses_exact_utf8_bytes(){
        assert!(!paste_as_attachment(&"x".repeat(TEXT_PASTE_THRESHOLD-1)));
        assert!(paste_as_attachment(&"x".repeat(TEXT_PASTE_THRESHOLD)));
        let input="文献
".repeat(TEXT_PASTE_THRESHOLD/7+1);
        assert!(input.len()>=TEXT_PASTE_THRESHOLD&&paste_as_attachment(&input));
        assert_eq!(String::from_utf8(input.as_bytes().to_vec()).unwrap(),input);
    }
    #[test]
    fn attachment_receipt_waits_for_exact_durable_human_message(){
        let link=PendingMessageLink{link:ReceiptLink::Attempt("attempt".into()),index:1,display:"owner prompt".into()};
        assert!(!link.persisted(&[(true,"before".into())]));
        assert!(!link.persisted(&[(true,"before".into()),(false,"owner prompt".into())]));
        assert!(!link.persisted(&[(true,"before".into()),(true,"different".into())]));
        assert!(link.persisted(&[(true,"before".into()),(true,"owner prompt".into())]));
    }
}

#[cfg(test)]
mod selected_citations_tests {
    use super::*;
    #[test]
    fn explicit_only_scoped_and_metadata_only(){
        let mut draft=PromptDraftUi::default();
        assert!(draft.reference_context("study-a").unwrap().is_empty());
        draft.references.push(SelectedCitation{project:"study-a".into(),reference:"lineage".into(),meta:
            litshop_research::study_project::LiteratureSnapshot{unit_id:"unit".into(),revision:3,title:"A paper".into(),doi:Some("10.1234/p".into()),
                url:None,creators:vec!["Author".into()],date:None,publication:None,item_type:None,result_seal_sha256:None}});
        assert!(draft.reference_context("study-b").is_err());
        let wire=draft.reference_context("study-a").unwrap();let item=&wire[0];
        assert_eq!(item["unit_id"],"unit");assert_eq!(item["reference_id"],"lineage");assert_eq!(item["revision"],3);
        assert!(item.get("path").is_none()&&item.get("attachment").is_none()&&item.get("body").is_none());
        assert_eq!(draft.reference_titles(),vec!["A paper".to_string()]);
        draft.clear_references();assert!(draft.reference_context("study-a").unwrap().is_empty());
    }
}
