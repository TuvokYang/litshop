//! Serial in-process native host for the original WebView's exact read
//! routes. A trusted local native owner constructs the ordinary reviewed
//! ReadScope, moves it here and supplies the actual window/job lifetime
//! guard. No HTTP listener, daemon, raw RPC Method, external program,
//! user-selected request path, mutation, live ACP, or new OS authority.
use crate::{application_response::Result as Reply,
    native_webview_library::{NativeWebviewLibrary,NativeWebviewLibraryError,NativeWebviewLocale},
    native_webview_research::{NativeWebviewResearch,NativeWebviewResearchError},
    native_webview_chat::{NativeWebviewChat,NativeWebviewChatError},
    native_agent_settings_view::NativeAgentSettingsReadLane,roots::RootBinding,
    server::{NativeWebviewRead,NativeWebviewPhysicalRoots},ReadScope,RpcError,MAX_SAFE_ID};
use serde_json::{json,Map,Value};
use std::cell::Cell;

mod task_selection;
pub use task_selection::{NativeWebviewTaskSelection,NativeWebviewTaskSelectionReceipt,AdmittedNativeWebviewTaskSelection};
use task_selection::{TaskSelections,CatalogPin};

const MAX_BODY:usize=2048;
const MAX_RESPONSE:usize=1024*1024;
/// One bounded browser continuation for one actual typed index page. The
/// cursor never crosses the WebView boundary. Replacement/clear/drop retire
/// it and a successful matching request consumes it before any I/O.
pub(crate) struct NativeIndexCursor<T>{token:String,issued:std::time::Instant,cursor:T}
impl<T> NativeIndexCursor<T>{
    pub(crate) fn new(cursor:T)->Self{Self{token:uuid::Uuid::new_v4().to_string(),issued:std::time::Instant::now(),cursor}}
    pub(crate) fn token(&self)->&str{&self.token}
    pub(crate) fn consume(slot:&mut Option<Self>,token:&str)->Option<T>{
        if slot.as_ref().is_none_or(|p|p.token!=token){return None}
        let prior=slot.take()?;
        (prior.issued.elapsed()<std::time::Duration::from_secs(300)).then_some(prior.cursor)
    }
}


#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NativeWebviewMethod{Get,Post}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NativeWebviewReadError{Invalid,Stale,Unavailable,Unsupported,Retired}
impl NativeWebviewReadError{
    /// Stable local host status categories; no domain error strings, paths,
    /// implementation diagnostics or private session identity exposed.
    pub fn status(self)->u16{match self{Self::Invalid=>400,Self::Stale|Self::Retired=>409,Self::Unavailable=>503,Self::Unsupported=>404}}
}
impl std::fmt::Display for NativeWebviewReadError{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.write_str(match self{Self::Invalid=>"Invalid read request",Self::Stale=>"Read selection changed",
            Self::Unavailable=>"Read unavailable",Self::Unsupported=>"Read route unsupported",Self::Retired=>"Native read owner retired"})
    }
}
impl std::error::Error for NativeWebviewReadError{}
use NativeWebviewReadError as E;
type Result<T>=std::result::Result<T,E>;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Route{Capabilities,AgentSettings,Library(&'static str),Research(&'static str),Chat(&'static str),Clear}
impl Route{
    fn parse(method:NativeWebviewMethod,route:&str,body:Option<&[u8]>)->Result<(Self,Option<Value>)>{
        use NativeWebviewMethod::*;
        let (expected,kind)=match route{
            "capabilities"=>(Get,Self::Capabilities),
            "agent/settings"=>(Get,Self::AgentSettings),
            "library"=>(Get,Self::Library("library")),
            "library/tree"=>(Get,Self::Library("library/tree")),
            "library/tree/page"=>(Post,Self::Library("library/tree/page")),
            "library/collection"=>(Post,Self::Library("library/collection")),
            "library/collection/page"=>(Post,Self::Library("library/collection/page")),
            "library/page"=>(Post,Self::Library("library/page")),
            "library/results"=>(Get,Self::Library("library/results")),
            "library/results/page"=>(Post,Self::Library("library/results/page")),
            "library/select"=>(Post,Self::Library("library/select")),
            "research"=>(Get,Self::Research("research")),
            "research/page"=>(Post,Self::Research("research/page")),
            "research/select"=>(Post,Self::Research("research/select")),
            "research/task"=>(Post,Self::Research("research/task")),
            "research/task-details"=>(Post,Self::Research("research/task-details")),
            "research/evidence"=>(Post,Self::Research("research/evidence")),
            "research/events"=>(Post,Self::Research("research/events")),
            "research/coordinator"=>(Post,Self::Research("research/coordinator")),
            "research/coordinator-history"=>(Post,Self::Research("research/coordinator-history")),
            "research/task-history"=>(Post,Self::Research("research/task-history")),
            "research/handoffs"=>(Post,Self::Research("research/handoffs")),
            "research/handoff-detail"=>(Post,Self::Research("research/handoff-detail")),
            "chats"=>(Get,Self::Chat("chats")),
            "chats/page"=>(Post,Self::Chat("chats/page")),
            "chats/read"=>(Post,Self::Chat("chats/read")),
            "clear"=>(Post,Self::Clear),
            // No chat create/live runtime. Assets are the native host's
            // separate static delivery, not a data API.
            _=>return Err(E::Unsupported),
        };
        if method!=expected{return Err(E::Invalid)}
        let body=match (method,body){
            (Get,None)=>None,
            (Post,Some(bytes))=>Some(flat_object(bytes)?),
            _=>return Err(E::Invalid),
        };
        Ok((kind,body))
    }
}

/// Strict bounded JSON object ingress. The existing browser's data route
/// bodies contain only string identities/selectors and safe unsigned integer
/// positions; no arrays, nested objects, booleans, floats or null. Decode
/// individual JSON tokens with serde_json, retaining decoded keys so that
/// even escaped duplicate names are refused before a map can overwrite them.
/// No lossy UTF-8 or parse-then-reserialize path on untrusted raw bytes.
fn flat_object(raw:&[u8])->Result<Value>{
    if raw.is_empty()||raw.len()>MAX_BODY{return Err(E::Invalid)}
    let s=std::str::from_utf8(raw).map_err(|_|E::Invalid)?;
    let mut pos=0usize;
    ws(s,&mut pos);consume(s,&mut pos,b'{')?;ws(s,&mut pos);
    let mut map=Map::new();
    if s.as_bytes().get(pos)==Some(&b'}'){pos+=1;ws(s,&mut pos);return if pos==s.len(){Ok(Value::Object(map))}else{Err(E::Invalid)}}
    loop{
        if s.as_bytes().get(pos)!=Some(&b'"'){return Err(E::Invalid)}
        let key=token(s,&mut pos)?.as_str().ok_or(E::Invalid)?.to_owned();
        if key.is_empty()||key.len()>64||key.chars().any(char::is_control)||map.contains_key(&key)||map.len()>=16{return Err(E::Invalid)}
        ws(s,&mut pos);consume(s,&mut pos,b':')?;ws(s,&mut pos);
        let start=pos;
        let ch=s.as_bytes().get(pos).copied().ok_or(E::Invalid)?;
        if ch!=b'"'&&!ch.is_ascii_digit(){return Err(E::Invalid)}
        let value=token(s,&mut pos)?;
        match &value{
            Value::String(v) if !v.chars().any(char::is_control)=>{},
            Value::Number(n)=>{
                let n=n.as_u64().filter(|n|*n<=MAX_SAFE_ID).ok_or(E::Invalid)?;
                // Reject exponent, fraction, sign and noncanonical spelling.
                if s.get(start..pos)!=Some(n.to_string().as_str()){return Err(E::Invalid)}
            },
            _=>return Err(E::Invalid),
        }
        map.insert(key,value);
        ws(s,&mut pos);
        match s.as_bytes().get(pos){
            Some(b'}')=>{pos+=1;ws(s,&mut pos);return if pos==s.len(){Ok(Value::Object(map))}else{Err(E::Invalid)}},
            Some(b',')=>{pos+=1;ws(s,&mut pos);},
            _=>return Err(E::Invalid),
        }
    }
}
fn ws(s:&str,pos:&mut usize){while s.as_bytes().get(*pos).is_some_and(|b|matches!(b,b' '|b'\n'|b'\r'|b'\t')){*pos+=1;}}
fn consume(s:&str,pos:&mut usize,expected:u8)->Result<()>{
    if s.as_bytes().get(*pos)==Some(&expected){*pos+=1;Ok(())}else{Err(E::Invalid)}
}
fn token(s:&str,pos:&mut usize)->Result<Value>{
    let tail=s.get(*pos..).ok_or(E::Invalid)?;
    let mut stream=serde_json::Deserializer::from_str(tail).into_iter::<Value>();
    let value=stream.next().ok_or(E::Invalid)?.map_err(|_|E::Invalid)?;
    let bytes=stream.byte_offset();
    if bytes==0||!tail.is_char_boundary(bytes){return Err(E::Invalid)}
    *pos+=bytes;Ok(value)
}

fn safe_error(err:anyhow::Error)->E{
    if let Some(error)=err.downcast_ref::<NativeWebviewLibraryError>(){
        return match error{NativeWebviewLibraryError::Invalid=>E::Invalid,NativeWebviewLibraryError::Stale=>E::Stale,NativeWebviewLibraryError::Unavailable=>E::Unavailable}
    }
    if let Some(error)=err.downcast_ref::<NativeWebviewResearchError>(){
        return match error{NativeWebviewResearchError::Invalid=>E::Invalid,NativeWebviewResearchError::Stale=>E::Stale,NativeWebviewResearchError::Unavailable=>E::Unavailable}
    }
    if let Some(error)=err.downcast_ref::<NativeWebviewChatError>(){
        return match error{NativeWebviewChatError::Invalid=>E::Invalid,NativeWebviewChatError::Stale=>E::Stale,NativeWebviewChatError::Unavailable=>E::Unavailable}
    }
    if let Some(error)=err.downcast_ref::<RpcError>(){
        return match error.code{-32602=>E::Invalid,-32004|-32031|-32032|-32121=>E::Stale,_=>E::Unavailable}
    }
    // Unknown/internal details never become native view data or an asserted
    // success. Do not infer classification from error-message text.
    E::Unavailable
}

struct Owned{
    scope:ReadScope,
    library:NativeWebviewLibrary,
    research:NativeWebviewResearch,
    chat:NativeWebviewChat,
    task_selection:TaskSelections,
    settings:Option<NativeAgentSettingsReadLane>,
    locale:NativeWebviewLocale,
}

/// Opaque physical roots of an already reviewed ordinary native read
/// scope. Retains only read-only directory lifetime pins and identities. Holds
/// no reader, cursor, session identifier, credentials, owner
/// grant or selected item. Not a startup review or path-based constructor.
/// The native worker retains this witness only for the same owner scope;
/// a genuine new library open/switch must use a separately reviewed
/// ReadScope. Like RootBinding, identity checks are not a hostile concurrent
/// filesystem sandbox.
pub struct NativeWebviewRootWitness{roots:NativeWebviewPhysicalRoots,_pins:Vec<std::fs::File>}
impl NativeWebviewRootWitness{
    /// Host-only same reviewed root lifetime check without constructing a
    /// new reader or selecting anything. Useful when a native UI-owner
    /// guard must be captured between background worker handshake steps.
    pub fn verify_current(&self,current:&dyn Fn()->bool)->Result<()>{
        if !current(){return Err(E::Stale)}
        self.roots.verify().map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        Ok(())
    }
    /// Trusted native owner precondition for its own explicit ordinary
    /// conversation UI action. `actual` is the native device config root,
    /// not a WebView request coordinate. A matching original physical chat
    /// catalog scope and all fixed optional plain control files must still
    /// be current. Never open, create, launch or authorize anything here.
    pub fn verify_native_chat_root(&self,actual:&std::path::Path,current:&dyn Fn()->bool)->Result<()>{
        if !current(){return Err(E::Stale)}
        self.roots.verify_native_chat_root(actual).map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        self.roots.verify_native_chat_root(actual).map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        Ok(())
    }
    /// Reconstruct fresh readers/adapters after a transient owner visibility
    /// revocation. The callback is the actual current owner/root epoch guard
    /// (not JavaScript input). A false observation or changed physical root
    /// prevents returning any replacement scope; there is no path fallback.
    pub fn reopen(&self,current:&dyn Fn()->bool,locale:NativeWebviewLocale)->Result<NativeWebviewReadDispatcher>{
        if !current(){return Err(E::Stale)}
        let scope=self.roots.reopen().map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        self.roots.verify().map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        Ok(NativeWebviewReadDispatcher::new(scope,locale))
    }
}

/// One instance is owned by one native serial worker. It cannot move a
/// cursor, project selection or issued literature row to a replacement
/// scope. Do not make a second dispatch lane over the same window or invoke
/// blocking reads from paint. The owner may rebuild only with a separately
/// reviewed current local ReadScope after retirement, or a retained exact
/// NativeWebviewRootWitness with the current same-owner guard.
pub struct NativeWebviewReadDispatcher{owned:Option<Owned>}
impl NativeWebviewReadDispatcher{
    pub fn new(scope:ReadScope,locale:NativeWebviewLocale)->Self{
        let library=NativeWebviewLibrary::new(&scope,locale);
        let research=NativeWebviewResearch::new(&scope);
        let chat=NativeWebviewChat::new(&scope);
        Self{owned:Some(Owned{scope,library,research,chat,task_selection:TaskSelections::default(),settings:None,locale})}
    }
    /// Capture exact physical root identities before retirement, only from
    /// the same currently reviewed ordinary scope. Callers must preserve
    /// the native owner/root epoch separately and discard this witness on
    /// a genuine library/config/scope switch.
    pub fn root_witness(&self,current:&dyn Fn()->bool)->Result<NativeWebviewRootWitness>{
        if !current(){return Err(E::Stale)}
        let roots=self.owned.as_ref().ok_or(E::Retired)?.scope.native_webview_physical_roots().map_err(|_|E::Unavailable)?;
        if !current(){return Err(E::Stale)}
        let pins=roots.hold_directories().map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        roots.verify().map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        Ok(NativeWebviewRootWitness{roots,_pins:pins})
    }
    /// Explicit trusted native host opt-in to the selection-receipt lane.
    /// No read JSON capability, mutation, file open or arbitrary path.
    pub fn enable_reader_selection_receipts(&mut self,current:&dyn Fn()->bool)->Result<()>{
        if !current(){return Err(E::Stale)}
        let owned=self.owned.as_mut().ok_or(E::Retired)?;
        owned.library.enable_reader_selection_receipts(&owned.scope,current).map_err(safe_error)
    }
    /// Call only on the corresponding successful LibrarySelect response.
    /// The owner must independently deliver exactly that actual response;
    /// a transport failure drops/revokes the unpresented receipt.
    pub fn take_library_selection(&mut self,current:&dyn Fn()->bool)->Option<crate::native_webview_library::NativeLibrarySelectionReceipt>{
        self.owned.as_mut()?.library.take_selection(current)
    }
    /// Trusted native worker opt-in only. No WebView capability or action
    /// changes, and re-opening a read scope always requires a new opt-in.
    pub fn enable_task_selection_receipts(&mut self,current:&dyn Fn()->bool)->Result<()>{
        if !current(){return Err(E::Stale)}
        let owned=self.owned.as_mut().ok_or(E::Retired)?;
        owned.scope.native_webview_physical_roots().map_err(|_|E::Unavailable)?;
        owned.task_selection.revoke();
        if !current(){return Err(E::Stale)}
        owned.task_selection.enabled=true;Ok(())
    }
    /// Only transfer on the matching actual successful read completion;
    /// the host must present that exact response and actual read serial.
    pub fn take_task_selection(&mut self,current:&dyn Fn()->bool)->Option<NativeWebviewTaskSelectionReceipt>{
        self.owned.as_mut()?.task_selection.take(current)
    }
    /// Explicit native owner opt-in only. The actual device settings root
    /// must also be the exact physical config already bound to this native
    /// read scope (dedicated readonly chat catalog); no additional location
    /// or mutable settings owner is inferred from a browser request. After
    /// root-witness reopening the fresh dispatcher has no attached settings
    /// lane until the native owner repeats this exact reviewed binding.
    pub fn enable_agent_settings_reads(&mut self,reviewed_config:&std::path::Path,guard:litshop_plugins::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<()>{
        self.attach_agent_settings(reviewed_config,current,||NativeAgentSettingsReadLane::open_reviewed_device(reviewed_config,guard,current))
    }
    fn attach_agent_settings(&mut self,reviewed_config:&std::path::Path,current:&dyn Fn()->bool,open:impl FnOnce()->anyhow::Result<NativeAgentSettingsReadLane>)->Result<()>{
        if !current(){return Err(E::Stale)}
        let owned=self.owned.as_mut().ok_or(E::Retired)?;
        if owned.settings.is_some(){return Err(E::Invalid)}
        let bound=owned.scope.native_webview_selected_chat_root().map_err(|_|E::Unavailable)?;
        let reviewed=RootBinding::open(reviewed_config).map_err(|_|E::Unavailable)?;
        if bound!=reviewed||!current(){return Err(E::Stale)}
        let mut lane=open().map_err(|_|E::Unavailable)?;
        if !lane.matches_reviewed_root(&bound)||owned.scope.native_webview_selected_chat_root().map_err(|_|E::Stale)?!=bound||!current(){return Err(E::Stale)}
        lane.verify_current(current).map_err(|_|E::Stale)?;
        if !current(){return Err(E::Stale)}
        owned.settings=Some(lane);Ok(())
    }
    pub fn retired(&self)->bool{self.owned.is_none()}
    pub fn retire(&mut self){drop(self.owned.take());}
    /// Body bytes must be the exact originally admitted WebView request,
    /// not a reserialization of an already lossy parsed object. This method
    /// takes &mut self for serial execution; the native host—not JavaScript—
    /// defines the scope/visibility guard and checks it again before reply.
    pub fn dispatch(&mut self,current:&dyn Fn()->bool,method:NativeWebviewMethod,route:&str,raw_body:Option<&[u8]>)->Result<Value>{
        if self.retired(){return Err(E::Retired)}
        let (route,body)=Route::parse(method,route,raw_body)?;
        if !current(){if let Some(owned)=self.owned.as_mut(){owned.library.revoke_selection();owned.task_selection.revoke();}return Err(E::Stale)} // no admitted state change
        let revoked=Cell::new(false);
        // Latch actual mid-dispatch revocation even if a misbehaving caller
        // later reports true. A cancelled admitted selection cannot survive.
        let live=||{if revoked.get(){return false}if !current(){revoked.set(true);false}else{true}};
        let outcome={
            let owned=self.owned.as_mut().ok_or(E::Retired)?;
            // Any later admitted request other than capabilities is a new
            // view action. Retire old document authority before dispatch;
            // only an actual successful select can replace it.
            if !matches!(route,Route::Capabilities){owned.library.revoke_selection();owned.task_selection.revoke();}
            let catalog=if owned.task_selection.enabled&&matches!(route,Route::Chat("chats/read")){
                CatalogPin::prepare(&owned.scope).ok()
            }else{None};
            let result=match route{
                Route::Capabilities=>owned.capabilities(&live),
                Route::AgentSettings=>owned.read_agent_settings(&live),
                Route::Library(route)=>owned.library.dispatch(&mut owned.scope,&live,route,body.as_ref()).map_err(safe_error),
                Route::Research(route)=>owned.research.dispatch(&mut owned.scope,&live,route,body.as_ref()).map_err(safe_error),
                Route::Chat(route)=>owned.chat.dispatch(&mut owned.scope,&live,route,body.as_ref()).map_err(safe_error),
                Route::Clear=>owned.clear(&live,body.as_ref()),
            };
            if result.is_ok()&&owned.task_selection.enabled&&live(){
                let receipt=match route{
                    Route::Research(route)=>owned.research.native_task_selection(&owned.scope,&live,route).ok().flatten()
                        .and_then(|(target,root)|NativeWebviewTaskSelectionReceipt::capture_project(&owned.scope,target,root,&live).ok()),
                    Route::Chat("chats/read")=>catalog.and_then(|pin|owned.chat.native_task_selection()
                        .and_then(|row|pin.capture(&owned.scope,row,&live).ok())),
                    _=>None,
                };
                if let Some(receipt)=receipt{owned.task_selection.offer(receipt)}
            }
            result
        };
        // If an admitted job lost its lifetime at any observed point, drop
        // the one owned scope (and all held progress views/cursors) instead of
        // attempting a new read/release under false authority. No reply.
        if !live(){self.retire();return Err(E::Retired)}
        let outcome=outcome.and_then(|value|{
            if serde_json::to_vec(&value).map_err(|_|E::Unavailable)?.len()>MAX_RESPONSE{Err(E::Unavailable)}else{Ok(value)}
        });
        if !live(){self.retire();return Err(E::Retired)}
        if outcome.is_err(){if let Some(owned)=self.owned.as_mut(){owned.library.revoke_selection();owned.task_selection.revoke();}}
        outcome
    }
}
impl Owned{
    fn read_agent_settings(&mut self,current:&dyn Fn()->bool)->Result<Value>{
        let bound=self.scope.native_webview_selected_chat_root().map_err(|_|E::Unavailable)?;
        let lane=self.settings.as_mut().ok_or(E::Unavailable)?;
        if !lane.matches_reviewed_root(&bound)||!current(){lane.retire();return Err(E::Stale)}
        let locale=match self.locale{NativeWebviewLocale::ZhCn=>"zh-CN",NativeWebviewLocale::EnUs=>"en-US"};
        let value=lane.read(locale,current).map_err(|_|E::Unavailable)?;
        if self.scope.native_webview_selected_chat_root().map_err(|_|E::Stale)?!=bound||!current(){lane.retire();return Err(E::Stale)}
        Ok(value)
    }
    fn clear(&mut self,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let map=body.and_then(Value::as_object).ok_or(E::Invalid)?;
        if map.len()!=1{return Err(E::Invalid)}
        match map.get("view").and_then(Value::as_str){
            Some("library")=>self.library.clear(&mut self.scope,current).map_err(safe_error),
            Some("research")=>{
                // Same original preview mode clear: drop conversation-issued
                // rows/cursors and the independently selected project view,
                // never a persisted conversation, draft or workspace.
                self.chat.clear(&mut self.scope,current).map_err(safe_error)?;
                self.research.clear(&mut self.scope,current).map_err(safe_error)
            },
            _=>Err(E::Invalid),
        }
    }
    fn capabilities(&mut self,current:&dyn Fn()->bool)->Result<Value>{
        if !current(){return Err(E::Stale)}
        let Reply::Capabilities(c)=self.scope.dispatch_native_webview_read(NativeWebviewRead::Capabilities).map_err(|_|E::Unavailable)? else{return Err(E::Unavailable)};
        if !current(){return Err(E::Stale)}
        if !c.library_read||c.mutation||c.independent_chat_create||c.independent_agent_runtime
            ||c.native_research_owner||c.native_independent_agent_owner||c.agent_settings_owner
            ||c.inbound_mcp_owner||c.research_archive_owner||c.synthetic_agent_runtime{
            return Err(E::Unavailable)
        }
        let research=self.research.capabilities(&mut self.scope,current).map_err(safe_error)?;
        let r=research.as_object().ok_or(E::Unavailable)?;
        let ready=c.research_read&&c.research_progress&&!c.research_progress_session.is_empty();
        if r.get("researchProgress").and_then(Value::as_bool)!=Some(ready){return Err(E::Unavailable)}
        let flags=[
            ("researchTaskDetails",ready),
            ("researchProgressEvents",ready&&c.research_progress_events),
            ("researchCoordinatorProgress",ready&&c.research_coordinator_progress),
            ("researchCoordinatorHistory",ready&&c.research_coordinator_progress&&c.research_coordinator_history),
            ("researchTaskHistory",ready&&c.research_task_history),
            ("researchEvidence",ready&&c.research_evidence),
            ("researchHandoffHistory",ready&&c.research_handoff_history),
            ("researchBoardSignals",ready&&c.research_board_signals&&c.research_handoff_history&&c.research_progress_events),
            ("researchProgressCoordinatorEvents",ready&&c.research_progress_events&&c.research_coordinator_progress&&c.research_progress_coordinator_events),
        ];
        if r.keys().any(|k|k!="researchProgress"&&!flags.iter().any(|(name,_)|*name==k)){return Err(E::Unavailable)}
        let mut base=json!({"version":1,"readOnly":true,"library":true,"libraryPagination":true,"libraryTree":true,"researchProgress":ready});
        if ready{base["researchPagination"]=json!(true)}
        if let Some(lane)=self.settings.as_mut(){
            let bound=self.scope.native_webview_selected_chat_root().ok();
            if bound.as_ref().is_some_and(|root|lane.matches_reviewed_root(root))&&lane.verify_current(current).is_ok(){
                base["agentSettingsRead"]=json!(true);
            }else{lane.retire();}
        }
        if c.sealed_research_result_list{base["sealedResearchResultList"]=json!(true)}
        for (flag,supported) in flags{
            if let Some(v)=r.get(flag){
                if v.as_bool()!=Some(true)||!supported{return Err(E::Unavailable)}
                base[flag]=json!(true);
            }
        }
        let chat=self.chat.capabilities(&mut self.scope,current).map_err(safe_error)?;
        let chat=chat.as_object().ok_or(E::Unavailable)?;
        if c.independent_chat_read{
            if chat.len()!=1||chat.get("independentChatRead").and_then(Value::as_bool)!=Some(true){return Err(E::Unavailable)}
            base["independentChatRead"]=json!(true);
        }else if !chat.is_empty(){return Err(E::Unavailable)}
        // Never emit a capability for merely existing domain plumbing if
        // its corresponding native route/owner isn't actually implemented.
        Ok(base)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::Library;
    use litshop_research::{study_project::StudyProject,study_scheduler::{StudyStore,TaskSpec}};

    #[test]
    fn native_webview_dispatch_chat_root_witness_exact_reviewed_config_without_creation()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("litshop");let unrelated=base.join("other");
        drop(Library::open(&library)?);std::fs::create_dir(&config)?;std::fs::create_dir(&unrelated)?;
        let absent=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?,NativeWebviewLocale::EnUs).root_witness(&||true)?;
        assert_eq!(absent.verify_native_chat_root(&config,&||true),Err(E::Stale));
        let d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::EnUs);
        let witness=d.root_witness(&||true)?;
        assert_eq!(witness.verify_native_chat_root(&unrelated,&||true),Err(E::Stale));
        assert_eq!(witness.verify_native_chat_root(&config,&||false),Err(E::Stale));
        let calls=Cell::new(0);let revoke=||{let n=calls.get();calls.set(n+1);n==0};
        assert_eq!(witness.verify_native_chat_root(&config,&revoke),Err(E::Stale));
        witness.verify_native_chat_root(&config,&||true)?;
        assert_eq!(std::fs::read_dir(&config)?.count(),0,"Precondition must never initialize the catalog");
        // Authorized fixture writer creates real catalog storage separately;
        // a same physical directory is still admitted, no row inspected.
        let db=config.join("research-chats.sqlite3");drop(litshop_research::agent_chat_catalog::ChatCatalog::open(&db)?);
        let before=std::fs::read(&db)?;let count=std::fs::read_dir(&config)?.count();
        witness.verify_native_chat_root(&config,&||true)?;
        assert_eq!(std::fs::read(&db)?,before);assert_eq!(std::fs::read_dir(&config)?.count(),count);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_chat_root_witness_denies_link_and_replacement_controls()->anyhow::Result<()>{
        use std::os::unix::fs::symlink;
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("litshop");drop(Library::open(&library)?);std::fs::create_dir(&config)?;
        let d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::EnUs);
        let witness=d.root_witness(&||true)?;let outside=base.join("external");std::fs::write(&outside,b"unchanged")?;
        for leaf in ["research-chats.sqlite3","research-chats.sqlite3-wal","research-chats.sqlite3-shm","research-chats.sqlite3-journal"]{
            let path=config.join(leaf);symlink(&outside,&path)?;
            assert_eq!(witness.verify_native_chat_root(&config,&||true),Err(E::Stale),"{leaf}");
            assert!(std::fs::symlink_metadata(&path)?.file_type().is_symlink());std::fs::remove_file(&path)?;
        }
        let path=config.join("research-chats.sqlite3");std::fs::hard_link(&outside,&path)?;
        assert_eq!(witness.verify_native_chat_root(&config,&||true),Err(E::Stale));std::fs::remove_file(&path)?;
        assert_eq!(std::fs::read(&outside)?,b"unchanged");
        std::fs::rename(&config,base.join("old-config"))?;std::fs::create_dir(&config)?;
        assert_eq!(witness.verify_native_chat_root(&config,&||true),Err(E::Stale));
        assert_eq!(std::fs::read_dir(&config)?.count(),0);
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_agent_settings_actual_read_lane_exact_shared_root()->anyhow::Result<()>{
        use litshop_plugins::{agent_profiles::{AgentProfile,AgentRegistry},execution_result_guard::ResultGuard,
            mcp_presets::{McpPreset,McpPresetStore},mcp_client::McpProtocol};
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("litshop");let unrelated=base.join("unrelated");
        drop(Library::open(&library)?);std::fs::create_dir(&config)?;std::fs::create_dir(&unrelated)?;
        let registry=config.join("agent-profiles.json");let mut profiles=AgentRegistry::default();
        profiles.insert(AgentProfile::new("Actual saved profile".into(),config.join("private-executable"))?)?;profiles.save(&registry)?;
        let presets_path=config.join("outbound-mcp-presets.json");let mut presets=McpPresetStore::load(&presets_path)?;
        presets.insert(McpPreset::new("private-id","Actual saved connector","https://example.com/mcp",McpProtocol::V2025_11_25)?)?;presets.save()?;
        let before=std::fs::read(&registry)?;let mcp_before=std::fs::read(&presets_path)?;let file_count=std::fs::read_dir(&config)?.count();
        let guard=ResultGuard::default();let opened=Cell::new(0);
        let open=||{opened.set(opened.get()+1);NativeAgentSettingsReadLane::open_fixture(&config,&registry,guard.clone(),&||true)};
        let mut plain=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?,NativeWebviewLocale::EnUs);
        assert!(get(&mut plain,"capabilities")?.get("agentSettingsRead").is_none());
        assert_eq!(get(&mut plain,"agent/settings"),Err(E::Unavailable));
        assert_eq!(plain.attach_agent_settings(&config,&||true,open),Err(E::Unavailable));assert_eq!(opened.get(),0);
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::ZhCn);
        assert!(get(&mut d,"capabilities")?.get("agentSettingsRead").is_none());
        assert_eq!(d.attach_agent_settings(&unrelated,&||true,open),Err(E::Stale));assert_eq!(opened.get(),0);
        assert_eq!(d.attach_agent_settings(&config,&||false,open),Err(E::Stale));assert_eq!(opened.get(),0);
        d.attach_agent_settings(&config,&||true,open)?;assert_eq!(opened.get(),1);
        assert_eq!(d.attach_agent_settings(&config,&||true,open),Err(E::Invalid));assert_eq!(opened.get(),1);
        assert_eq!(get(&mut d,"capabilities")?["agentSettingsRead"],true);
        assert_eq!(d.dispatch(&||true,NativeWebviewMethod::Get,"agent/settings",Some(b"{}")),Err(E::Invalid));
        assert_eq!(post(&mut d,"agent/settings",json!({})),Err(E::Invalid));assert_eq!(post(&mut d,"agent/settings/update",json!({})),Err(E::Unsupported));
        let first=get(&mut d,"agent/settings")?;let next=get(&mut d,"agent/settings")?;
        assert_eq!(first["locale"],"zh-CN");assert_eq!(first["revision"],1);assert_eq!(next["revision"],2);assert_ne!(first["viewId"],next["viewId"]);
        assert_eq!(first["profiles"][0]["name"],"Actual saved profile");
        assert_eq!(first["mcpPresets"],json!([{"name":"Actual saved connector","kind":"outbound","state":"saved"}]));
        assert!(first["capabilities"].as_object().unwrap().values().all(|v|v==false));
        for hidden in ["private-id","example.com","private-executable"]{assert!(!first.to_string().contains(hidden));}
        assert_eq!(std::fs::read(&registry)?,before);assert_eq!(std::fs::read(&presets_path)?,mcp_before);assert_eq!(std::fs::read_dir(&config)?.count(),file_count);
        // Actual managed matcher guards the optional saved MCP projection,
        // but this lane remains purely read-only and no connection starts.
        guard.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(b"Actual saved connector".len()).any(|v|v==b"Actual saved connector")));
        let guarded=get(&mut d,"agent/settings")?;assert!(guarded.get("mcpPresets").is_none());assert_eq!(guarded["profiles"][0]["name"],"Actual saved profile");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_agent_settings_retirement_rebind_requires_same_config()->anyhow::Result<()>{
        use litshop_plugins::execution_result_guard::ResultGuard;
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("litshop");drop(Library::open(&library)?);std::fs::create_dir(&config)?;
        let registry=config.join("agent-profiles.json");let guard=ResultGuard::default();
        let open=||NativeAgentSettingsReadLane::open_fixture(&config,&registry,guard.clone(),&||true);
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::EnUs);
        d.attach_agent_settings(&config,&||true,open)?;
        let witness=d.root_witness(&||true)?;
        witness.verify_current(&||true)?;assert_eq!(witness.verify_current(&||false),Err(E::Stale));
        assert_eq!(get(&mut d,"capabilities")?["agentSettingsRead"],true);
        let checks=Cell::new(0);let revoke=||{let n=checks.get();checks.set(n+1);n<2};
        assert_eq!(d.dispatch(&revoke,NativeWebviewMethod::Get,"agent/settings",None),Err(E::Retired));assert!(d.retired());
        let mut fresh=witness.reopen(&||true,NativeWebviewLocale::EnUs)?;
        assert!(get(&mut fresh,"capabilities")?.get("agentSettingsRead").is_none());
        assert_eq!(get(&mut fresh,"agent/settings"),Err(E::Unavailable));
        fresh.attach_agent_settings(&config,&||true,open)?;assert_eq!(get(&mut fresh,"agent/settings")?["revision"],1);
        // Physical identity replacement defeats both the current lane and
        // any attempt to use the old retained view's same-path witness.
        std::fs::rename(&config,base.join("old-config"))?;std::fs::create_dir(&config)?;
        assert!(get(&mut fresh,"agent/settings").is_err());fresh.retire();
        assert_eq!(witness.verify_current(&||true),Err(E::Stale));
        assert!(matches!(witness.reopen(&||true,NativeWebviewLocale::EnUs),Err(E::Stale)));
        assert_eq!(std::fs::read_dir(&config)?.count(),0);
        Ok(())
    }

    #[test]
    fn native_collection_tree_exact_counts_occurrences_and_scope_fences()->anyhow::Result<()>{
        use litshop_core::{CollectionDefinition,Metadata,collection_membership_key};
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");
        let mut lib=Library::open(&root)?;
        let original=lib.organization()?.snapshot();let mut desired=original.clone();
        let parent=uuid::Uuid::new_v4().to_string();let child=uuid::Uuid::new_v4().to_string();
        let dead=uuid::Uuid::new_v4().to_string();
        desired.collections.push(CollectionDefinition{id:parent.clone(),parent_id:None,name:"A Root".into(),deleted:false});
        desired.collections.push(CollectionDefinition{id:child.clone(),parent_id:Some(parent.clone()),name:"Nested".into(),deleted:false});
        desired.collections.push(CollectionDefinition{id:dead.clone(),parent_id:None,name:"Deleted collection".into(),deleted:true});
        for i in 0..129{desired.collections.push(CollectionDefinition{id:uuid::Uuid::new_v4().to_string(),parent_id:None,name:format!("Z {i:03}"),deleted:false});}
        lib.apply_organization_snapshot(&original,&desired)?;
        let pkey=collection_membership_key(&parent)?;let ckey=collection_membership_key(&child)?;let dkey=collection_membership_key(&dead)?;
        let mut members=Vec::new();
        for n in 0..66{
            let mut collections=vec![pkey.clone()];if n==0{collections.push(ckey.clone());}
            let item=lib.create_with_metadata(&format!("Classified {n:03}"),Metadata{collections,..Default::default()})?;
            members.push(item);
        }
        let unfiled=lib.create("Unfiled")?;
        let legacy=lib.create_with_metadata("Legacy",Metadata{collections:vec!["legacy collection label".into()],..Default::default()})?;
        let orphan=lib.create_with_metadata("Orphan",Metadata{collections:vec![dkey],..Default::default()})?;
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        d.enable_reader_selection_receipts(&||true)?;
        let caps=get(&mut d,"capabilities")?;assert_eq!(caps["libraryTree"],true);
        let first=get(&mut d,"library/tree")?;assert_eq!(first["total"],69);assert_eq!(first["unclassified"],3);
        let rows=first["collections"].as_array().unwrap();assert_eq!(rows.len(),128);assert_eq!(rows[0]["id"],parent);
        assert!(!rows.iter().any(|x|x["id"]==child||x["id"]==dead));assert_eq!(first["hasMore"],true);
        let token=first["nextToken"].as_str().unwrap().to_owned();
        let tree_owner=first["treeOwner"].as_str().unwrap().to_owned();let org_revision=first["organizationRevision"].as_str().unwrap().to_owned();
        let req=|collection:&str|json!({"treeOwner":tree_owner,"organizationRevision":org_revision,"collection":collection});
        assert_eq!(post(&mut d,"library/collection",req(&child)),Err(E::Stale));
        assert_eq!(post(&mut d,"library/collection",req(&dead)),Err(E::Stale));
        let mut other=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        assert_eq!(post(&mut other,"library/collection",req(&parent)),Err(E::Stale));
        assert_eq!(post(&mut other,"library/tree/page",json!({"token":token})),Err(E::Stale));
        let last=post(&mut d,"library/tree/page",json!({"token":token}))?;
        let rows=last["collections"].as_array().unwrap();assert_eq!(rows.len(),3);
        assert_eq!(rows.last().unwrap()["id"],child);assert_eq!(rows.last().unwrap()["parentId"],parent);assert_eq!(last["hasMore"],false);
        assert_eq!(last["total"],69);assert_eq!(last["unclassified"],3);
        assert!(!last.to_string().contains(root.to_str().unwrap()));
        assert_eq!(post(&mut d,"library/collection",json!({"treeOwner":tree_owner,"organizationRevision":org_revision,"collection":parent,"path":"outside"})),Err(E::Invalid));
        let page=post(&mut d,"library/collection",req(&parent))?;
        assert_eq!(page["items"].as_array().unwrap().len(),64);let page_token=page["nextToken"].as_str().unwrap().to_owned();
        assert_ne!(page_token,token);let prior=&page["items"][0];
        let end=post(&mut d,"library/collection/page",json!({"token":page_token}))?;
        assert_eq!(end["items"].as_array().unwrap().len(),2);assert_eq!(end["hasMore"],false);
        assert_eq!(post(&mut d,"library/select",json!({"itemId":prior["id"],"revision":prior["revision"]})),Err(E::Stale));
        let new=&end["items"][0];
        assert!(post(&mut d,"library/select",json!({"itemId":new["id"],"revision":new["revision"]})).is_ok());
        assert_eq!(post(&mut d,"library/collection/page",json!({"token":page_token})),Err(E::Stale));
        let nested=post(&mut d,"library/collection",req(&child))?;
        assert_eq!(nested["items"].as_array().unwrap().len(),1);assert_eq!(nested["items"][0]["id"],members[0]);
        let unknown=post(&mut d,"library/collection",req("unclassified"))?;
        let actual:std::collections::BTreeSet<_>=unknown["items"].as_array().unwrap().iter().map(|row|row["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(actual,[unfiled.clone(),legacy,orphan].into_iter().collect());
        let selected=&unknown["items"][0];
        post(&mut d,"library/select",json!({"itemId":selected["id"],"revision":selected["revision"]}))?;
        let receipt=d.take_library_selection(&||true).expect("actual collection selection receipt");
        // Actual live membership updates invalidate held organization/index
        // snapshots and row authority, even without a collection rename.
        lib.set_collection_membership(&unfiled,lib.load(&unfiled)?.revision,&parent,true)?;
        assert!(receipt.claim(&root).is_err());
        assert_eq!(post(&mut d,"library/collection",req("unclassified")),Err(E::Stale));
        let fresh=get(&mut d,"library/tree")?;assert_eq!(fresh["total"],69);assert_eq!(fresh["unclassified"],2);
        assert_ne!(fresh["treeOwner"],tree_owner);
        let fresh_members=post(&mut d,"library/collection",json!({"treeOwner":fresh["treeOwner"],"organizationRevision":fresh["organizationRevision"],"collection":"unclassified"}))?;
        let row=&fresh_members["items"][0];
        post(&mut d,"library/select",json!({"itemId":row["id"],"revision":row["revision"]}))?;
        let admitted=d.take_library_selection(&||true).expect("fresh collection receipt").claim(&root)?;
        admitted.verify_library(&root)?;
        lib.rename_collection(lib.organization()?.revision,&parent,"Renamed root")?;
        assert!(admitted.verify_library(&root).is_err());
        assert_eq!(post(&mut d,"library/tree/page",json!({"token":token})),Err(E::Stale));
        assert_eq!(post(&mut d,"library/collection",req(&parent)),Err(E::Stale));
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_index_pages_actual_library_and_research_beyond_first_sixty_four()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let studies=base.join("studies");
        let mut writer=Library::open(&library)?;
        let mut books=std::collections::BTreeMap::new();let mut projects=std::collections::BTreeMap::new();
        for i in 0..66{
            let id=writer.create(&format!("Actual paper {i:03}"))?;books.insert(id.clone(),writer.load(&id)?.revision.to_string());
            let project=StudyProject::create(&studies,&library,&format!("Research {i:03}"),"Actual reviewed project")?;
            let snap=project.snapshot()?;projects.insert(snap.id,snap.generation.to_string());
        }
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,Some(&studies))?,NativeWebviewLocale::EnUs);
        d.enable_reader_selection_receipts(&||true)?;d.enable_task_selection_receipts(&||true)?;
        let caps=get(&mut d,"capabilities")?;assert_eq!(caps["libraryPagination"],true);assert_eq!(caps["researchPagination"],true);
        let first=get(&mut d,"library")?;let list=first["items"].as_array().unwrap();
        assert_eq!(list.len(),64);assert_eq!(first["hasMore"],true);let token=first["nextToken"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(token).is_ok());
        let pfirst=get(&mut d,"research")?;let plist=pfirst["projects"].as_array().unwrap();
        assert_eq!(plist.len(),64);let ptoken=pfirst["nextToken"].as_str().unwrap();assert_eq!(pfirst["hasMore"],true);
        assert_ne!(token,ptoken);
        // Different scope or index/type cannot redeem a token. Invalid
        // token does not consume the actually issued one.
        assert_eq!(post(&mut d,"research/page",json!({"token":token})),Err(E::Stale));
        assert_eq!(post(&mut d,"library/page",json!({"token":ptoken})),Err(E::Stale));
        assert_eq!(post(&mut d,"library/page",json!({"token":token,"after":"arbitrary"})),Err(E::Invalid));
        let mut other=NativeWebviewReadDispatcher::new(ReadScope::open(&library,Some(&studies))?,NativeWebviewLocale::EnUs);
        assert_eq!(post(&mut other,"library/page",json!({"token":token})),Err(E::Stale));
        let previous=&list[0];let prior=json!({"itemId":previous["id"],"revision":previous["revision"]});
        post(&mut d,"library/select",prior.clone())?;let old=d.take_library_selection(&||true).unwrap();
        let next=post(&mut d,"library/page",json!({"token":token}))?;
        assert_eq!(next["items"].as_array().unwrap().len(),2);assert_eq!(next["hasMore"],false);assert!(next.get("nextToken").is_none());
        assert!(old.verify_current(&library).is_err());assert_eq!(post(&mut d,"library/select",prior),Err(E::Stale));
        assert_eq!(post(&mut d,"library/page",json!({"token":token})),Err(E::Stale));
        let mut seen=std::collections::BTreeMap::new();
        for item in list.iter().chain(next["items"].as_array().unwrap()){
            assert!(seen.insert(item["id"].as_str().unwrap().to_owned(),item["revision"].as_str().unwrap().to_owned()).is_none());
        }
        assert_eq!(seen,books);
        let item=&next["items"][1];let detail=post(&mut d,"library/select",json!({"itemId":item["id"],"revision":item["revision"]}))?;
        assert_eq!(detail["snapshot"]["selectedItemId"],item["id"]);
        let previous=&plist[0];let prior=json!({"projectId":previous["id"],"generation":previous["generation"]});
        post(&mut d,"research/select",prior.clone())?;
        let pnext=post(&mut d,"research/page",json!({"token":ptoken}))?;
        assert_eq!(pnext["projects"].as_array().unwrap().len(),2);assert_eq!(pnext["hasMore"],false);assert!(pnext.get("nextToken").is_none());
        assert_eq!(post(&mut d,"research/select",prior),Err(E::Stale));
        assert_eq!(post(&mut d,"research/page",json!({"token":ptoken})),Err(E::Stale));
        let mut seen=std::collections::BTreeMap::new();
        for p in plist.iter().chain(pnext["projects"].as_array().unwrap()){
            assert!(seen.insert(p["id"].as_str().unwrap().to_owned(),p["generation"].as_str().unwrap().to_owned()).is_none());
        }
        assert_eq!(seen,projects);
        let p=&pnext["projects"][1];let selected=post(&mut d,"research/select",json!({"projectId":p["id"],"generation":p["generation"]}))?;
        assert_eq!(selected["snapshot"]["projectId"],p["id"]);
        // Clear or replace a root listing, or retire the owner; never reuse
        // the old opaque cursor or carry a previous-page selection over.
        let renewed=get(&mut d,"library")?;let token=renewed["nextToken"].as_str().unwrap();
        post(&mut d,"clear",json!({"view":"library"}))?;assert_eq!(post(&mut d,"library/page",json!({"token":token})),Err(E::Stale));
        let renewed=get(&mut d,"research")?;let token=renewed["nextToken"].as_str().unwrap();
        post(&mut d,"clear",json!({"view":"research"}))?;assert_eq!(post(&mut d,"research/page",json!({"token":token})),Err(E::Stale));
        let mut library_only=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?,NativeWebviewLocale::EnUs);
        assert!(get(&mut library_only,"capabilities")?.get("researchPagination").is_none());
        assert_eq!(get(&mut library_only,"research")?,json!({"projects":[],"hasMore":false}));
        Ok(())
    }
    #[test]
    fn native_webview_dispatch_index_cursor_expiry_and_one_use(){
        let mut slot=Some(NativeIndexCursor::new(17u64));let token=slot.as_ref().unwrap().token().to_owned();
        assert!(NativeIndexCursor::consume(&mut slot,"other").is_none());
        assert_eq!(NativeIndexCursor::consume(&mut slot,&token),Some(17));assert!(NativeIndexCursor::consume(&mut slot,&token).is_none());
        let mut expired=NativeIndexCursor::new(19u64);let token=expired.token().to_owned();
        expired.issued=std::time::Instant::now()-std::time::Duration::from_secs(301);let mut slot=Some(expired);
        assert!(NativeIndexCursor::consume(&mut slot,&token).is_none());assert!(slot.is_none());
    }

    #[test]
    fn native_webview_dispatch_raw_flat_json_rejects_duplicate_utf8_and_method_alias()->anyhow::Result<()>{
        assert_eq!(flat_object(br#" {"id":"a","offset":0,"escaped":"\u4e2d"} "#)?,json!({"id":"a","offset":0,"escaped":"中"}));
        for bad in [br#"{"view":"library","view":"research"}"#.as_slice(),
            br#"{"view":"library","\u0076iew":"research"}"#,br#"{"a":[1]}"#,br#"{"a":{}}"#,
            br#"{"a":true}"#,br#"{"a":null}"#,br#"{"a":1.0}"#,br#"{"a":1e0}"#,br#"{"a":-0}"#,
            br#"{"a":01}"#,br#"{"a":9007199254740992}"#,br#"{"a":"\u0000"}"#,br#"{"a":1,}"#,
            br#"{"a":1} {}"#,br#"["a"]"#,b"{\"a\":\"\xff\"}",b"{}",b""
        ]{
            if bad==b"{}"{assert!(flat_object(bad).is_ok())}else{assert_eq!(flat_object(bad),Err(E::Invalid));}
        }
        assert_eq!(flat_object(&vec![b' ';MAX_BODY+1]),Err(E::Invalid));
        assert!(matches!(Route::parse(NativeWebviewMethod::Post,"library",Some(b"{}")),Err(E::Invalid)));
        assert!(matches!(Route::parse(NativeWebviewMethod::Get,"library",Some(b"")),Err(E::Invalid)));
        assert!(matches!(Route::parse(NativeWebviewMethod::Get,"/api/preview/library",None),Err(E::Unsupported)));
        assert!(matches!(Route::parse(NativeWebviewMethod::Post,"research/task/../select",Some(b"{}")),Err(E::Unsupported)));
        assert!(matches!(Route::parse(NativeWebviewMethod::Post,"library/select",None),Err(E::Invalid)));
        Ok(())
    }
    fn post(d:&mut NativeWebviewReadDispatcher,route:&str,body:Value)->Result<Value>{
        let raw=serde_json::to_vec(&body).map_err(|_|E::Invalid)?;
        d.dispatch(&||true,NativeWebviewMethod::Post,route,Some(&raw))
    }
    fn get(d:&mut NativeWebviewReadDispatcher,route:&str)->Result<Value>{d.dispatch(&||true,NativeWebviewMethod::Get,route,None)}

    #[test]
    fn native_webview_reader_selection_receipt_tracks_real_scope_and_retires_on_next_view()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let root=base.join("library");let foreign=base.join("foreign");let mut writer=Library::open(&root)?;
        let mut other=Library::open(&foreign)?;other.create("Other library")?;
        let a=writer.create("Exact selected document")?;let b=writer.create("Different document")?;
        let md=base.join("actual.md");std::fs::write(&md,b"# Actual document")?;writer.add_attachment(&a,&md)?;
        let rev=writer.load(&a)?.revision;let other_rev=writer.load(&b)?.revision;
        let a_query=json!({"itemId":a,"revision":rev.to_string()});
        let b_query=json!({"itemId":b,"revision":other_rev.to_string()});
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        get(&mut d,"library")?;post(&mut d,"library/select",a_query.clone())?;
        assert!(d.take_library_selection(&||true).is_none()); // ordinary read never opts in
        d.enable_reader_selection_receipts(&||true)?;
        let detail=post(&mut d,"library/select",a_query.clone())?;
        assert!(detail["snapshot"].get("nativeReader").is_none()); // no JSON grant
        let receipt=d.take_library_selection(&||true).unwrap();
        assert_eq!(receipt.item_id(),a);assert_eq!(receipt.item_revision(),rev);
        assert_eq!(receipt.attachment_count(),1);assert_eq!(Some(receipt.read_view_revision()),detail["snapshot"]["viewRevision"].as_u64());
        receipt.verify_current(&root)?;
        assert!(receipt.verify_current(&foreign).is_err());
        assert!(d.take_library_selection(&||true).is_none());
        // The originally presented first row no longer authorizes opening
        // after an actual successful different selection, even before its
        // attachment aliases are refreshed in the native shell.
        post(&mut d,"library/select",b_query.clone())?;
        assert!(receipt.claim(&root).is_err());
        let newer=d.take_library_selection(&||true).unwrap();
        assert_eq!(newer.item_id(),b);assert_eq!(newer.attachment_count(),0);
        let adopted=newer.claim(&root)?;adopted.verify_library(&root)?;
        assert_eq!(adopted.item_id(),b);assert!(adopted.verify_library(&foreign).is_err());
        assert!(d.take_library_selection(&||true).is_none());
        post(&mut d,"library/select",a_query.clone())?;
        let old=d.take_library_selection(&||true).unwrap();
        // Same title/row and same physical library do not revive a retired
        // selection. A fresh successful read gets its own receipt.
        get(&mut d,"library")?;assert!(old.verify_current(&root).is_err());
        post(&mut d,"library/select",a_query.clone())?;
        let old=d.take_library_selection(&||true).unwrap();
        post(&mut d,"clear",json!({"view":"library"}))?;
        assert!(old.claim(&root).is_err());
        assert!(post(&mut d,"library/select",a_query.clone()).is_err());
        assert!(d.take_library_selection(&||true).is_none());
        get(&mut d,"library")?;post(&mut d,"library/select",a_query.clone())?;
        let old=d.take_library_selection(&||true).unwrap();d.retire();
        assert!(old.verify_current(&root).is_err());
        assert_eq!(writer.load(&a)?.revision,rev);assert_eq!(writer.load(&a)?.attachments.len(),1);
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_actual_same_scope_library_research_clear_and_honest_capabilities()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;let lib=base.join("library");
        let mut writer=Library::open(&lib)?;let a=writer.create("Actual paper")?;
        let revision=writer.load(&a)?.revision.to_string();
        let studies=base.join("studies");
        let project=StudyProject::create(&studies,&lib,"Actual study","PRIVATE_GOAL")?;
        let p=project.snapshot()?;let schedule=project.root().join("schedule");
        std::fs::create_dir(&schedule)?;let mut store=StudyStore::create(&schedule,"Actual tasks","PRIVATE_PROMPT")?;
        let task=store.add_task(TaskSpec{title:"Read evidence".into(),prompt:"PRIVATE_BODY".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
        let head=store.snapshot()?.revision;
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&lib,Some(&studies))?,NativeWebviewLocale::ZhCn);
        let c=get(&mut d,"capabilities")?;
        assert_eq!(c["version"],1);assert_eq!(c["readOnly"],true);assert_eq!(c["library"],true);assert_eq!(c["researchProgress"],true);
        assert_eq!(c["researchProgressEvents"],true);assert_eq!(c["researchBoardSignals"],true);
        for absent in ["independentChatRead","independentChatCreate","researchCoordinatorHistory","researchTaskHistory","mutation","ownerSession","researchProgressSession"]{assert!(c.get(absent).is_none(),"{absent}");}
        assert!(matches!(get(&mut d,"chats"),Err(E::Unavailable)));
        assert!(matches!(post(&mut d,"chats/create",json!({"chatId":a})),Err(E::Unsupported)));
        assert_eq!(get(&mut d,"library")?["items"][0]["id"],a);
        let l=post(&mut d,"library/select",json!({"itemId":a,"revision":revision}))?;
        assert_eq!(l["snapshot"]["selectedItemId"],a);
        assert_eq!(get(&mut d,"research")?["projects"][0]["id"],p.id);
        let r=post(&mut d,"research/select",json!({"projectId":p.id,"generation":p.generation.to_string()}))?;
        let board=&r["snapshot"];assert_eq!(board["taskId"],p.id);let view=board["revision"].as_u64().unwrap();
        assert_eq!(view,head);
        assert_eq!(board["progress"]["tasks"][0]["id"],task);
        let batch=post(&mut d,"research/events",json!({"projectId":p.id,"generation":p.generation.to_string(),"revision":view,"afterSequence":"0"}))?;
        assert_eq!(batch["highWaterSequence"],head.to_string());
        assert!(!batch["events"].as_array().unwrap().is_empty());assert_eq!(batch["signals"],json!([]));
        // Explicit library clear cannot release the independently selected
        // research scope, and neither clear is a data mutation.
        assert_eq!(post(&mut d,"clear",json!({"view":"library"}))?,json!({"ok":true}));
        assert!(matches!(post(&mut d,"library/select",json!({"itemId":a,"revision":revision})),Err(E::Stale)));
        let child=post(&mut d,"research/task",json!({"projectId":p.id,"taskId":task,"revision":view}))?;
        assert_eq!(child["snapshot"]["taskId"],task);
        assert_eq!(post(&mut d,"clear",json!({"view":"research"}))?,json!({"ok":true}));
        assert!(post(&mut d,"research/task",json!({"projectId":p.id,"taskId":task,"revision":view})).is_err());
        assert_eq!(get(&mut d,"library")?["items"][0]["revision"],revision);
        assert_eq!(writer.load(&a)?.revision.to_string(),revision);assert_eq!(store.snapshot()?.revision,head);
        assert!(!r.to_string().contains("PRIVATE_")&&!child.to_string().contains("PRIVATE_"));
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_pre_admission_stale_preserves_state_admitted_revocation_retires_once()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut writer=Library::open(&root)?;
        let a=writer.create("Actual metadata")?;let rev=writer.load(&a)?.revision.to_string();
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        let c=get(&mut d,"capabilities")?;assert_eq!(c["researchProgress"],false);
        assert!(c.get("researchProgressEvents").is_none()&&c.get("researchTaskDetails").is_none());
        get(&mut d,"library")?;
        let query=json!({"itemId":a,"revision":rev});
        // A malformed duplicate request cannot replace a visible selection.
        let dup=format!(r#"{{"itemId":"{}","revision":"{}","revision":"0"}}"#,a,rev);
        assert_eq!(d.dispatch(&||true,NativeWebviewMethod::Post,"library/select",Some(dup.as_bytes())),Err(E::Invalid));
        assert_eq!(d.dispatch(&||false,NativeWebviewMethod::Get,"library",None),Err(E::Stale));
        assert!(!d.retired());assert!(post(&mut d,"library/select",query.clone()).is_ok());
        // Initial owner admission + first adapter guard true, then revoke.
        // A later true from this fixture cannot resurrect the old scope.
        let calls=Cell::new(0);let current=||{let n=calls.get();calls.set(n+1);n!=2};
        assert_eq!(d.dispatch(&current,NativeWebviewMethod::Get,"library",None),Err(E::Retired));
        assert!(d.retired());assert_eq!(get(&mut d,"library"),Err(E::Retired));
        let mut fresh=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        assert!(matches!(post(&mut fresh,"library/select",query.clone()),Err(E::Stale)));
        get(&mut fresh,"library")?;assert!(post(&mut fresh,"library/select",query).is_ok());
        fresh.retire();assert_eq!(get(&mut fresh,"capabilities"),Err(E::Retired));
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_retained_root_witness_reopens_fresh_after_admitted_revocation()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let studies=base.join("studies");
        let config=base.join("catalog");let absent=base.join("absent-archive");
        let mut writer=Library::open(&library)?;let item=writer.create("Original reviewed item")?;
        let revision=writer.load(&item)?.revision.to_string();
        std::fs::create_dir(&studies)?;std::fs::create_dir(&config)?;
        let scope=ReadScope::open(&library,Some(&studies))?
            .with_reviewed_progress_archive_base(&absent)?
            .with_reviewed_native_webview_chat_root(&config)?;
        let epoch=scope.native_webview_epoch();
        let mut d=NativeWebviewReadDispatcher::new(scope,NativeWebviewLocale::EnUs);
        assert!(matches!(d.root_witness(&||false),Err(E::Stale)));
        let witness=d.root_witness(&||true)?;
        assert_eq!(witness._pins.len(),3); // library + studies + chat, not absent archive
        assert!(witness._pins.iter().all(|p|p.metadata().is_ok_and(|m|m.is_dir())));
        get(&mut d,"library")?;
        let query=json!({"itemId":item,"revision":revision});
        assert!(post(&mut d,"library/select",query.clone()).is_ok());
        let calls=Cell::new(0);let revoke=||{let n=calls.get();calls.set(n+1);n!=2};
        assert_eq!(d.dispatch(&revoke,NativeWebviewMethod::Get,"library",None),Err(E::Retired));
        assert!(d.retired());assert!(matches!(d.root_witness(&||true),Err(E::Retired)));
        assert!(matches!(witness.reopen(&||false,NativeWebviewLocale::EnUs),Err(E::Stale)));
        let calls=Cell::new(0);let revoke=||{let n=calls.get();calls.set(n+1);n==0};
        assert!(matches!(witness.reopen(&revoke,NativeWebviewLocale::EnUs),Err(E::Stale)));
        // An absent optional archive was not reviewed; its later appearance
        // cannot silently add it to the same owner's reopened scope.
        std::fs::create_dir(&absent)?;
        let mut fresh=witness.reopen(&||true,NativeWebviewLocale::EnUs)?;
        assert_ne!(fresh.owned.as_ref().unwrap().scope.native_webview_epoch(),epoch);
        assert!(matches!(post(&mut fresh,"library/select",query.clone()),Err(E::Stale)));
        let caps=get(&mut fresh,"capabilities")?;
        assert_eq!(caps["researchProgress"],true);assert_eq!(caps["independentChatRead"],true);
        assert!(caps.get("researchTaskHistory").is_none());
        assert!(caps.get("independentChatCreate").is_none());
        assert_eq!(get(&mut fresh,"chats")?,json!({"chats":[],"hasMore":false}));
        assert!(!config.join("research-chats.sqlite3").exists());
        assert_eq!(get(&mut fresh,"library")?["items"][0]["id"],item);
        assert!(post(&mut fresh,"library/select",query).is_ok());
        assert_eq!(writer.load(&item)?.revision.to_string(),revision);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_retained_root_witness_denies_each_physical_replacement()->anyhow::Result<()>{
        for name in ["library","studies","archive","catalog"]{
            let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
            let library=base.join("library");let studies=base.join("studies");
            let archive=base.join("archive");let catalog=base.join("catalog");
            drop(Library::open(&library)?);
            for root in [&studies,&archive,&catalog]{std::fs::create_dir(root)?;}
            let scope=ReadScope::open(&library,Some(&studies))?
                .with_reviewed_progress_archive_base(&archive)?
                .with_reviewed_native_webview_chat_root(&catalog)?;
            let mut d=NativeWebviewReadDispatcher::new(scope,NativeWebviewLocale::EnUs);
            let witness=d.root_witness(&||true)?;d.retire();
            assert_eq!(witness._pins.len(),4);
            let path=base.join(name);std::fs::rename(&path,base.join("retired"))?;
            if name=="library"{drop(Library::open(&path)?);}else{std::fs::create_dir(&path)?;}
            assert!(matches!(witness.reopen(&||true,NativeWebviewLocale::EnUs),Err(E::Stale)),"{name}");
            assert!(!catalog.join("research-chats.sqlite3").exists());
            // A genuinely new owner review can still use the new valid
            // storage; the old witness is not a global library switch lock.
            let mut reviewed=NativeWebviewReadDispatcher::new(ReadScope::open(&library,Some(&studies))?
                .with_reviewed_progress_archive_base(&archive)?
                .with_reviewed_native_webview_chat_root(&catalog)?,NativeWebviewLocale::EnUs);
            assert_eq!(get(&mut reviewed,"capabilities")?["library"],true);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_retained_witness_fences_late_root_change_and_owner_modes()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let catalog=base.join("catalog");
        drop(Library::open(&library)?);std::fs::create_dir(&catalog)?;
        let generic=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?
            .with_reviewed_independent_chat_root(&catalog,None)?,NativeWebviewLocale::EnUs);
        assert!(matches!(generic.root_witness(&||true),Err(E::Unavailable)));
        let writer=NativeWebviewReadDispatcher::new(ReadScope::open_metadata_writer(&library,None)?,NativeWebviewLocale::EnUs);
        assert!(matches!(writer.root_witness(&||true),Err(E::Unavailable)));drop(writer);
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?
            .with_reviewed_native_webview_chat_root(&catalog)?,NativeWebviewLocale::EnUs);
        let witness=d.root_witness(&||true)?;d.retire();
        let calls=Cell::new(0);let replace=||{
            let n=calls.get();calls.set(n+1);
            if n==1{std::fs::rename(&catalog,base.join("retired-catalog")).unwrap();std::fs::create_dir(&catalog).unwrap();}
            true
        };
        assert!(matches!(witness.reopen(&replace,NativeWebviewLocale::EnUs),Err(E::Stale)));
        assert!(!catalog.join("research-chats.sqlite3").exists());
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_task_receipt_actual_project_selection_one_use_and_retirement()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let studies=base.join("studies");
        drop(Library::open(&library)?);
        let project=StudyProject::create(&studies,&library,"Receipt study","Private goal")?;
        let snapshot=project.snapshot()?;let schedule=project.root().join("schedule");std::fs::create_dir(&schedule)?;
        let mut store=StudyStore::create(&schedule,"Actual tasks","Private prompt")?;
        let task=store.add_task(TaskSpec{title:"Actual task".into(),prompt:"Private task prompt".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
        let head=store.snapshot()?;let rev=head.tasks.iter().find(|row|row.id==task).unwrap().revision;
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,Some(&studies))?,NativeWebviewLocale::EnUs);
        let select=json!({"projectId":snapshot.id,"generation":snapshot.generation.to_string()});
        let actor=json!({"projectId":snapshot.id,"taskId":task,"revision":head.revision});
        let expected=json!({"kind":"task","projectId":snapshot.id,"generation":snapshot.generation.to_string(),"viewRevision":head.revision,"taskId":task,"taskRevision":rev.to_string()});
        get(&mut d,"research")?;post(&mut d,"research/select",select.clone())?;post(&mut d,"research/task",actor.clone())?;
        assert!(d.take_task_selection(&||true).is_none(),"Default read scope has no actor receipt");
        d.enable_task_selection_receipts(&||true)?;
        post(&mut d,"research/select",select.clone())?;
        assert!(d.take_task_selection(&||true).is_none());
        let main=post(&mut d,"research/coordinator",json!({"projectId":snapshot.id,"generation":snapshot.generation.to_string(),"revision":head.revision}))?;
        assert!(main.get("main").is_none()&&d.take_task_selection(&||true).is_none(),"No fabricated Coordinator");
        let actual=post(&mut d,"research/task",actor.clone())?;
        assert_eq!(actual["snapshot"]["taskId"],task);
        let receipt=d.take_task_selection(&||true).unwrap();assert_eq!(receipt.public_selection(),expected);
        assert!(d.take_task_selection(&||true).is_none());
        assert!(matches!(receipt.target(),NativeWebviewTaskSelection::Task{root,..} if root==project.root()));
        assert!(get(&mut d,"capabilities").is_ok()); // harmless capability observation
        let admitted=receipt.claim(&library,&||true)?;admitted.verify_current(&library)?;
        post(&mut d,"research/select",select.clone())?;
        assert_eq!(admitted.verify_current(&library),Err(E::Stale));
        assert!(d.take_task_selection(&||true).is_none());
        post(&mut d,"research/task",actor.clone())?;
        let receipt=d.take_task_selection(&||true).unwrap();
        assert_eq!(receipt.public_selection(),expected);
        assert!(matches!(receipt.claim(&library,&||false),Err(E::Stale)));
        post(&mut d,"research/select",select.clone())?;post(&mut d,"research/task",actor.clone())?;
        let receipt=d.take_task_selection(&||true).unwrap();d.retire();
        assert!(matches!(receipt.claim(&library,&||true),Err(E::Stale)));
        assert_eq!(store.snapshot()?.revision,head.revision);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_task_receipt_catalog_physical_identity_and_read_refresh()->anyhow::Result<()>{
        use litshop_research::agent_chat_catalog::{ChatBody,ChatCatalog};
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let catalog=base.join("catalog");let workspace=base.join("workspace");
        drop(Library::open(&library)?);std::fs::create_dir(&catalog)?;std::fs::create_dir(&workspace)?;
        let db_path=catalog.join("research-chats.sqlite3");let id=uuid::Uuid::new_v4().to_string();
        let mut db=ChatCatalog::open(&db_path)?;
        let row=db.insert_independent_at(&id,&ChatBody{title:"Real chat".into(),messages:vec![(true,"Actual question".into())],..Default::default()},&workspace,&library,true)?;drop(db);
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&catalog)?,NativeWebviewLocale::EnUs);
        d.enable_task_selection_receipts(&||true)?;
        get(&mut d,"chats")?;assert!(d.take_task_selection(&||true).is_none());
        let request=json!({"chatId":id,"revision":row.revision.to_string(),"messageIndex":0,"byteOffset":0});
        post(&mut d,"chats/read",request.clone())?;
        let receipt=d.take_task_selection(&||true).unwrap();
        assert_eq!(receipt.public_selection(),json!({"kind":"independent","chatId":id,"catalogRevision":row.revision.to_string()}));
        assert!(matches!(receipt.target(),NativeWebviewTaskSelection::Independent{catalog,..} if catalog==&db_path));
        let first=receipt.claim(&library,&||true)?;
        post(&mut d,"chats/read",request.clone())?;assert_eq!(first.verify_current(&library),Err(E::Stale));
        let fresh=d.take_task_selection(&||true).unwrap();assert_eq!(fresh.public_selection(),first.public_selection());
        // Replacing the DB leaf inside the same reviewed directory must not
        // let an old exact actor selection bind another physical catalog.
        assert_eq!(ChatCatalog::open_readonly(&db_path)?.get(&id)?.unwrap(),row);
        std::fs::rename(&db_path,catalog.join("old-catalog.sqlite3"))?;
        std::fs::copy(catalog.join("old-catalog.sqlite3"),&db_path)?;
        assert_eq!(fresh.verify_current(&library),Err(E::Stale));
        assert!(matches!(fresh.claim(&library,&||true),Err(E::Stale)));
        Ok(())
    }

    #[test]
    fn native_webview_dispatch_actual_reviewed_chat_catalog_no_authoring_or_generic_owner()->anyhow::Result<()>{
        use litshop_research::agent_chat_catalog::{ChatBody,ChatCatalog};
        use uuid::Uuid;
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("catalog");let workspace=base.join("workspace");
        let mut writer=Library::open(&library)?;let item=writer.create("Actual literature")?;
        let item_revision=writer.load(&item)?.revision.to_string();
        std::fs::create_dir(&config)?;std::fs::create_dir(&workspace)?;
        // A reviewed existing catalog directory may have no DB; do not
        // initialize one or expose a create/launch operation.
        let mut empty=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::EnUs);
        let caps=get(&mut empty,"capabilities")?;
        assert_eq!(caps["independentChatRead"],true);assert!(caps.get("independentChatCreate").is_none());assert_eq!(caps["researchProgress"],false);
        assert_eq!(get(&mut empty,"chats")?,json!({"chats":[],"hasMore":false}));empty.retire();
        let path=config.join("research-chats.sqlite3");assert!(!path.exists());
        let id=Uuid::new_v4().to_string();let mut db=ChatCatalog::open(&path)?;
        let saved=db.insert_independent_at(&id,&ChatBody{title:"Actual archived chat".into(),draft:"PRIVATE_DRAFT".into(),messages:vec![(true,"Archive question".into()),(false,"Actual archived answer".into())],..Default::default()},&workspace,&library,true)?;
        drop(db);
        let mut generic=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_independent_chat_root(&config,None)?,NativeWebviewLocale::EnUs);
        assert_eq!(get(&mut generic,"capabilities"),Err(E::Unavailable));
        assert_eq!(get(&mut generic,"chats"),Err(E::Unavailable));
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?,NativeWebviewLocale::EnUs);
        let list=get(&mut d,"chats")?;assert_eq!(list["chats"][0]["id"],id);
        let query=json!({"chatId":id,"revision":saved.revision.to_string(),"messageIndex":0,"byteOffset":0});
        let page=post(&mut d,"chats/read",query.clone())?;
        assert_eq!(page["chunks"][1]["text"],"Actual archived answer");assert!(!page.to_string().contains("PRIVATE_DRAFT"));
        assert!(!page.to_string().contains("ownerSession"));assert_eq!(get(&mut d,"library")?["items"][0]["id"],item);
        assert_eq!(post(&mut d,"clear",json!({"view":"research"}))?,json!({"ok":true}));
        assert_eq!(post(&mut d,"chats/read",query.clone()),Err(E::Stale));
        assert!(post(&mut d,"library/select",json!({"itemId":item,"revision":item_revision})).is_ok());
        get(&mut d,"chats")?;assert!(post(&mut d,"chats/read",query).is_ok());
        assert_eq!(post(&mut d,"chats/create",json!({"chatId":Uuid::new_v4().to_string()})),Err(E::Unsupported));
        assert_eq!(post(&mut d,"chats/send",json!({"chatId":id,"text":"No send"})),Err(E::Unsupported));
        let after=ChatCatalog::open_readonly(&path)?.get(&id)?.unwrap();assert_eq!(after,saved);
        // Dedicated pre-authorized in-process catalog can never be passed
        // into the generic stdio transport, regardless of stream contents.
        let private=ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?;
        assert!(crate::serve(private,std::io::empty(),Vec::<u8>::new()).is_err());
        Ok(())
    }


    #[cfg(unix)]
    #[test]
    fn native_webview_dispatch_actual_chat_root_replacement_refuses_capability_and_reads()->anyhow::Result<()>{
        let t=tempfile::tempdir()?;let base=t.path().canonicalize()?;
        let library=base.join("library");let config=base.join("catalog");
        drop(Library::open(&library)?);
        assert!(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config).is_err());
        assert!(ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&library).is_err());
        std::fs::create_dir(&config)?;
        let scope=ReadScope::open(&library,None)?.with_reviewed_native_webview_chat_root(&config)?;
        let mut d=NativeWebviewReadDispatcher::new(scope,NativeWebviewLocale::EnUs);
        assert_eq!(get(&mut d,"capabilities")?["independentChatRead"],true);
        std::fs::rename(&config,base.join("retired-catalog"))?;
        std::fs::create_dir(&config)?;
        assert_eq!(get(&mut d,"capabilities"),Err(E::Unavailable));
        assert_eq!(get(&mut d,"chats"),Err(E::Unavailable));
        assert!(!config.join("research-chats.sqlite3").exists());
        Ok(())
    }

}
