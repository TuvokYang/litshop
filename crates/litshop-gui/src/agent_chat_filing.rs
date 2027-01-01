//! Local organization only. A catalog row is not a remote session, permission,
//! provider history proof or executable. Disk I/O never runs inside GPUI's render callback.
use super::*;
use litshop_research::agent_chat_catalog::{ChatAppendReceipt, ChatBody, ChatCatalog, ChatHeader, ChatPresence, ChatProject, ChatRecord};
use litshop_research::study_project::StudyProject;
use std::{time::{Duration,Instant},rc::Rc};
use sha2::{Digest,Sha256};

pub(super) type NativeInitialChatGuard=Arc<dyn Fn()->bool+Send+Sync>;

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
fn header_of(row:&ChatRecord)->ChatHeader{
    ChatHeader{id:row.id.clone(),revision:row.revision,project:row.project.clone(),readonly:row.readonly,
        title:row.body.title.clone(),message_count:row.body.messages.len()}
}
fn header_label(row:&ChatHeader)->String{
    if row.title.trim().is_empty()||row.title.trim()==row.id{i18n::compact("agent.chat").into()}else{approval_visible(&row.title)}
}
#[derive(Clone)]
struct OpenSelection{
    token:Arc<()>,header:ChatHeader,owner:Option<project_review::ProjectBinding>,
    origin_chat:String,origin_project:Option<project_review::ProjectBinding>,
    origin_view:(bool,Option<String>,Option<String>,Option<PathBuf>),
    native_guard:Option<Rc<dyn Fn()->bool>>,
}
impl OpenSelection{
    fn current(&self,window:&AgentWindow)->bool{
        self.native_guard.as_ref().is_none_or(|guard|guard())&&!window.config_open&&window.conversation_navigation_enabled()
            &&window.active==self.origin_chat&&window.project_ui.current_binding()==self.origin_project
            &&window.project_ui.chat_open_view_identity()==self.origin_view
    }
}
struct LoadedChat{
    record:ChatRecord,lease:Option<Arc<ChatPresence>>,workspace:Option<PathBuf>,quick_origin:bool,
}
/// Exactly one selected header reaches disk. A stale row, failed presence
/// acquisition or changed association never installs a partial conversation.
fn load_exact_chat(db:&ChatCatalog,header:&ChatHeader)->Result<LoadedChat>{
    anyhow::ensure!(db.get_header(&header.id)?.as_ref()==Some(header),i18n::text("study.stale"));
    let quick_origin=db.is_quick_conversation(&header.id)?;
    let writable=!quick_origin&&(header.is_independent()||(!header.readonly&&header.message_count==0));
    let lease=if writable{Some(Arc::new(db.hold(&header.id)?))}else{None};
    let record=db.get(&header.id)?.context(i18n::text("study.stale"))?;
    anyhow::ensure!(header_of(&record)==*header,i18n::text("study.stale"));
    let workspace=if header.is_independent(){Some(db.independent_workspace(&header.id)?)}else{None};
    // Read-only project rows can also be refiled in another process; compare
    // again after loading so the UI does not accept a superseded association.
    anyhow::ensure!(db.get_header(&header.id)?.as_ref()==Some(header)&&db.is_quick_conversation(&header.id)?==quick_origin,i18n::text("study.stale"));
    Ok(LoadedChat{record,lease,workspace,quick_origin})
}
/// The open Conversation is the sole full in-memory transcript. Persisted
/// bookkeeping holds metadata and a compact immutable prefix witness only.
type PrefixHash=[u8;32];
const EMPTY_PREFIX:PrefixHash=[0;32];
fn append_prefix(mut head:PrefixHash,start:usize,messages:&[(bool,String)])->PrefixHash{
    for (index,(human,text)) in messages.iter().enumerate(){
        let mut hash=Sha256::new();hash.update(b"litshop-gpui-chat-prefix-v1\0");
        hash.update(head);hash.update(((start+index) as u64).to_le_bytes());hash.update([u8::from(*human)]);
        hash.update((text.len() as u64).to_le_bytes());hash.update(text.as_bytes());head=hash.finalize().into();
    }
    head
}
#[derive(Clone)]
struct SavedChat{
    header:ChatHeader,draft:String,policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy>,
    last_len:usize,prefix:PrefixHash,
}
impl SavedChat{
    fn from_record(row:&ChatRecord)->Self{
        Self{header:header_of(row),draft:row.body.draft.clone(),policy:row.body.workspace_policy,
            last_len:row.body.messages.last().map_or(0,|m|m.1.len()),prefix:append_prefix(EMPTY_PREFIX,0,&row.body.messages)}
    }
    fn from_append(receipt:ChatAppendReceipt,title:String,draft:String,policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy>,
        prefix:PrefixHash,last_len:usize)->Self{
        Self{header:ChatHeader{id:receipt.id,revision:receipt.revision,project:receipt.project,readonly:false,title,message_count:receipt.message_count},
            draft,policy,last_len,prefix}
    }
    fn verified_prefix<'a>(&self,messages:&'a[(bool,String)])->Option<&'a[(bool,String)]>{
        let prior=messages.get(..self.header.message_count)?;
        (append_prefix(EMPTY_PREFIX,0,prior)==self.prefix).then_some(prior)
    }
    fn stamp(&self)->Stamp{Stamp{draft:self.draft.clone(),count:self.header.message_count,last_len:self.last_len,workspace_policy:self.policy}}
    // Association is rare and requires the complete exact persisted body.
    // Never reconstruct it from an unverified newer/edited transcript.
    fn association_body(&self,messages:&[(bool,String)])->Result<ChatBody>{
        anyhow::ensure!(messages.len()==self.header.message_count&&self.verified_prefix(messages).is_some(),i18n::text("agent.chat.history-changed"));
        Ok(ChatBody{title:self.header.title.clone(),draft:self.draft.clone(),messages:messages.to_vec(),workspace_policy:self.policy})
    }
}
/// A background list may finish after an active conversation has committed
/// a new revision. Prefer that known authoritative header, not an obsolete
/// page that would require a second click after the conversation is closed.
fn overlay_live_headers(rows:&mut Vec<ChatHeader>,saved:&BTreeMap<String,SavedChat>,scope:Option<&ChatProject>){
    let belongs=|header:&ChatHeader|match scope{
        Some(scope)=>header.project.as_ref().is_some_and(|p|p.id==scope.id&&p.root==scope.root),
        None=>header.is_independent(),
    };
    rows.retain_mut(|header|{
        if let Some(live)=saved.get(&header.id).filter(|s|s.header.revision>=header.revision){
            if !belongs(&live.header){return false}
            *header=live.header.clone();
        }
        true
    });
    for live in saved.values().filter(|s|belongs(&s.header)){
        if !rows.iter().any(|r|r.id==live.header.id){rows.insert(0,live.header.clone());}
    }
    rows.truncate(128);
}
struct Flight{rx:mpsc::Receiver<Result<(SavedChat,Option<Arc<ChatPresence>>,Option<PathBuf>)>>,stamp:Stamp,destination:Option<project_review::ProjectBinding>}
#[derive(Default)]
pub(super) struct Filing {
    saved:BTreeMap<String,SavedChat>,
    native_initial_guards:BTreeMap<String,NativeInitialChatGuard>,
    leases:BTreeMap<String,Arc<ChatPresence>>,
    inflight:BTreeMap<String,Flight>,
    snapshot:BTreeMap<String,Stamp>,
    dirty:BTreeMap<String,Instant>,
    failed:BTreeSet<String>,
    listing:Option<(ChatProject,mpsc::Receiver<Result<Vec<ChatHeader>>>)>,
    listed:Option<ChatProject>,
    rows:Vec<ChatHeader>,
    independent_rows:Vec<ChatHeader>,
    independent_listing:Option<(u64,mpsc::Receiver<Result<Vec<ChatHeader>>>)>,
    independent_refresh_epoch:u64,
    pending_open:Option<OpenSelection>,
    open_worker:bool,
    independent_listed:bool,
    page:usize,
    force_flush:bool,
    closing_window:bool,
}
impl Filing {
    pub(super) fn bind_native_initial_guard(&mut self,id:&str,guard:NativeInitialChatGuard)->Result<()>{
        anyhow::ensure!(guard()&&!self.saved.contains_key(id)&&!self.inflight.contains_key(id)&&!self.leases.contains_key(id)&&!self.native_initial_guards.contains_key(id),"Native initial chat scope changed");
        self.native_initial_guards.insert(id.to_owned(),guard);Ok(())
    }
    fn pending_io(&self)->bool{self.open_worker||self.listing.is_some()||self.independent_listing.is_some()||!self.inflight.is_empty()||!self.dirty.is_empty()}
    fn frozen(&self,id:&str)->bool{self.failed.contains(id)||self.inflight.get(id).is_some_and(|f|f.destination.is_some())}
    fn start(&mut self,id:&str,stamp:Stamp,dest:Option<project_review::ProjectBinding>,f:impl FnOnce()->Result<(SavedChat,Option<Arc<ChatPresence>>,Option<PathBuf>)>+Send+'static)->Result<()>{
        anyhow::ensure!(!self.inflight.contains_key(id),i18n::text("study.busy"));
        let(tx,rx)=mpsc::sync_channel(1);
        std::thread::Builder::new().name("research-chat-save".into()).spawn(move||{let _=tx.send(f());})?;
        self.inflight.insert(id.to_owned(),Flight{rx,stamp,destination:dest});Ok(())
    }
    fn invalidate_independent(&mut self){
        self.independent_listed=false;self.independent_refresh_epoch=self.independent_refresh_epoch.wrapping_add(1);
    }
    fn invalidate_list(&mut self){self.listed=None;self.invalidate_independent();}
    /// User navigation supersedes an outstanding load. Keep the physical
    /// worker reserved until it returns; any next click becomes the one
    /// pending selection rather than launching N parallel disk reads.
    pub(super) fn cancel_open(&mut self){self.pending_open=None;}

}
fn stamp(c:&Conversation,cx:&App)->Stamp{
    Stamp{draft:c.composer.read(cx).value().to_string(),count:c.messages.len(),last_len:c.messages.last().map_or(0,|m|m.1.len()),workspace_policy:Some(c.workspace_policy)}
}
/// Project the full candidate before shortening a title. Truncating a raw
/// key first could defeat prefix/known-value matching. Keep the editor and
/// immutable transcript untouched; only this projected copy enters SQLite.
fn filing_metadata(guard:&litshop_plugins::execution_result_guard::ResultGuard,raw_draft:&str,first_human:Option<&str>,has_messages:bool)->Result<(String,String)>{
    let draft=guard.project_prompt(raw_draft)?;
    let title=if let Some(first)=first_human{
        let safe=guard.project_prompt(first)?;
        let prompt=safe.split("\n\n[S1]\n").next().unwrap_or("");
        let one=prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.is_empty(){i18n::compact("agent.chat").to_owned()}else{
            let mut title=one.chars().take(48).collect::<String>();
            if one.chars().nth(48).is_some(){title.push('…');}
            approval_visible(&title)
        }
    }else if !has_messages{
        draft.split_whitespace().next().map(|t|t.chars().take(32).collect()).unwrap_or_else(||i18n::compact("agent.chat").to_string())
    }else{i18n::compact("agent.chat").to_owned()};
    // A complete safe alias may become syntactically invalid when a UI
    // title is shortened (e.g. API_KEY=secret:...). Use a plain title rather
    // than rejecting an otherwise safe draft/history or exposing a fragment.
    let title=if guard.check_bytes(title.as_bytes()).is_ok(){title}else{i18n::compact("agent.chat").to_owned()};
    guard.check_bytes(title.as_bytes())?;guard.check_bytes(draft.as_bytes())?;
    Ok((title,draft))
}
fn filing_metadata_for(c:&Conversation,marker:&Stamp,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<(String,String)>{
    filing_metadata(guard,&marker.draft,c.messages.iter().find(|(human,_)|*human).map(|(_,s)|s.as_str()),!c.messages.is_empty())
}
fn filing_safe_messages(guard:&litshop_plugins::execution_result_guard::ResultGuard,messages:&[(bool,String)])->Result<()>{
    // Never silently rewrite an immutable append prefix. A newly attempted
    // raw value must be withheld before persistence instead.
    for (_,text) in messages{guard.check_bytes(text.as_bytes())?;}
    Ok(())
}
impl AgentWindow{
    /// Called by the actual quick-assistant owner after a durable create or
    /// append. An older in-flight listing must not overwrite this request.
    pub(super) fn invalidate_quick_conversation_history(&mut self){self.chat_filing.invalidate_independent();}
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
                    self.chat_filing.native_initial_guards.remove(&id);
                    if let Some(lease)=lease{self.chat_filing.leases.insert(id.clone(),lease);}if row.header.readonly{self.chat_filing.leases.remove(&id);}
                    if let Some(workspace)=workspace{if let Some(c)=self.conversations.get_mut(&id){c.independent=true;c.independent_workspace=Some(workspace);}}
                    if row.header.is_independent(){self.chat_filing.independent_rows.retain(|r|r.id!=row.header.id);self.chat_filing.independent_rows.insert(0,row.header.clone());self.chat_filing.independent_rows.truncate(128);}
                    else if row.header.project.as_ref().zip(self.chat_filing.listed.as_ref()).is_some_and(|(a,b)|a.id==b.id&&a.root==b.root){
                        self.chat_filing.rows.retain(|r|r.id!=row.header.id);self.chat_filing.rows.insert(0,row.header.clone());self.chat_filing.rows.truncate(128);
                    }
                    if let Some(target)=flight.destination{
                        if let Some(c)=self.conversations.get_mut(&id){
                            c.revoke_research();c.independent=false;c.independent_workspace=None;c.owner_project=Some(target.clone());c.catalog_readonly=row.header.readonly;
                            c.project_binding=None;c.workspace_grant=false;c.research_mode=ResearchMode::None;c.research_scope=ResearchScopeChoice::Library;
                            c.public_search=None;c.public_context=None;c.mcp_selections.clear();c.mcp_context=None;c.browser_share=None;c.browser_context=None;
                            c.last_completed_normal_turn=None;
                        }
                        self.project_ui.reveal_sidebar_project(&target);
                        self.chat_filing.invalidate_list();
                    }
                    // Only an exact, durable prefix may bind attachment
                    // receipts. New messages may have arrived during I/O;
                    // never pass that uncommitted suffix to the linker.
                    if let Some(c)=self.conversations.get_mut(&id){
                        if let Some(prior)=row.verified_prefix(&c.messages){
                            c.prompt_draft.flush_message_links(&id,prior);
                        }else{
                            self.chat_filing.failed.insert(id.clone());
                            self.error=Some(i18n::text("agent.chat.history-changed").into());
                        }
                    }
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
                    match result{Ok(mut rows)=>{
                        overlay_live_headers(&mut rows,&self.chat_filing.saved,Some(&which));
                        self.chat_filing.rows=rows;
                    },Err(e)=>{self.chat_filing.rows.clear();self.error=Some(format!("{e:#}"));}}
                    self.chat_filing.listed=Some(which);self.chat_filing.page=0;
                }
            }
        }
        if let Some(current)=current{
            let key=project(&current);
            if self.chat_filing.listing.is_none()&&self.chat_filing.listed.as_ref()!=Some(&key){
                let (tx,rx)=mpsc::sync_channel(1);let target=key.clone();
                match std::thread::Builder::new().name("research-chat-list".into()).spawn(move||{let result=ChatCatalog::device().and_then(|db|db.list_project_headers_page(&target,None,128).map(|v|v.0));let _=tx.send(result);}) {
                    Ok(_)=>self.chat_filing.listing=Some((key,rx)),Err(e)=>{changed=true;self.chat_filing.listed=Some(key);self.error=Some(e.to_string());}
                }
            }
        }
        if let Some((epoch,rx))=&self.chat_filing.independent_listing{
            let result=match rx.try_recv(){Ok(r)=>Some(r),Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!(i18n::text("study.worker-failed")))),Err(mpsc::TryRecvError::Empty)=>None};
            if let Some(result)=result{
                let current=*epoch==self.chat_filing.independent_refresh_epoch;
                changed=true;self.chat_filing.independent_listing=None;
                if current{
                    self.chat_filing.independent_listed=true;
                    match result{Ok(mut rows)=>{
                        overlay_live_headers(&mut rows,&self.chat_filing.saved,None);
                        self.chat_filing.independent_rows=rows;
                    },Err(e)=>{self.chat_filing.independent_rows.clear();self.error=Some(format!("{e:#}"));}}
                }
            }
        }
        if !self.chat_filing.independent_listed&&self.chat_filing.independent_listing.is_none(){
            let(tx,rx)=mpsc::sync_channel(1);let epoch=self.chat_filing.independent_refresh_epoch;
            match std::thread::Builder::new().name("independent-chat-list".into()).spawn(move||{let _=tx.send(ChatCatalog::device().and_then(|db|db.list_native_conversation_headers_page(None,128).map(|v|v.0)));}){
                Ok(_)=>self.chat_filing.independent_listing=Some((epoch,rx)),Err(_)=>{self.chat_filing.independent_listed=true;changed=true;}
            }
        }
        self.chat_filing.leases.retain(|id,_|self.conversations.contains_key(id));
        self.chat_filing.saved.retain(|id,_|self.conversations.contains_key(id));
        self.chat_filing.native_initial_guards.retain(|id,_|self.conversations.contains_key(id));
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
            if !self.chat_filing.force_flush&&saved.is_some_and(|row|row.header.message_count==marker.count)
                && now.duration_since(*self.chat_filing.dirty.entry(id.clone()).or_insert(now))<Duration::from_millis(300){continue;}
            self.chat_filing.dirty.remove(id);
            // The already loaded record is the immutable in-memory prefix.
            // File writes only submit its new suffix plus editable metadata.
            // Never pretend an edited old message is a legitimate append.
            if saved.is_some_and(|row|row.verified_prefix(&c.messages).is_none()){
                changed=true;self.chat_filing.failed.insert(id.clone());
                self.error=Some(i18n::text("agent.chat.history-changed").into());continue;
            }
            let existing=self.chat_filing.leases.get(id).cloned();
            // Copy only the unsaved suffix for the worker. Title, draft and
            // policy are the mutable metadata, not a clone of the transcript.
            let cursor=saved.map(|r|(r.header.revision,r.header.message_count,r.prefix,r.last_len));
            let count=cursor.map_or(0,|(_,count,_,_)|count);
            let tail=c.messages[count..].to_vec();
            let p=owner.map(project);
            let policy=Some(c.workspace_policy);let key=id.clone();let library=self.library_root.clone();
            let guard=self.manager.result_guard();
            let native_initial_guard=self.chat_filing.native_initial_guards.get(id).cloned();
            let (title,draft)=match filing_metadata_for(c,&marker,&guard){
                Ok(v)=>v,
                Err(_)=>{if self.chat_filing.force_flush{self.chat_filing.failed.insert(id.clone());}else{self.chat_filing.dirty.insert(id.clone(),now);}continue;}
            };
            if filing_safe_messages(&guard,&tail).is_err(){
                changed=true;self.chat_filing.failed.insert(id.clone());self.error=Some(i18n::text("secret.save-failed").into());continue;
            }
            if let Err(e)=self.chat_filing.start(id,marker,None,move||{
                // The owner can add or revoke secrets while the worker waits.
                // Recheck exactly the safe metadata and the unsaved suffix
                // at the storage boundary; no registration or policy change.
                guard.check_bytes(title.as_bytes())?;guard.check_bytes(draft.as_bytes())?;
                filing_safe_messages(&guard,&tail)?;
                let current=||native_initial_guard.as_ref().is_none_or(|g|g());
                anyhow::ensure!(current()&&native_initial_guard.as_ref().is_none_or(|_|cursor.is_none()&&existing.is_none()&&p.is_none()),"Native initial chat review changed");
                let mut db=ChatCatalog::device()?;
                anyhow::ensure!(current(),"Native initial chat review changed");
                let lease=match existing{Some(lease)=>lease,None=>Arc::new(db.hold(&key)?)};
                let row=if let Some((rev,count,previous,last_len))=cursor{
                    let receipt=db.append_held(&lease,rev,count,&title,&draft,policy,&tail)?;
                    anyhow::ensure!(receipt.message_count==count+tail.len(),"Saved conversation cursor differs");
                    let prefix=append_prefix(previous,count,&tail);
                    let last_len=tail.last().map_or(last_len,|m|m.1.len());
                    SavedChat::from_append(receipt,title,draft,policy,prefix,last_len)
                }else{
                    // Only initial creation has no prior persisted prefix.
                    let payload=ChatBody{title,draft,messages:tail,workspace_policy:policy};
                    anyhow::ensure!(current(),"Native initial chat review changed");
                    let row=if let Some(p)=p.as_ref(){db.insert(&key,p,&payload)?}else{db.insert_independent_in(&key,&payload,&library)?};
                    SavedChat::from_record(&row)
                };
                let workspace=if row.header.is_independent(){Some(db.independent_workspace(&key)?)}else{None};
                // A root change after the actual commit is uncertain, never
                // a positive create receipt or automatic replay.
                anyhow::ensure!(current(),"Native initial chat storage outcome uncertain");
                Ok((row,Some(lease),workspace))
            }){changed=true;self.chat_filing.failed.insert(id.clone());self.error=Some(format!("{e:#}"));}
        }
        self.chat_filing.force_flush=false;
        changed || was_pending!=self.chat_filing.pending_io()
    }
    /// Local original filing receipt, not a provider or a synthetic row.
    /// None is genuinely pending; false is failed/lost, never a retry.
    pub(crate) fn webview_initial_chat_settlement(&self,id:&str)->Option<bool>{
        let Some(c)=self.conversations.get(id)else{return Some(false)};
        if !c.independent||c.owner_project.is_some()||c.catalog_readonly||c.test_only||self.chat_filing.failed.contains(id){return Some(false)}
        if self.chat_filing.saved.get(id).is_some_and(|r|r.header.id==id&&r.header.revision>0&&r.header.is_independent())
            &&self.chat_filing.leases.get(id).is_some_and(|lease|lease.id()==id)
            &&c.independent_workspace.is_some(){return Some(true)}
        None
    }
    pub(super) fn dirty_chat_pending(&self,id:&str)->bool{
        self.chat_filing.inflight.contains_key(id)||self.chat_filing.dirty.contains_key(id)||self.chat_filing.failed.contains(id)
    }
    pub(crate) fn may_close_filed_window(&mut self,window:&mut Window,cx:&mut Context<Self>)->bool{
        if self.config_open{return true;}
        self.chat_filing.cancel_open();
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
        anyhow::ensure!(!c.independent&&c.quick_origin_title.is_none(),i18n::text("agent.independent.move-workspace"));
        let queued=self.manager.queue_status(id).is_some_and(|q|q.entries.iter().any(|e|matches!(e.state,Q::Pending|Q::Retained|Q::Dispatching{..}|Q::Uncertain{..})));
        anyhow::ensure!(!c.busy&&!c.connected&&!queued&&!c.prompt_draft.busy&&c.xml_worker.is_none()&&c.turn.is_none()&&!self.chat_filing.frozen(id)&&!self.chat_filing.dirty.contains_key(id)&&!self.chat_filing.inflight.contains_key(id),i18n::text("agent.chat.move-idle"));
        let current=self.chat_filing.saved.get(id).cloned();
        anyhow::ensure!(current.is_some()||c.local_history.is_some(),i18n::text("study.busy"));
        let marker=current.as_ref().map(SavedChat::stamp).unwrap_or_default();
        let guard=self.manager.result_guard();
        let payload=if let Some(saved)=current.as_ref(){saved.association_body(&c.messages)?}else{
            let(title,draft)=filing_metadata_for(c,&marker,&guard)?;
            ChatBody{title,draft,messages:c.messages.clone(),workspace_policy:Some(c.workspace_policy)}
        };
        // Never clone a known unsafe old record into another project. Its
        // already-persisted source remains untouched for explicit owner
        // inspection rather than silently rewriting the historic body.
        guard.check_bytes(payload.title.as_bytes())?;guard.check_bytes(payload.draft.as_bytes())?;
        filing_safe_messages(&guard,&payload.messages)?;
        let readonly=c.catalog_readonly||c.local_history.is_some()||c.profile_id.is_some()||!c.messages.is_empty();
        let existing=self.chat_filing.leases.get(id).cloned();let to=project(&target);let library=self.library_root.clone();let key=id.to_owned();
        self.chat_filing.start(id,marker,Some(target),move||{
            guard.check_bytes(payload.title.as_bytes())?;guard.check_bytes(payload.draft.as_bytes())?;
            filing_safe_messages(&guard,&payload.messages)?;
            let store=StudyProject::open(&to.root,&library)?;
            let snapshot=store.snapshot()?;
            anyhow::ensure!(snapshot.id==to.id&&snapshot.generation==to.generation,i18n::text("study.stale"));
            let mut db=ChatCatalog::device()?;
            let lease=match existing{Some(lease)=>lease,None=>Arc::new(db.hold(&key)?)};
            let prior=if let Some(saved)=current{saved.header}else{
                // Only a local read-only import may reach this path. A failed
                // second step leaves an intact unowned record, never a live grant.
                let row=match db.get(&key)? {Some(r) if r.readonly&&r.project.is_none()&&r.body==payload=>r,Some(_)=>anyhow::bail!(i18n::text("study.stale")),None=>db.import_legacy(&key,&payload)?};
                header_of(&row)
            };
            let row=db.associate_held(&lease,prior.revision,prior.project.as_ref(),&to,readonly,&payload)?;
            Ok((SavedChat::from_record(&row),Some(lease),None))
        })
    }
    fn request_open_chat(&mut self,header:ChatHeader,owner:Option<project_review::ProjectBinding>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.request_open_chat_guarded(header,owner,None,window,cx)
    }
    fn request_open_chat_guarded(&mut self,header:ChatHeader,owner:Option<project_review::ProjectBinding>,native_guard:Option<Rc<dyn Fn()->bool>>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.conversation_navigation_enabled()&&!self.config_open&&native_guard.as_ref().is_none_or(|g|g()),i18n::text("study.busy"));
        anyhow::ensure!(self.conversations.len()<MAX_CONVERSATIONS,i18n::text("agent.limit"));
        if self.chat_filing.pending_open.as_ref().is_some_and(|p|p.header==header&&p.owner==owner&&p.native_guard.is_none()&&native_guard.is_none()&&p.current(self)){return Ok(())}
        self.chat_filing.pending_open=Some(OpenSelection{token:Arc::new(()),header,owner,
            origin_chat:self.active.clone(),origin_project:self.project_ui.current_binding(),
            origin_view:self.project_ui.chat_open_view_identity(),native_guard});
        self.kick_open_chat(window,cx);
        Ok(())
    }
    fn kick_open_chat(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.chat_filing.open_worker{return}
        let Some(selection)=self.chat_filing.pending_open.clone()else{return};
        if !selection.current(self){self.chat_filing.cancel_open();return}
        let header=selection.header.clone();let token=selection.token.clone();
        self.chat_filing.open_worker=true;
        let task=cx.background_executor().spawn(async move{
            let db=ChatCatalog::device()?;
            load_exact_chat(&db,&header)
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.chat_filing.open_worker=false;
                let selected=if this.chat_filing.pending_open.as_ref().is_some_and(|p|Arc::ptr_eq(&p.token,&token)){
                    this.chat_filing.pending_open.take()
                }else{None};
                match selected{
                    Some(selected) if selected.current(this)=>match result{
                        Ok(loaded)=>{let r=this.install_open_chat(selected,loaded,window,cx);this.report(r,cx);},
                        Err(error)=>{this.chat_filing.invalidate_list();this.error=Some(format!("{error:#}"));}
                    },
                    // Explicitly release a stale selected-chat presence
                    // before starting the replacement worker, including
                    // when the user returns to the same chat UUID.
                    _=>drop(result),
                }
                // A second click while the first was loading wins, but the
                // first result cannot switch the view or retain its lease.
                this.kick_open_chat(window,cx);cx.notify();
            });});
        }).detach();cx.notify();
    }
    fn install_open_chat(&mut self,selected:OpenSelection,loaded:LoadedChat,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(selected.current(self)&&self.conversations.len()<MAX_CONVERSATIONS,i18n::text("study.stale"));
        let LoadedChat{record:row,lease,workspace,quick_origin}=loaded;
        anyhow::ensure!(header_of(&row)==selected.header&&!self.conversations.contains_key(&row.id),i18n::text("study.stale"));
        let id=row.id.clone();let mut c=Conversation::new(id.clone(),"",window,cx);
        if let Some(owner)=selected.owner{
            let p=row.project.as_ref().filter(|p|bound(p,&owner)).context(i18n::text("study.stale"))?;
            c.owner_project=Some(project_review::ProjectBinding{generation:p.generation,..owner});
            c.catalog_readonly=row.readonly||!row.body.messages.is_empty();
        }else if quick_origin{
            anyhow::ensure!(row.readonly&&row.project.is_none()&&lease.is_none()&&workspace.is_none(),i18n::text("study.stale"));
            c.catalog_readonly=true;c.quick_origin_title=Some(selected.header.title.clone());
        }else{
            anyhow::ensure!(row.is_independent()&&lease.is_some()&&workspace.is_some(),i18n::text("study.stale"));
            c.independent=true;c.independent_workspace=workspace;
        }
        let saved=(!quick_origin).then(||SavedChat::from_record(&row));
        let marker=Stamp::from_body(&row.body);
        c.workspace_policy=row.body.workspace_policy.unwrap_or_else(litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy);
        c.composer.update(cx,|s,cx|s.set_value(row.body.draft,window,cx));
        c.messages=row.body.messages;
        if let Some(lease)=lease{self.chat_filing.leases.insert(id.clone(),lease);}
        if let Some(saved)=saved{
            self.chat_filing.snapshot.insert(id.clone(),marker);self.chat_filing.saved.insert(id.clone(),saved);
        }
        self.conversations.insert(id.clone(),c);self.select_conversation(&id);self.leave_project_view();Ok(())
    }
    pub(super) fn open_catalog_chat(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let owner=self.project_ui.current_binding().context(i18n::text("study.choose"))?;
        if self.conversations.contains_key(id){self.select_conversation(id);self.leave_project_view();return Ok(());}
        let header=self.chat_filing.rows.iter().find(|r|r.id==id&&r.project.as_ref().is_some_and(|p|bound(p,&owner))).cloned().context(i18n::text("study.stale"))?;
        self.request_open_chat(header,Some(owner),window,cx)
    }
    pub(super) fn open_independent_chat(&mut self,id:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        if self.conversations.contains_key(id){self.select_conversation(id);self.leave_project_view();return Ok(());}
        let header=self.chat_filing.independent_rows.iter().find(|r|r.id==id&&(r.is_independent()||r.readonly&&r.project.is_none())).cloned().context(i18n::text("study.stale"))?;
        self.request_open_chat(header,None,window,cx)
    }
    /// Exact ordinary independent catalog row, not a Quick/legacy archive,
    /// and not an implicit new conversation or remote session launch.
    pub(crate) fn open_independent_chat_exact(&mut self,catalog:&std::path::Path,id:&str,revision:u64,current:Rc<dyn Fn()->bool>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.conversation_navigation_enabled()&&!self.config_open&&current(),i18n::text("study.busy"));
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let device=registry.parent().context("Missing device config")?.join("research-chats.sqlite3");
        anyhow::ensure!(std::fs::canonicalize(&device)?.as_path()==catalog,i18n::text("study.stale"));
        let db=ChatCatalog::open_readonly(&device)?;
        let header=db.get_header(id)?.filter(|h|h.is_independent()&&h.revision==revision).context(i18n::text("study.stale"))?;
        anyhow::ensure!(!db.is_quick_conversation(id)?&&current(),i18n::text("study.stale"));
        if let Some(chat)=self.conversations.get(id){
            let workspace=db.independent_workspace(id)?;
            anyhow::ensure!(chat.independent&&chat.owner_project.is_none()&&!chat.test_only&&self.writable_chat(chat)
                &&!self.closing_conversations.contains(id)&&chat.independent_workspace.as_ref()==Some(&workspace)
                &&self.held_chat_presence(id).is_some_and(|p|p.id()==id)&&current(),i18n::text("study.stale"));
            self.select_conversation(id);self.leave_project_view();cx.notify();return Ok(())
        }
        self.request_open_chat_guarded(header,None,Some(current),window,cx)
    }
    pub(super) fn render_independent_history(&self,cx:&mut Context<Self>)->Div{
        let mut rows=div().w_full().min_w_0().flex().flex_col();
        for row in self.chat_filing.independent_rows.iter().filter(|r|(r.is_independent()||r.readonly&&r.project.is_none())&&!self.conversations.contains_key(&r.id)){
            let id=row.id.clone();let label=header_label(row);
            // The native union list independently checked the durable quick
            // marker for every unowned readonly row (not legacy imports).
            let quick=row.readonly;
            let tip=format!("{} · {}",label,i18n::text("agent.chat.quick-origin"));
            rows=rows.child(div().id(SharedString::from(format!("independent-chat-{id}"))).tab_index(0).h(px(26.)).flex().items_center().gap_1().px_1().min_w_0().rounded_sm().cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))
                .when(quick,|el|el.tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)))
                .child(ds::icon("chat",ds::MUTED,14.)).child(research_sidebar_title().min_w_0().truncate().text_sm().child(label))
                .on_click(cx.listener(move|this,_,window,cx|{if this.conversation_navigation_enabled(){let r=this.open_independent_chat(&id,window,cx);this.report(r,cx);}})));
        }
        rows
    }
    pub(super) fn render_stored_chat_rows(&self,root:&Path,id:&str,cx:&mut Context<Self>)->Div{
        let matches=|r:&&ChatHeader|r.project.as_ref().is_some_and(|p|p.root==root&&p.id==id)&&!self.conversations.contains_key(&r.id);
        let count=self.chat_filing.rows.iter().filter(matches).count();
        let page=self.chat_filing.page.min(count.saturating_sub(1)/16);
        let mut rows=div().w_full().min_w_0().flex().flex_col();
        for record in self.chat_filing.rows.iter().filter(matches).skip(page*16).take(16){
            let key=record.id.clone();let label=header_label(record);
            rows=rows.child(div().id(SharedString::from(format!("archived-chat-{key}"))).tab_index(0).h(px(26.)).flex().items_center().gap_1().px_1().min_w_0().rounded_sm().cursor_pointer()
                .hover(|s|s.bg(rgb(ds::HOVER))).child(ds::icon("chat",ds::MUTED,14.)).child(research_sidebar_title().min_w_0().truncate().text_sm().child(label))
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

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn incremental_save_receipt_fences_attachment_prefix_and_stale_sidebar_metadata()->Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().canonicalize()?;
        let mut db=ChatCatalog::open(&root.join("chats.db"))?;
        let project=ChatProject{id:ChatCatalog::new_id(),root:root.join("study"),generation:1};
        let id=ChatCatalog::new_id();
        let body=ChatBody{title:"Original".into(),messages:vec![(true,"old committed message".into()),(false,"answer".into())],..Default::default()};
        let original=db.insert(&id,&project,&body)?;
        let prior=SavedChat::from_record(&original);let lease=db.hold(&id)?;
        // Draft-only persistence sends no prior or repeated message bytes.
        let draft_receipt=db.append_held(&lease,prior.header.revision,prior.header.message_count,&prior.header.title,"draft",prior.policy,&[])?;
        let draft=SavedChat::from_append(draft_receipt,prior.header.title.clone(),"draft".into(),prior.policy,prior.prefix,prior.last_len);
        let sent=vec![(true,"a newly committed attachment-bearing message".into())];
        let receipt=db.append_held(&lease,draft.header.revision,draft.header.message_count,"Updated","",draft.policy,&sent)?;
        let committed=SavedChat::from_append(receipt,"Updated".into(),"".into(),draft.policy,
            append_prefix(draft.prefix,draft.header.message_count,&sent),sent[0].1.len());
        let mut current=body.messages;current.extend(sent);
        let persisted=db.get(&id)?.unwrap();
        assert_eq!(committed.header,header_of(&persisted));
        assert_eq!(committed.verified_prefix(&current).unwrap(),&persisted.body.messages);
        assert_eq!(committed.association_body(&current)?,persisted.body);
        // A later human message may exist in memory; this receipt must not
        // bind its attachment link or treat the unsaved tail as committed.
        current.push((true,"pending next message".into()));
        assert_eq!(committed.verified_prefix(&current).unwrap().len(),3);
        assert!(committed.association_body(&current).is_err());
        let mut edited=current.clone();edited[0].1.replace_range(0..3,"new");
        assert!(committed.verified_prefix(&edited).is_none());
        edited=current.clone();edited[0].0=false;
        assert!(committed.verified_prefix(&edited).is_none());
        // A previously fetched list finishing late cannot replace the
        // current metadata with the old revision.
        let mut headers=vec![prior.header.clone()];
        let saved=BTreeMap::from([(id,committed.clone())]);
        overlay_live_headers(&mut headers,&saved,Some(&project));
        assert_eq!(headers,vec![committed.header]);
        assert!(!header_label(&ChatHeader{title:prior.header.id.clone(),..prior.header.clone()}).contains(&prior.header.id));
        Ok(())
    }
    #[test]
    fn quick_history_uses_same_sidebar_and_never_gets_ordinary_presence()->Result<()>{
        use litshop_research::agent_chat_catalog::{QuickChatWriter,QuickChatOutcome};
        let td=tempfile::tempdir()?;let mut db=ChatCatalog::open(&td.path().join("chats.db"))?;
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let id=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();
        let mut writer=QuickChatWriter::create(&mut db,&id,"Quick",&guard)?;
        let old=db.list_native_conversation_headers_page(None,16)?.0.pop().unwrap();
        writer.bind_actor(&mut db,&epoch)?;
        writer.append_admitted_user(&mut db,&epoch,1,"Question",&guard)?;
        assert!(load_exact_chat(&db,&old).is_err());
        writer.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,"Actual answer",&guard)?;
        writer.finish(&mut db,QuickChatOutcome::Closed)?.verify(&db)?;
        let header=db.list_native_conversation_headers_page(None,16)?.0.pop().unwrap();
        let loaded=load_exact_chat(&db,&header)?;
        assert!(loaded.quick_origin&&loaded.lease.is_none()&&loaded.workspace.is_none()&&loaded.record.readonly);
        assert_eq!(loaded.record.body.messages,vec![(true,"Question".into()),(false,"Actual answer".into())]);
        Ok(())
    }
    #[test]
    fn lightweight_sidebar_load_requires_exact_record_and_presence()->Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().canonicalize()?;
        let db_path=root.join("chats.db");
        let library=root.join("library");std::fs::create_dir(&library)?;
        let base=root.join("standalone");
        let mut db=ChatCatalog::open(&db_path)?;
        let id=ChatCatalog::new_id();let body=ChatBody{title:"A selected conversation".into(),
            messages:vec![(true,"完整证据".into()),(false,"answer".into())],..Default::default()};
        let row=db.insert_independent_at(&id,&body,&base,&library,true)?;
        let header=db.list_independent_headers_page(None,16)?.0.pop().unwrap();
        assert_eq!(header,header_of(&row));
        assert_eq!(header.message_count,2);
        let loaded=load_exact_chat(&db,&header)?;
        assert_eq!(loaded.record,row);
        assert!(loaded.lease.is_some()&&loaded.workspace.is_some());
        assert!(load_exact_chat(&db,&header).is_err(),"active owner presence must not duplicate");
        drop(loaded);
        let mut changed=body;changed.draft="new draft".into();
        db.save(&id,header.revision,&changed)?;
        assert!(load_exact_chat(&db,&header).is_err(),"stale sidebar row must not install");
        let latest=db.get_header(&id)?.unwrap();assert_eq!(load_exact_chat(&db,&latest)?.record.body,changed);
        // Project transcripts with existing messages remain read-only views:
        // loading them must not acquire the writable presence or run ACP.
        let project=ChatProject{id:ChatCatalog::new_id(),root:root.join("study"),generation:1};
        let project_chat=ChatCatalog::new_id();
        db.insert(&project_chat,&project,&changed)?;
        let listed=db.list_project_headers_page(&project,None,16)?.0.pop().unwrap();
        let archived=load_exact_chat(&db,&listed)?;
        assert!(archived.lease.is_none()&&archived.workspace.is_none());
        assert_eq!(archived.record.body,changed);
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn filing_full_draft_projected_before_title_truncation()->Result<()>{
    let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
    let raw="sk-proj-FixtureSuperLongCredential0123456789SyntheticXYZ";
    let (title,draft)=filing_metadata(&guard,raw,None,false)?;
    assert!(!title.contains("FixtureSuperLongCredential")&&!draft.contains("FixtureSuperLongCredential"));
    assert!(filing_safe_messages(&guard,&[(true,raw.into())]).is_err());
    filing_safe_messages(&guard,&[(true,draft)])?;
    let alias=format!("API_KEY=secret:{}",uuid::Uuid::new_v4());
    let (safe_title,safe_text)=filing_metadata(&guard,&alias,None,false)?;
    assert_eq!(safe_text,alias);guard.check_bytes(safe_title.as_bytes())?;
    Ok(())
}
