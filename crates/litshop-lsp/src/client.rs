//! One trusted host-owned LSP protocol connection. Calls are serialized by
//! the native host. The host supplies already-authorized stdio and exact
//! owner document paths; no code here starts a child or opens a server URI.
//! A blocking reader belongs on a worker, not an editor paint thread.
use crate::{
    framing::{read_frame,write_frame,write_frame_guarded,Message,RpcId,RpcResponseError},
    document::{valid_language_id,version_for_wire,DocumentUri,DocumentStamp,Position,Range,TextSnapshot},
    projection::{normalize_diagnostics,normalize_pull_diagnostics,semantic_response,SemanticBase,Diagnostic,SemanticLegend,NormalizedSemanticTokens},
};
use anyhow::{ensure,Context,Result};
use serde_json::{Value,json};
use std::{collections::BTreeMap,io::{Read,Write}};
use uuid::Uuid;

const MAX_DOCUMENTS:usize=16;
const MAX_TOTAL_DOC_BYTES:usize=32*1024*1024;
const MAX_TOTAL_DOC_LINES:usize=1_048_576;
const MAX_PENDING:usize=128;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum LspPhase{New,Initializing,Ready,ShuttingDown,Shutdown,Exited,Failed}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum TextSync{None,Full,Incremental}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct ServerCapabilities{
    pub open_close:bool,pub text_sync:TextSync,
    pub semantic_legend:Option<SemanticLegend>,pub semantic_delta:bool,pub pull_diagnostics:bool,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Feature{Diagnostics,SemanticTokens}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ProjectionUnavailable{Unversioned,Malformed,ServerRejected,NoResult}
#[derive(Debug,PartialEq)]
pub enum LspEvent{
    Initialized(ServerCapabilities),
    Diagnostics{stamp:DocumentStamp,items:Vec<Diagnostic>},
    SemanticTokens{stamp:DocumentStamp,result:NormalizedSemanticTokens},
    Unavailable{stamp:DocumentStamp,feature:Feature,reason:ProjectionUnavailable},
    Stale, // cancelled, old document/version, unknown server URI
    ServerRequestDenied{method:String},
    IgnoredNotification{method:String},
    LifecycleRejected{code:i32},
    Shutdown,
    Disconnected,
}
struct OpenDocument{stamp:DocumentStamp,snapshot:TextSnapshot,semantic_base:Option<SemanticBase>}
enum PendingKind{Initialize,Shutdown,Document{stamp:DocumentStamp,feature:Feature,semantic_base_id:Option<String>}}
struct Pending{kind:PendingKind,cancelled:bool}
pub struct LspClient{
    session_id:Uuid,root:Option<DocumentUri>,phase:LspPhase,capabilities:Option<ServerCapabilities>,
    next_id:i32,next_version:i32,docs:BTreeMap<String,OpenDocument>,pending:BTreeMap<RpcId,Pending>,
}
fn sync_kind(value:&Value)->Result<TextSync>{
    match value.as_u64(){Some(0)=>Ok(TextSync::None),Some(1)=>Ok(TextSync::Full),Some(2)=>Ok(TextSync::Incremental),_=>anyhow::bail!("Invalid LSP textDocumentSync kind")}
}
fn server_capabilities(result:&Value)->Result<ServerCapabilities>{
    let caps=result.get("capabilities").and_then(Value::as_object).context("Missing actual LSP server capabilities")?;
    if let Some(encoding)=caps.get("positionEncoding"){
        ensure!(encoding.as_str()==Some("utf-16"),"Server selected unsupported LSP position encoding");
    }
    // UTF-16 is the protocol default if the server does not negotiate it.
    let (open_close,text_sync)=match caps.get("textDocumentSync"){
        None|Some(Value::Null)=>(false,TextSync::None),
        Some(v) if v.is_number()=>{let kind=sync_kind(v)?;(kind!=TextSync::None,kind)}
        Some(v)=>{
            let obj=v.as_object().context("Invalid LSP synchronization options")?;
            let open=obj.get("openClose").map(|v|v.as_bool().context("Invalid openClose capability")).transpose()?.unwrap_or(false);
            let sync=obj.get("change").map(sync_kind).transpose()?.unwrap_or(TextSync::None);
            (open,sync)
        }
    };
    let mut semantic_delta=false;
    let semantic_legend=match caps.get("semanticTokensProvider"){
        None|Some(Value::Null)=>None,
        Some(v)=>{
            let obj=v.as_object().context("Invalid LSP semantic provider")?;
            let full=match obj.get("full"){
                None|Some(Value::Null)|Some(Value::Bool(false))=>false,
                Some(Value::Bool(true))=>true,
                Some(Value::Object(options))=>{semantic_delta=match options.get("delta"){
                    None|Some(Value::Bool(false))=>false,Some(Value::Bool(true))=>true,
                    _=>anyhow::bail!("Invalid LSP semantic delta capability"),
                };true},
                _=>anyhow::bail!("Invalid LSP semantic full capability"),
            };
            if full{Some(SemanticLegend::from_wire(obj.get("legend").context("Missing full semantic legend")?)?)}else{None}
        }
    };
    let pull_diagnostics=match caps.get("diagnosticProvider"){
        None|Some(Value::Null)=>false,
        Some(Value::Object(_))=>true,
        _=>anyhow::bail!("Invalid LSP diagnostic provider"),
    };
    Ok(ServerCapabilities{open_close,text_sync,semantic_legend,semantic_delta,pull_diagnostics})
}
fn initialize_params(root:Option<&DocumentUri>)->Value{
    // Only actual supported position encoding/full semantic and pull/push
    // diagnostic projections. No dynamic registration, workspace edits,
    // file watching, command execution, snippets, hover markdown or UI prompts.
    let token_types=["namespace","type","class","enum","interface","struct","typeParameter","parameter","variable","property",
        "enumMember","event","function","method","macro","keyword","modifier","comment","string","number","regexp","operator","decorator"];
    let token_modifiers=["declaration","definition","readonly","static","deprecated","abstract","async","modification","documentation","defaultLibrary"];
    json!({"processId":null,"clientInfo":{"name":"litshop"},"rootUri":root.map(DocumentUri::as_str),
        "capabilities":{"general":{"positionEncodings":["utf-16"]},"textDocument":{
            "synchronization":{"dynamicRegistration":false,"willSave":false,"willSaveWaitUntil":false,"didSave":false},
            "publishDiagnostics":{"versionSupport":true},
            "diagnostic":{"dynamicRegistration":false,"relatedDocumentSupport":false},
            "semanticTokens":{"dynamicRegistration":false,"requests":{"full":{"delta":true}},"tokenTypes":token_types,
                "tokenModifiers":token_modifiers,"formats":["relative"],"overlappingTokenSupport":false,"multilineTokenSupport":false}
        }}})
}
impl LspClient{
    /// Root is an explicitly host-selected local workspace URI; it does
    /// not prove physical ownership or sandbox the server. An absent root
    /// permits only individually owner-opened document URIs.
    pub fn new(root:Option<DocumentUri>)->Self{
        Self{session_id:Uuid::new_v4(),root,phase:LspPhase::New,capabilities:None,
            next_id:1,next_version:1,docs:BTreeMap::new(),pending:BTreeMap::new()}
    }
    pub fn session_id(&self)->Uuid{self.session_id}
    pub fn phase(&self)->LspPhase{self.phase}
    pub fn capabilities(&self)->Option<&ServerCapabilities>{self.capabilities.as_ref()}
    pub fn stamp(&self,uri:&DocumentUri)->Option<&DocumentStamp>{
        self.docs.get(uri.as_str()).filter(|d|d.stamp.uri==*uri).map(|d|&d.stamp)
    }
    pub fn is_current(&self,stamp:&DocumentStamp)->bool{
        self.phase==LspPhase::Ready&&self.stamp(&stamp.uri)==Some(stamp)
    }
    fn fail(&mut self){
        self.phase=LspPhase::Failed;self.capabilities=None;self.pending.clear();self.docs.clear();
    }
    /// Called when host transport fails outside a protocol operation.
    /// No process termination or successful shutdown is inferred.
    pub fn transport_failed(&mut self){self.fail();}
    fn emit(&mut self,writer:&mut impl Write,frame:Value)->Result<()>{
        if let Err(error)=write_frame(writer,&frame){self.fail();return Err(error);}
        Ok(())
    }
    fn request(&mut self,writer:&mut impl Write,method:&str,params:Option<Value>,kind:PendingKind)->Result<RpcId>{
        let capacity=if matches!(&kind,PendingKind::Shutdown){MAX_PENDING+1}else{MAX_PENDING};
        ensure!(self.pending.len()<capacity,"LSP outstanding request budget exceeded");
        let id=RpcId::Number(self.next_id);
        self.next_id=self.next_id.checked_add(1).context("LSP request ID exhausted")?;
        let mut frame=json!({"jsonrpc":"2.0","id":id.to_value(),"method":method});
        if let Some(params)=params{frame["params"]=params;}
        self.emit(writer,frame)?;
        self.pending.insert(id.clone(),Pending{kind,cancelled:false});Ok(id)
    }
    fn notify(&mut self,writer:&mut impl Write,method:&str,params:Option<Value>)->Result<()>{
        let mut frame=json!({"jsonrpc":"2.0","method":method});
        if let Some(params)=params{frame["params"]=params;}
        self.emit(writer,frame)
    }
    pub fn initialize(&mut self,writer:&mut impl Write)->Result<RpcId>{self.initialize_reviewed(writer,None)}
    /// Optional bounded exact launch-reviewed initialization options. The
    /// trusted host must include these in its explicit server launch review;
    /// the protocol does not interpret them or grant plugin execution.
    pub fn initialize_reviewed(&mut self,writer:&mut impl Write,options:Option<Value>)->Result<RpcId>{
        ensure!(self.phase==LspPhase::New,"LSP initialize requires a fresh connection");
        let mut params=initialize_params(self.root.as_ref());
        if let Some(options)=options{
            ensure!(options.is_object()&&serde_json::to_vec(&options)?.len()<=64*1024,"Invalid/oversized reviewed LSP initialization options");
            params["initializationOptions"]=options;
        }
        let id=self.request(writer,"initialize",Some(params),PendingKind::Initialize)?;
        self.phase=LspPhase::Initializing;Ok(id)
    }
    fn check_doc_budget(&self,new:&TextSnapshot,replacing:Option<&str>)->Result<()>{
        let mut bytes=new.byte_len();let mut lines=new.line_count();
        for (uri,doc) in &self.docs{
            if replacing==Some(uri.as_str()){continue;}
            bytes=bytes.checked_add(doc.snapshot.byte_len()).context("LSP document byte budget overflow")?;
            lines=lines.checked_add(doc.snapshot.line_count()).context("LSP document line budget overflow")?;
        }
        ensure!(bytes<=MAX_TOTAL_DOC_BYTES&&lines<=MAX_TOTAL_DOC_LINES,"LSP open document memory budget exceeded");Ok(())
    }
    /// Owner-selected source and monotonic host buffer revision, never a
    /// server request for a file. This sends the bounded actual editor text.
    pub fn did_open(&mut self,writer:&mut impl Write,uri:DocumentUri,language_id:&str,revision:u64,text:String)->Result<DocumentStamp>{
        self.did_open_guarded(writer,uri,language_id,revision,text,&||true)?.context("LSP document open not admitted")
    }
    /// Reserved owner launch may become invalid while preparing the
    /// snapshot or serializing the dirty didOpen. The same final framed
    /// writer guard as didChange protects the exact reviewed first source.
    /// None is not an opened document and consumes no wire version.
    pub(crate) fn did_open_guarded(&mut self,writer:&mut impl Write,uri:DocumentUri,language_id:&str,revision:u64,text:String,current:&dyn Fn()->bool)->Result<Option<DocumentStamp>>{
        let caps=self.capabilities.as_ref().filter(|_|self.phase==LspPhase::Ready).context("LSP not initialized")?;
        ensure!(caps.open_close&&revision>0&&self.docs.len()<MAX_DOCUMENTS&&!self.docs.contains_key(uri.as_str()),
            "LSP document open unavailable");
        ensure!(self.root.as_ref().is_none_or(|r|uri.under(r)),"LSP document outside selected workspace");
        valid_language_id(language_id)?;
        let snapshot=TextSnapshot::from_text(text)?;
        self.check_doc_budget(&snapshot,None)?;
        let version=version_for_wire(self.next_version)?;
        let next=self.next_version.checked_add(1).context("LSP document version exhausted")?;
        let stamp=DocumentStamp{session_id:self.session_id,uri,version,revision};
        let frame=json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":stamp.uri.as_str(),"languageId":language_id,"version":version,"text":snapshot.text()}}});
        match write_frame_guarded(writer,&frame,current){
            Ok(false)=>return Ok(None),
            Ok(true)=>{},
            Err(error)=>{self.fail();return Err(error)}
        }
        // A later owner invalidation cannot roll back an admitted frame.
        // The reserved native attachment must still recheck its actual
        // returned port and retire/close rather than attach stale source.
        self.next_version=next;
        self.docs.insert(stamp.uri.as_str().into(),OpenDocument{stamp:stamp.clone(),snapshot,semantic_base:None});Ok(Some(stamp))
    }
    /// Full-buffer host edits are translated to negotiated full sync or
    /// one exact full-range incremental replacement. No offset guesses.
    pub fn did_change(&mut self,writer:&mut impl Write,expected:&DocumentStamp,revision:u64,text:String)->Result<DocumentStamp>{
        self.did_change_guarded(writer,expected,revision,text,&||true)?.context("LSP document change not admitted")
    }
    /// Same protocol operation for an owner mailbox snapshot. A stale
    /// snapshot does not allocate a wire version, replace document text or
    /// fabricate a successful stamp. Recheck at actual framed writer
    /// admission, after any previous-request cancellations and serialization.
    pub(crate) fn did_change_guarded(&mut self,writer:&mut impl Write,expected:&DocumentStamp,revision:u64,text:String,current:&dyn Fn()->bool)->Result<Option<DocumentStamp>>{
        ensure!(self.is_current(expected)&&revision>expected.revision,"LSP document revision changed or is stale");
        let sync=self.capabilities.as_ref().unwrap().text_sync;
        ensure!(sync!=TextSync::None,"Server did not negotiate document changes");
        let snapshot=TextSnapshot::from_text(text)?;
        self.check_doc_budget(&snapshot,Some(expected.uri.as_str()))?;
        let change=if sync==TextSync::Full{json!({"text":snapshot.text()})}else{
            let old=&self.docs.get(expected.uri.as_str()).unwrap().snapshot;
            json!({"range":Range{start:Position{line:0,character:0},end:old.end_position()},"text":snapshot.text()})
        };
        // A superseded buffer should not even cancel old document requests
        // if it is already stale. Cancellation itself can block; recheck
        // again after it, immediately before the dirty didChange frame.
        if !current(){return Ok(None)}
        let version=version_for_wire(self.next_version)?;
        let next=self.next_version.checked_add(1).context("LSP document version exhausted")?;
        self.cancel_matching(writer,expected,None)?;
        let frame=json!({"jsonrpc":"2.0","method":"textDocument/didChange",
            "params":{"textDocument":{"uri":expected.uri.as_str(),"version":version},"contentChanges":[change]}});
        match write_frame_guarded(writer,&frame,current){
            Ok(false)=>return Ok(None),
            Ok(true)=>{},
            Err(error)=>{self.fail();return Err(error)}
        }
        // A real admitted write cannot be rolled back because the owner
        // changes during transport I/O. Publish that actual protocol state,
        // and let the worker handle the newest mailbox next.
        self.next_version=next;
        let stamp=DocumentStamp{session_id:self.session_id,uri:expected.uri.clone(),version,revision};
        let semantic_base=self.docs.remove(stamp.uri.as_str()).and_then(|doc|doc.semantic_base);
        self.docs.insert(stamp.uri.as_str().into(),OpenDocument{stamp:stamp.clone(),snapshot,semantic_base});Ok(Some(stamp))
    }
    pub fn did_close(&mut self,writer:&mut impl Write,expected:&DocumentStamp)->Result<()>{
        ensure!(self.is_current(expected),"LSP document close is stale");
        self.cancel_matching(writer,expected,None)?;
        self.notify(writer,"textDocument/didClose",Some(json!({"textDocument":{"uri":expected.uri.as_str()}})))?;
        self.docs.remove(expected.uri.as_str());Ok(())
    }
    fn cancel_matching(&mut self,writer:&mut impl Write,stamp:&DocumentStamp,feature:Option<Feature>)->Result<()>{
        let ids=self.pending.iter().filter_map(|(id,p)|match &p.kind{
            PendingKind::Document{stamp:doc,feature:kind,..} if !p.cancelled&&doc.uri==stamp.uri&&feature.is_none_or(|f|f==*kind)=>Some(id.clone()),
            _=>None,
        }).collect::<Vec<_>>();
        for id in ids{self.cancel_request(writer,&id)?;}Ok(())
    }
    /// Only a currently pending document request may be cancelled. Keep
    /// its exact ID as a bounded tombstone until response; no ID reuse or
    /// successful cancellation claim if the peer never responds.
    pub fn cancel_request(&mut self,writer:&mut impl Write,id:&RpcId)->Result<()>{
        ensure!(self.phase==LspPhase::Ready&&self.pending.get(id).is_some_and(|p|!p.cancelled&&matches!(&p.kind,PendingKind::Document{..})),
            "LSP request cancellation is stale or not a document request");
        self.notify(writer,"$/cancelRequest",Some(json!({"id":id.to_value()})))?;
        self.pending.get_mut(id).unwrap().cancelled=true;Ok(())
    }
    pub fn request_semantic_tokens(&mut self,writer:&mut impl Write,stamp:&DocumentStamp)->Result<RpcId>{
        ensure!(self.is_current(stamp)&&self.capabilities.as_ref().is_some_and(|c|c.semantic_legend.is_some()),"LSP full semantic tokens unavailable");
        self.cancel_matching(writer,stamp,Some(Feature::SemanticTokens))?;
        let base_id=if self.capabilities.as_ref().is_some_and(|c|c.semantic_delta){
            self.docs.get(stamp.uri.as_str()).and_then(|doc|doc.semantic_base.as_ref()).map(|base|base.result_id.clone())
        }else{None};
        let (method,params)=if let Some(id)=base_id.as_ref(){
            ("textDocument/semanticTokens/full/delta",json!({"textDocument":{"uri":stamp.uri.as_str()},"previousResultId":id}))
        }else{("textDocument/semanticTokens/full",json!({"textDocument":{"uri":stamp.uri.as_str()}}))};
        self.request(writer,method,Some(params),PendingKind::Document{
            stamp:stamp.clone(),feature:Feature::SemanticTokens,semantic_base_id:base_id})
    }
    pub fn request_diagnostics(&mut self,writer:&mut impl Write,stamp:&DocumentStamp)->Result<RpcId>{
        ensure!(self.is_current(stamp)&&self.capabilities.as_ref().is_some_and(|c|c.pull_diagnostics),"LSP pull diagnostics unavailable");
        self.cancel_matching(writer,stamp,Some(Feature::Diagnostics))?;
        self.request(writer,"textDocument/diagnostic",Some(json!({"textDocument":{"uri":stamp.uri.as_str()}})),
            PendingKind::Document{stamp:stamp.clone(),feature:Feature::Diagnostics,semantic_base_id:None})
    }
    /// Explicit native shutdown, not process destruction. Close actual
    /// document synchronization and cancel outstanding document requests.
    pub fn shutdown(&mut self,writer:&mut impl Write)->Result<RpcId>{
        ensure!(self.phase==LspPhase::Ready,"LSP shutdown is not ready");
        let stamps=self.docs.values().map(|d|d.stamp.clone()).collect::<Vec<_>>();
        for stamp in stamps{self.did_close(writer,&stamp)?;}
        let id=self.request(writer,"shutdown",None,PendingKind::Shutdown)?;
        self.phase=LspPhase::ShuttingDown;Ok(id)
    }
    pub fn exit(&mut self,writer:&mut impl Write)->Result<()>{
        ensure!(self.phase==LspPhase::Shutdown,"LSP exit requires successful shutdown response");
        self.notify(writer,"exit",None)?;self.phase=LspPhase::Exited;self.pending.clear();self.docs.clear();Ok(())
    }
    fn diagnostics_event(&self,params:Option<Value>)->LspEvent{
        let Some(params)=params else{return LspEvent::Stale};
        let Some(uri)=params.get("uri").and_then(Value::as_str)else{return LspEvent::Stale};
        let Some(doc)=self.docs.get(uri)else{return LspEvent::Stale};
        if !doc.stamp.uri.matches_server_uri(uri)||self.phase!=LspPhase::Ready{return LspEvent::Stale;}
        let stamp=doc.stamp.clone();
        // Versionless pushes cannot prove the current buffer revision after
        // edit/reopen. Expose unavailability, never stale underlines. A
        // negotiated document diagnostic pull can give an exact request stamp.
        let version=match params.get("version"){
            None|Some(Value::Null)=>return LspEvent::Unavailable{stamp,feature:Feature::Diagnostics,reason:ProjectionUnavailable::Unversioned},
            Some(v)=>v.as_i64().and_then(|n|i32::try_from(n).ok()),
        };
        if version!=Some(stamp.version){return LspEvent::Stale;}
        match params.get("diagnostics").context("Missing diagnostics").and_then(|v|normalize_diagnostics(&doc.snapshot,v)){
            Ok(items)=>LspEvent::Diagnostics{stamp,items},
            Err(_)=>LspEvent::Unavailable{stamp,feature:Feature::Diagnostics,reason:ProjectionUnavailable::Malformed},
        }
    }
    fn document_response(&mut self,stamp:DocumentStamp,feature:Feature,semantic_base_id:Option<String>,result:std::result::Result<Value,RpcResponseError>)->LspEvent{
        if !self.is_current(&stamp){return LspEvent::Stale;}
        let doc=self.docs.get_mut(stamp.uri.as_str()).unwrap();
        let value=match result{
            Ok(value)=>value,
            Err(_)=>{
                if feature==Feature::SemanticTokens{doc.semantic_base=None;}
                return LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::ServerRejected}
            }
        };
        match feature{
            Feature::Diagnostics=>match normalize_pull_diagnostics(&doc.snapshot,&value){
                Ok(items)=>LspEvent::Diagnostics{stamp,items},
                Err(_)=>LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::Malformed},
            },
            Feature::SemanticTokens=>{
                if value.is_null(){doc.semantic_base=None;return LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::NoResult}}
                let Some(legend)=self.capabilities.as_ref().and_then(|c|c.semantic_legend.as_ref())else{
                    doc.semantic_base=None;return LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::Malformed};
                };
                // Previous result ID is bound to this exact outstanding
                // request. An old/cancelled response never reaches here or
                // alters the private raw base. Close/reopen removes it.
                let base=semantic_base_id.as_ref().and_then(|id|doc.semantic_base.as_ref().filter(|base|base.result_id==*id));
                if semantic_base_id.is_some()&&base.is_none(){
                    doc.semantic_base=None;return LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::Malformed}
                }
                match semantic_response(&doc.snapshot,legend,&value,base){
                    Ok((result,next))=>{doc.semantic_base=next;LspEvent::SemanticTokens{stamp,result}},
                    Err(_)=>{doc.semantic_base=None;LspEvent::Unavailable{stamp,feature,reason:ProjectionUnavailable::Malformed}},
                }
            }
        }
    }
    fn handle(&mut self,writer:&mut impl Write,message:Message)->Result<LspEvent>{
        ensure!(!matches!(self.phase,LspPhase::New|LspPhase::Exited|LspPhase::Failed),"LSP message out of lifecycle");
        match message{
            Message::Request{id,method,..}=>{
                // Server requests cannot activate capabilities, execute
                // commands, open files, apply edits, access settings or
                // prompt the owner. No capability appeared by inference.
                self.emit(writer,json!({"jsonrpc":"2.0","id":id.to_value(),"error":{"code":-32601,"message":"Client method unavailable"}}))?;
                Ok(LspEvent::ServerRequestDenied{method})
            }
            Message::Notification{method,params}=>{
                if method=="textDocument/publishDiagnostics"{Ok(self.diagnostics_event(params))}
                else{Ok(LspEvent::IgnoredNotification{method})}
            }
            Message::Response{id,result}=>{
                let pending=self.pending.remove(&id).context("Unexpected LSP response ID")?;
                if pending.cancelled{return Ok(LspEvent::Stale);}
                match pending.kind{
                    PendingKind::Initialize=>{
                        ensure!(self.phase==LspPhase::Initializing,"Unexpected LSP initialize response");
                        let value=match result{Ok(value)=>value,Err(err)=>{self.fail();return Ok(LspEvent::LifecycleRejected{code:err.code});}};
                        let caps=server_capabilities(&value)?;
                        self.notify(writer,"initialized",Some(json!({})))?;
                        self.capabilities=Some(caps.clone());self.phase=LspPhase::Ready;
                        Ok(LspEvent::Initialized(caps))
                    }
                    PendingKind::Shutdown=>{
                        ensure!(self.phase==LspPhase::ShuttingDown,"Unexpected LSP shutdown response");
                        match result{
                            Ok(Value::Null)=>{self.phase=LspPhase::Shutdown;Ok(LspEvent::Shutdown)}
                            Ok(_)=>anyhow::bail!("LSP shutdown must return null"),
                            Err(err)=>{self.fail();Ok(LspEvent::LifecycleRejected{code:err.code})}
                        }
                    }
                    PendingKind::Document{stamp,feature,semantic_base_id}=>Ok(self.document_response(stamp,feature,semantic_base_id,result)),
                }
            }
        }
    }
    /// Read one actual bounded frame and drive lifecycle. Single blocking
    /// reader; host supplies scheduling/deadlines and independent writer
    /// ownership. A malformed envelope/unknown ID retires this connection.
    pub fn receive(&mut self,reader:&mut impl Read,writer:&mut impl Write)->Result<LspEvent>{
        ensure!(!matches!(self.phase,LspPhase::New|LspPhase::Exited|LspPhase::Failed),"LSP receive out of lifecycle");
        let result=match read_frame(reader){
            Ok(Some(message))=>self.handle(writer,message),
            Ok(None)=>{self.fail();return Ok(LspEvent::Disconnected);}
            Err(error)=>Err(error),
        };
        if result.is_err(){self.fail();}result
    }
}


#[cfg(test)]
mod reserved_open_writer_tests{
    use super::*;
    use std::{cell::Cell,io::Cursor};
    #[test]
    fn did_open_final_guard_none_has_no_wire_version_or_document()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let uri=DocumentUri::from_absolute_path(&root.join("probe.f90"))?;
        let mut client=LspClient::new(Some(DocumentUri::from_absolute_path(&root)?));
        let mut wire=Vec::new();client.initialize(&mut wire)?;
        let mut response=Vec::new();write_frame(&mut response,&json!({"jsonrpc":"2.0","id":1,"result":{"capabilities":{"textDocumentSync":1}}}))?;
        assert!(matches!(client.receive(&mut Cursor::new(response),&mut wire)?,LspEvent::Initialized(_)));
        let before=wire.len();let calls=Cell::new(0);
        let current=||{calls.set(calls.get()+1);false};
        assert!(client.did_open_guarded(&mut wire,uri.clone(),"fortran",1,"WITHDRAWN prewrite document".into(),&current)?.is_none());
        assert_eq!(calls.get(),1);assert_eq!(wire.len(),before);
        assert!(client.stamp(&uri).is_none());assert_eq!(client.phase(),LspPhase::Ready);
        let stamp=client.did_open(&mut wire,uri.clone(),"fortran",2,"new current document".into())?;
        assert_eq!(stamp.version,1);assert_eq!(stamp.revision,2);assert_eq!(client.stamp(&uri),Some(&stamp));
        let mut reader=Cursor::new(wire);let mut opens=vec![];
        while let Some(message)=read_frame(&mut reader)?{
            if let Message::Notification{method,params:Some(params)}=message{
                if method=="textDocument/didOpen"{opens.push(params);}
            }
        }
        assert_eq!(opens.len(),1);assert_eq!(opens[0]["textDocument"]["version"],1);
        assert_eq!(opens[0]["textDocument"]["text"],"new current document");Ok(())
    }
}
