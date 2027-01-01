//! Actual standalone conversation read presentation for the private native
//! desktop WebView. The reviewed catalog owner retains its session token;
//! the browser receives only exact displayed summaries and bounded UTF-8
//! history. No Create, Agent runtime, workspace grant, or path input.
use crate::{application_response::Result as Reply,server::{NativeWebviewRead as Op,ReadScope},*};
use anyhow::Result;
#[cfg(test)] use anyhow::ensure;
use serde_json::{json,Map,Value};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;

const PAGE:u32=32;
const MAX_ROWS:usize=256;
const MAX_MESSAGES:u32=8192;
const MAX_OFFSET:u32=2*1024*1024;
const MAX_CHUNK_BYTES:usize=32*1024;
const MAX_PAGE_BYTES:usize=224*1024;
const MAX_JSON:usize=1024*1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NativeWebviewChatError{Invalid,Stale,Unavailable}
impl std::fmt::Display for NativeWebviewChatError{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.write_str(match self{Self::Invalid=>"Invalid conversation read request",Self::Stale=>"Conversation changed; reload the list",Self::Unavailable=>"Reviewed conversation catalog unavailable"})
    }
}
impl std::error::Error for NativeWebviewChatError{}
fn invalid()->anyhow::Error{NativeWebviewChatError::Invalid.into()}
fn stale()->anyhow::Error{NativeWebviewChatError::Stale.into()}
fn unavailable()->anyhow::Error{NativeWebviewChatError::Unavailable.into()}
fn id(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|!u.is_nil()&&u.to_string()==v)}
fn object<'a>(body:Option<&'a Value>,fields:&[&str])->Result<&'a Map<String,Value>>{
    let m=body.and_then(Value::as_object).ok_or_else(invalid)?;
    if m.len()!=fields.len()||!fields.iter().all(|k|m.contains_key(*k)){return Err(invalid())}
    Ok(m)
}
fn string<'a>(m:&'a Map<String,Value>,key:&str)->Result<&'a str>{m.get(key).and_then(Value::as_str).ok_or_else(invalid)}
fn decimal(m:&Map<String,Value>,k:&str)->Result<u64>{
    let s=string(m,k)?;let n=s.parse::<u64>().map_err(|_|invalid())?;
    if n==0||n.to_string()!=s{return Err(invalid())}Ok(n)
}
fn uint(m:&Map<String,Value>,k:&str,max:u32)->Result<u32>{
    m.get(k).and_then(Value::as_u64).and_then(|n|u32::try_from(n).ok()).filter(|n|*n<=max).ok_or_else(invalid)
}
fn valid_summary(s:&IndependentChatSummary)->bool{
    id(&s.chat_id)&&s.revision>0&&s.title.len()<=4096&&!s.title.chars().any(char::is_control)&&s.message_count<=MAX_MESSAGES&&
        [IndependentWorkspaceState::Ready as i32,IndependentWorkspaceState::Unavailable as i32].contains(&s.workspace_state)
}
fn summary(s:&IndependentChatSummary)->Result<Value>{
    if !valid_summary(s){return Err(unavailable())}
    Ok(json!({"id":s.chat_id,"title":s.title,"revision":s.revision.to_string(),"messageCount":s.message_count,
      "workspaceReady":s.workspace_state==IndependentWorkspaceState::Ready as i32}))
}
fn same_history(a:&IndependentChatSummary,b:&IndependentChatSummary)->bool{
    // A local workspace can genuinely become unavailable without the archived
    // conversation revision moving. Do not keep stale workspaceReady, and do
    // not infer any runtime authority from the newly observed ready value.
    valid_summary(a)&&valid_summary(b)&&a.chat_id==b.chat_id&&a.revision==b.revision&&a.title==b.title&&a.message_count==b.message_count
}
fn bounded(v:Value)->Result<Value>{if serde_json::to_vec(&v)?.len()>MAX_JSON{return Err(unavailable())}Ok(v)}
fn rpc(scope:&mut ReadScope,epoch:Uuid,current:&dyn Fn()->bool,op:Op)->Result<Reply>{
    if scope.native_webview_epoch()!=epoch||!current(){return Err(stale())}
    let r=scope.dispatch_native_webview_read(op)?;
    if scope.native_webview_epoch()!=epoch||!current(){return Err(stale())}Ok(r)
}
#[derive(Clone,Debug,PartialEq)]
struct Continuation{
    chat_id:String,revision:u64,cursor:IndependentChatCursor,
    /// Only for a split current message; never inferred from its text.
    human:Option<bool>,
}
/// One serial native WebView owner. All issued rows and continuation
/// cursors are host-private and cleared when navigation retires the view.
pub struct NativeWebviewChat{
    epoch:Uuid,issued:BTreeMap<String,IndependentChatSummary>,
    next_before:Option<u64>,history_next:Option<Continuation>,selected:Option<IndependentChatSummary>,
}
impl NativeWebviewChat{
    pub fn new(scope:&ReadScope)->Self{
        Self{epoch:scope.native_webview_epoch(),issued:BTreeMap::new(),next_before:None,history_next:None,selected:None}
    }
    pub(crate) fn native_task_selection(&self)->Option<&IndependentChatSummary>{self.selected.as_ref()}
    fn session(&self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Option<String>>{
        let Reply::Capabilities(c)=rpc(scope,self.epoch,current,Op::Capabilities)?else{return Err(unavailable())};
        if c.independent_chat_create||c.independent_agent_runtime||c.native_independent_agent_owner||c.synthetic_agent_runtime||c.native_research_owner||c.mutation||c.agent_settings_owner||c.inbound_mcp_owner||c.research_archive_owner||c.workspace_bridge||c.agent_runtime_bridge{return Err(unavailable())}
        if !c.independent_chat_read{return Ok(None)}
        if !id(&c.independent_chat_session){return Err(unavailable())}
        Ok(Some(c.independent_chat_session))
    }
    pub fn capabilities(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        Ok(if self.session(scope,current)?.is_some(){json!({"independentChatRead":true})}else{json!({})})
    }
    pub fn clear(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.issued.clear();self.next_before=None;self.history_next=None;self.selected=None;
        if scope.native_webview_epoch()!=self.epoch||!current(){return Err(stale())}
        Ok(json!({"ok":true}))
    }
    fn list(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,before:Option<u64>)->Result<Value>{
        if let Some(n)=before{
            if n==0||n>i64::MAX as u64{return Err(invalid())}
            // Do not accept arbitrary DB row IDs or a replayed pagination
            // cursor, even when they fall inside the owner catalog.
            if self.next_before!=Some(n)||self.issued.len()>=MAX_ROWS{return Err(stale())}
            self.next_before=None;
        }else{self.issued.clear();self.next_before=None;self.history_next=None;self.selected=None;}
        let owner_session=self.session(scope,current)?.ok_or_else(unavailable)?;
        let Reply::IndependentChatPage(page)=rpc(scope,self.epoch,current,Op::ListIndependentChats(ListIndependentChats{owner_session,before,limit:PAGE}))?else{return Err(unavailable())};
        if page.chats.len()>PAGE as usize||self.issued.len()+page.chats.len()>MAX_ROWS||
          page.next_before.is_some_and(|n|n==0||n>i64::MAX as u64||before.is_some_and(|b|n>=b)||page.chats.is_empty()){return Err(unavailable())}
        let mut ids=BTreeSet::new();let mut rows=Vec::new();
        for row in &page.chats{
            if !ids.insert(&row.chat_id)||self.issued.contains_key(&row.chat_id){return Err(stale())}
            rows.push(summary(row)?);
        }
        let more=page.next_before.is_some();let next=(self.issued.len()+page.chats.len()<MAX_ROWS).then_some(page.next_before).flatten();
        let mut out=json!({"chats":rows,"hasMore":more});
        if let Some(n)=next{out["nextBefore"]=json!(n.to_string())}
        let out=bounded(out)?;
        for row in page.chats{self.issued.insert(row.chat_id.clone(),row);}
        self.next_before=next;Ok(out)
    }
    fn read(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["chatId","revision","messageIndex","byteOffset"])?;
        let chat_id=string(m,"chatId")?;if !id(chat_id){return Err(invalid())}
        let revision=decimal(m,"revision")?;
        let cursor=IndependentChatCursor{message_index:uint(m,"messageIndex",MAX_MESSAGES)?,byte_offset:uint(m,"byteOffset",MAX_OFFSET)?};
        let row=self.issued.get(chat_id).filter(|v|v.revision==revision).ok_or_else(stale)?.clone();
        if cursor.message_index>row.message_count||(cursor.message_index==row.message_count&&cursor.byte_offset!=0){return Err(invalid())}
        let mut partial_human=None;
        if cursor.message_index!=0||cursor.byte_offset!=0{
            let next=self.history_next.as_ref().filter(|n|n.chat_id==chat_id&&n.revision==revision&&n.cursor==cursor).ok_or_else(stale)?;
            partial_human=next.human;
        }
        // A newly chosen chat or explicit initial page retires the prior
        // continuation. Any failed/stale read must restart at an exact index
        // selection, never silently advance an old cursor.
        self.history_next=None;self.selected=None;
        let owner_session=self.session(scope,current)?.ok_or_else(unavailable)?;
        let Reply::IndependentChatHistory(page)=rpc(scope,self.epoch,current,Op::ReadIndependentChat(ReadIndependentChat{owner_session,chat_id:chat_id.to_owned(),expected_revision:revision,cursor:Some(cursor.clone()),limit:PAGE}))?else{return Err(unavailable())};
        let actual=page.summary.as_ref().filter(|s|same_history(&row,s)).ok_or_else(stale)?;
        if page.chunks.len()>PAGE as usize{return Err(unavailable())}
        let mut index=cursor.message_index;let mut offset=cursor.byte_offset;
        let mut total=0usize;let mut chunks=Vec::new();
        for c in &page.chunks{
            let size=c.text.len();
            if c.message_index!=index||c.byte_offset!=offset||index>=actual.message_count||size>MAX_CHUNK_BYTES||(size==0&&!c.message_complete)||
              (offset>0&&partial_human!=Some(c.human)){return Err(unavailable())}
            total=total.checked_add(size).ok_or_else(unavailable)?;
            if total>MAX_PAGE_BYTES{return Err(unavailable())}
            chunks.push(json!({"messageIndex":c.message_index,"byteOffset":c.byte_offset,"human":c.human,"text":c.text,"messageComplete":c.message_complete}));
            if c.message_complete{index=index.checked_add(1).ok_or_else(unavailable)?;offset=0;partial_human=None;}
            else{offset=offset.checked_add(u32::try_from(size)?).filter(|n|*n<=MAX_OFFSET).ok_or_else(unavailable)?;partial_human=Some(c.human);}
        }
        let mut result=json!({"summary":summary(actual)?,"chunks":chunks});
        if let Some(next)=page.next.as_ref(){
            if page.chunks.is_empty()||next.message_index!=index||next.byte_offset!=offset||index>=actual.message_count{return Err(unavailable())}
            result["next"]=json!({"messageIndex":index,"byteOffset":offset});
        }else if index!=actual.message_count||offset!=0{return Err(unavailable())}
        let result=bounded(result)?;
        self.selected=Some(actual.clone());
        if let Some(next)=page.next{self.history_next=Some(Continuation{chat_id:chat_id.to_owned(),revision,cursor:next,human:partial_human});}
        Ok(result)
    }
    pub fn dispatch(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,route:&str,body:Option<&Value>)->Result<Value>{
        if scope.native_webview_epoch()!=self.epoch||!current(){return Err(stale())}
        let out=match route{
            "chats" if body.is_none()=>self.list(scope,current,None),
            "chats/page"=>{let m=object(body,&["before"])?;self.list(scope,current,Some(decimal(m,"before")?))}
            "chats/read"=>self.read(scope,current,body),
            _=>Err(invalid())
        }?;
        if scope.native_webview_epoch()!=self.epoch||!current(){return Err(stale())}
        Ok(out)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_research::agent_chat_catalog::{ChatBody,ChatCatalog};
    use std::sync::atomic::{AtomicBool,Ordering};
    #[test]
    fn actual_native_webview_chat_requires_reviewed_catalog_and_never_creates()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;let library=root.join("library");let config=root.join("catalog");
        drop(litshop_core::Library::open(&library)?);std::fs::create_dir(&config)?;
        let mut absent=ReadScope::open(&library,None)?;let mut none=NativeWebviewChat::new(&absent);let current=||true;
        assert_eq!(none.capabilities(&mut absent,&current)?,json!({}));
        assert!(none.dispatch(&mut absent,&current,"chats",None).is_err());
        // An old generic owner configuration is not a private WebView
        // authority. Even its read-only root cannot be adopted implicitly.
        let mut generic=ReadScope::open(&library,None)?.with_reviewed_independent_chat_root(&config,None)?;
        let mut unrelated=NativeWebviewChat::new(&generic);
        assert!(unrelated.capabilities(&mut generic,&current).is_err());
        let mut scope=ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?;
        let mut chat=NativeWebviewChat::new(&scope);
        assert_eq!(chat.capabilities(&mut scope,&current)?,json!({"independentChatRead":true}));
        assert_eq!(chat.dispatch(&mut scope,&current,"chats",None)?,json!({"chats":[],"hasMore":false}));
        assert!(!config.join("research-chats.sqlite3").exists(),"Reading an empty catalog must not initialize storage");
        assert!(chat.dispatch(&mut scope,&current,"chats/create",Some(&json!({"chatId":Uuid::new_v4().to_string()}))).is_err());
        assert!(chat.dispatch(&mut scope,&current,"independentAgent/start",None).is_err());
        assert!(!config.join("research-chats.sqlite3").exists());
        Ok(())
    }
    #[test]
    fn actual_native_webview_chat_sqlite_exact_page_history_and_stale_revision()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;let library=root.join("library");let config=root.join("catalog");let workspace=root.join("chats");
        drop(litshop_core::Library::open(&library)?);std::fs::create_dir(&config)?;std::fs::create_dir(&workspace)?;
        let path=config.join("research-chats.sqlite3");let oldest=Uuid::new_v4().to_string();
        let private_draft="UNSENT OWNER DRAFT";
        let long="中文🙂".repeat(40_000);
        let messages=vec![(true,"First actual catalog input".to_owned()),(false,long.clone()),(true,"Retained follow-up".to_owned())];
        let mut db=ChatCatalog::open(&path)?;
        let saved=db.insert_independent_at(&oldest,&ChatBody{title:"Old conversation".into(),draft:private_draft.into(),messages:messages.clone(),..Default::default()},&workspace,&library,true)?;
        for n in 0..32{
            db.insert_independent_at(&Uuid::new_v4().to_string(),&ChatBody{title:format!("Conversation {n}"),..Default::default()},&workspace,&library,true)?;
        }
        let legacy=Uuid::new_v4().to_string();db.import_legacy(&legacy,&ChatBody{title:"Legacy unowned record".into(),messages:vec![(true,"PRIVATE LEGACY MESSAGE".into())],..Default::default()})?;
        drop(db);
        let mut scope=ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?;
        let mut view=NativeWebviewChat::new(&scope);let live=AtomicBool::new(true);let current=||live.load(Ordering::SeqCst);
        let initial=json!({"chatId":oldest,"revision":saved.revision.to_string(),"messageIndex":0,"byteOffset":0});
        assert_eq!(view.dispatch(&mut scope,&current,"chats/read",Some(&initial)).unwrap_err().downcast_ref::<NativeWebviewChatError>(),Some(&NativeWebviewChatError::Stale));
        let first=view.dispatch(&mut scope,&current,"chats",None)?;
        assert_eq!(first["chats"].as_array().unwrap().len(),32);assert_eq!(first["hasMore"],true);
        assert!(!first["chats"].as_array().unwrap().iter().any(|r|r["id"]==oldest||r["id"]==legacy));
        assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&initial)).is_err(),"Oldest row has not been issued");
        let before=first["nextBefore"].as_str().unwrap();
        let bad=before.parse::<u64>()?.checked_add(1).unwrap();
        assert!(view.dispatch(&mut scope,&current,"chats/page",Some(&json!({"before":bad.to_string()}))).is_err());
        let second=view.dispatch(&mut scope,&current,"chats/page",Some(&json!({"before":before})))?;
        assert_eq!(second["chats"].as_array().unwrap().len(),1);assert_eq!(second["chats"][0]["id"],oldest);
        assert_eq!(second["chats"][0]["workspaceReady"],true);assert_eq!(second["hasMore"],false);assert!(second.get("nextBefore").is_none());
        assert!(view.dispatch(&mut scope,&current,"chats/page",Some(&json!({"before":before}))).is_err(),"Consumed list cursor cannot be replayed");
        let skipped=json!({"chatId":oldest,"revision":saved.revision.to_string(),"messageIndex":1,"byteOffset":0});
        assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&skipped)).is_err(),"An exact listed ID is not a random cursor grant");
        let mut page=view.dispatch(&mut scope,&current,"chats/read",Some(&initial))?;let mut reconstructed=Vec::<(bool,String)>::new();
        let mut previous_query=None;let mut pages=0;
        loop{
            pages+=1;ensure!(pages<=8,"Fixture unexpected page count");
            assert_eq!(page["summary"]["id"],oldest);assert_eq!(page["summary"]["revision"],saved.revision.to_string());
            for c in page["chunks"].as_array().unwrap(){
                let human=c["human"].as_bool().unwrap();let index=c["messageIndex"].as_u64().unwrap()as usize;let offset=c["byteOffset"].as_u64().unwrap()as usize;
                if offset==0{assert_eq!(index,reconstructed.len());reconstructed.push((human,String::new()));}
                let last=reconstructed.last_mut().unwrap();assert_eq!(last.0,human);assert_eq!(last.1.len(),offset);last.1.push_str(c["text"].as_str().unwrap());
            }
            let wire=page.to_string();
            for private in [private_draft,"PRIVATE LEGACY MESSAGE","ownerSession","workspacePath","profileId","sessionEpoch",root.to_str().unwrap()]{assert!(!wire.contains(private),"Unexpected private field: {private}");}
            let Some(next)=page.get("next")else{break};
            let q=json!({"chatId":oldest,"revision":saved.revision.to_string(),"messageIndex":next["messageIndex"],"byteOffset":next["byteOffset"]});
            if let Some(stale_query)=previous_query.take(){assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&stale_query)).is_err());}
            page=view.dispatch(&mut scope,&current,"chats/read",Some(&q))?;previous_query=Some(q);
        }
        assert!(pages>=2);assert_eq!(reconstructed,messages);
        let readback=ChatCatalog::open_readonly(&path)?;assert_eq!(readback.get(&oldest)?.unwrap(),saved);drop(readback);
        let mut other=ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?;
        assert_eq!(view.dispatch(&mut other,&current,"chats",None).unwrap_err().downcast_ref::<NativeWebviewChatError>(),Some(&NativeWebviewChatError::Stale));
        live.store(false,Ordering::SeqCst);assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&initial)).is_err());live.store(true,Ordering::SeqCst);
        // A separately approved catalog owner updates the actual record
        // while the read WebView retains its old immutable issued revision.
        let mut writer=ChatCatalog::open(&path)?;let hold=writer.hold(&oldest)?;
        let mut body=saved.body.clone();body.messages.push((false,"New real catalog revision".into()));
        let updated=writer.save_held(&hold,saved.revision,&body)?;drop(hold);drop(writer);
        assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&initial)).is_err());
        let refreshed=view.dispatch(&mut scope,&current,"chats",None)?;
        assert!(refreshed["chats"].as_array().unwrap().iter().any(|r|r["id"]==oldest&&r["revision"]==updated.revision.to_string()));
        let new=json!({"chatId":oldest,"revision":updated.revision.to_string(),"messageIndex":0,"byteOffset":0});
        assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&new)).is_ok());
        // The same archived revision remains readable if its local workspace
        // disappears: report actual unavailable binding, never relocate it.
        std::fs::rename(workspace.join(&oldest).join("workspace"),workspace.join(&oldest).join("workspace-retired"))?;
        let lost=view.dispatch(&mut scope,&current,"chats/read",Some(&new))?;
        assert_eq!(lost["summary"]["workspaceReady"],false);
        assert_eq!(lost["summary"]["revision"],updated.revision.to_string());
        view.clear(&mut scope,&current)?;assert!(view.dispatch(&mut scope,&current,"chats/read",Some(&new)).is_err());
        let readback=ChatCatalog::open_readonly(&path)?;assert_eq!(readback.get(&oldest)?.unwrap(),updated);assert!(readback.get(&legacy)?.unwrap().readonly);
        Ok(())
    }
}
