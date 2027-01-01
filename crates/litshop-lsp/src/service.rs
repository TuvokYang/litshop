//! One native-owner reviewed LSP connection, independent of GUI, process
//! backend and provider. The caller supplies real owned stdio immediately
//! after review; this module cannot discover/install/launch a server itself.
//! Blocking receive belongs on the owner worker, never the paint thread.
use crate::{
    language_registry::{language_for_path,DocumentBinding,FileLanguage,LanguageId,LanguageServerRegistry,LaunchSpec},
    Diagnostic,DiagnosticCode,DocumentStamp,DocumentUri,Feature,LspClient,LspEvent,LspPhase,
    OffsetRange,ProjectionUnavailable,Range,ServerCapabilities,Severity,TextSnapshot,NormalizedSemanticTokens,
};
use anyhow::{ensure,Context,Result};
use serde::Serialize;
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,io::{Read,Write},path::Path,sync::Arc};
use uuid::Uuid;

const MAX_EDITOR_BYTES:usize=2*1024*1024;
const MAX_EDITOR_LINES:usize=50_000;
const MAX_EDITOR_DIAGNOSTICS:usize=1024;
const MAX_EDITOR_TOKENS:usize=32_768;
const MAX_SAFE_SEQUENCE:u64=9_007_199_254_740_991;

/// The actual native process backend owns the reviewed executable, stdio
/// endpoints, process/permission/sandbox policy, I/O deadlines, and cleanup.
/// It must not return unrelated stdio or another root/program. Drop must
/// request cleanup even if start/receive fails; retire must wait for actual
/// owner-controlled closure/reap, or return uncertainty, not fake success.
/// No implementation for arbitrary shell access is supplied by this crate.
pub trait OwnedLspStdio{
    type Reader:Read;
    type Writer:Write;
    fn io(&mut self)->(&mut Self::Reader,&mut Self::Writer);
    fn retire(&mut self)->Result<()>;
}

/// Exact renderer contract, independent of native paths/URIs. A UI must
/// bind its active editor, epoch, version and the precise text revision.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct EditorStamp{
    pub document_id:Uuid,pub server_epoch:Uuid,pub version:i32,pub revision:u64,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="lowercase")]
pub enum EditorSeverity{Error,Warning,Info,Hint}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct EditorDiagnostic{
    pub range:Range,pub bytes:EditorBytes,pub severity:Option<EditorSeverity>,
    pub message:String,pub source:Option<String>,pub code:Option<String>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
pub struct EditorBytes{pub start:usize,pub end:usize}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct EditorSemanticToken{
    pub range:Range,pub bytes:EditorBytes,pub token_type:String,pub modifiers:Vec<String>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase")]
pub enum EditorUpdate{
    Diagnostics{items:Option<Vec<EditorDiagnostic>>},
    SemanticTokens{tokens:Option<Vec<EditorSemanticToken>>,result_id:Option<String>},
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct EditorFrame{pub stamp:EditorStamp,pub sequence:u64,pub update:EditorUpdate}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DiagnosticStatus{Awaiting,Observed,Unavailable(ProjectionUnavailable)}
pub struct DiagnosticView<'a>{pub status:DiagnosticStatus,pub frame:Option<&'a EditorFrame>}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum SemanticStatus{Awaiting,Observed,Unavailable(ProjectionUnavailable)}
pub struct SemanticView<'a>{pub status:SemanticStatus,pub frame:Option<&'a EditorFrame>}

#[derive(Debug,PartialEq)]
pub enum ServiceEvent{
    Initialized(ServerCapabilities),
    DiagnosticsUpdated(EditorStamp),SemanticTokensUpdated(EditorStamp),
    Ignored,ServerRequestDenied,Shutdown,Failed,
}
struct DocumentOwner{
    file:Arc<DocumentBinding>,protocol:DocumentStamp,editor:EditorStamp,text_hash:[u8;32],
    status:DiagnosticStatus,frame:Option<EditorFrame>,semantic_status:SemanticStatus,semantic_frame:Option<EditorFrame>,
}
pub struct LspService<T:OwnedLspStdio>{
    launch:LaunchSpec,transport:T,client:LspClient,documents:BTreeMap<Uuid,DocumentOwner>,
    sequence:u64,retired:bool,
}

fn text_hash(text:&str)->Result<[u8;32]>{
    ensure!(text.len()<=MAX_EDITOR_BYTES,"Ordinary editor text exceeds LSP presentation limit");
    let snapshot=TextSnapshot::from_text(text.to_owned())?;
    ensure!(snapshot.line_count()<=MAX_EDITOR_LINES,"Ordinary editor lines exceed LSP presentation limit");
    Ok(Sha256::digest(text.as_bytes()).into())
}
fn matches_language(path:&Path,launch:&LaunchSpec)->bool{
    match language_for_path(path){
        FileLanguage::Known(language)=>language==launch.language(),
        FileLanguage::Ambiguous(languages)=>languages.contains(&launch.language()),
        FileLanguage::Unknown=>false,
    }
}
fn editor_stamp(document:Uuid,protocol:&DocumentStamp)->EditorStamp{
    EditorStamp{document_id:document,server_epoch:protocol.session_id,version:protocol.version,revision:protocol.revision}
}
fn display_string(value:&str,max:usize)->bool{
    !value.is_empty()&&value.len()<=max&&value.chars().all(|ch|!ch.is_control()||matches!(ch,'\n'|'\r'|'\t'))
}
/// Preserve exact normalized coordinates and severity; do not truncate or
/// partially install a batch exceeding the existing native/WebView limits.
/// Server text remains inert local diagnostic text, not arbitrary links,
/// Markdown, file IO, machine commands or remote-disclosure authorization.
fn editor_diagnostics(rows:Vec<Diagnostic>)->Option<Vec<EditorDiagnostic>>{
    if rows.len()>MAX_EDITOR_DIAGNOSTICS{return None}
    let mut out=Vec::with_capacity(rows.len());let mut total=0usize;
    for row in rows{
        let code=row.code.map(|c|match c{DiagnosticCode::Integer(x)=>x.to_string(),DiagnosticCode::String(x)=>x});
        if !display_string(&row.message,8192)||row.source.as_ref().is_some_and(|s|!display_string(s,128))
            ||code.as_ref().is_some_and(|s|!display_string(s,128)){return None}
        total=total.saturating_add(row.message.len()+row.source.as_ref().map_or(0,String::len)+code.as_ref().map_or(0,String::len));
        if total>MAX_EDITOR_BYTES{return None}
        let OffsetRange{start,end}=row.bytes;
        out.push(EditorDiagnostic{range:row.range,bytes:EditorBytes{start,end},severity:row.severity.map(|s|match s{
            Severity::Error=>EditorSeverity::Error,Severity::Warning=>EditorSeverity::Warning,
            Severity::Information=>EditorSeverity::Info,Severity::Hint=>EditorSeverity::Hint,
        }),message:row.message,source:row.source,code});
    }
    Some(out)
}
/// Preserve exact normalized labels and ranges and apply the stricter
/// renderer budget; an oversized batch remains unavailable, not partial.
fn editor_semantics(result:NormalizedSemanticTokens)->Option<(Vec<EditorSemanticToken>,Option<String>)>{
    if result.tokens.len()>MAX_EDITOR_TOKENS{return None}
    let mut total=0usize;let mut out=Vec::with_capacity(result.tokens.len());
    for token in result.tokens{
        total=total.saturating_add(token.token_type.len()).saturating_add(token.modifiers.iter().map(String::len).sum::<usize>());
        if total>MAX_EDITOR_BYTES||token.modifiers.len()>32{return None}
        let OffsetRange{start,end}=token.bytes;
        out.push(EditorSemanticToken{range:token.range,bytes:EditorBytes{start,end},token_type:token.token_type,modifiers:token.modifiers});
    }
    // Every editor frame is a full normalized replacement. Keep the
    // provider-owned result ID private to the delta protocol cache.
    Some((out,None))
}
impl<T:OwnedLspStdio>LspService<T>{
    /// Consumes the exact explicit launch approval and invokes only the
    /// supplied trusted native backend. Native code must independently have
    /// obtained process/workspace/network authority; the review object is
    /// not a sandbox receipt. A failed backend call must clean its partial
    /// launch. Core negotiates only one root; no silent multi-root truncation.
    pub fn start(launch:LaunchSpec,registry:&LanguageServerRegistry,open_reviewed:impl FnOnce(&LaunchSpec)->Result<T>)->Result<Self>{
        ensure!(launch.workspace().len()==1,"Current LSP service requires one explicitly reviewed root per actor");
        launch.verify_current(registry)?;
        let root=DocumentUri::from_absolute_path(launch.working_directory())?;
        let mut transport=open_reviewed(&launch)?;
        let mut client=LspClient::new(Some(root));
        let started=(||->Result<()>{
            launch.verify_current(registry)?;
            let (_,writer)=transport.io();
            client.initialize_reviewed(writer,Some(launch.initialization_options().clone()))?;
            launch.verify_current(registry)?;Ok(())
        })();
        if let Err(error)=started{
            if transport.retire().is_err(){anyhow::bail!("LSP initialization rejected; actual process retirement uncertain")}
            return Err(error)
        }
        Ok(Self{launch,transport,client,documents:BTreeMap::new(),sequence:0,retired:false})
    }
    pub fn phase(&self)->LspPhase{self.client.phase()}
    pub fn server_epoch(&self)->Uuid{self.client.session_id()}
    pub(crate) fn language(&self)->LanguageId{self.launch.language()}
    pub(crate) fn launch_id(&self)->Uuid{self.launch.approval_id()}
    pub(crate) fn document_identity(&self,stamp:&EditorStamp)->Result<(u64,u64)>{Ok(self.expected(stamp)?.file.identity())}
    pub fn observed_capabilities(&self)->Option<&ServerCapabilities>{self.client.capabilities()}
    fn invalidate(&mut self){self.client.transport_failed();self.documents.clear();}
    fn check_authority(&mut self,registry:&LanguageServerRegistry)->Result<()>{
        ensure!(!self.retired&&self.client.phase()!=LspPhase::Failed,"Language service authority retired");
        let checked=(||->Result<()>{
            self.launch.verify_current(registry)?;
            for doc in self.documents.values(){doc.file.check(self.launch.workspace())?;}
            Ok(())
        })();
        if let Err(error)=checked{self.invalidate();return Err(error)}
        Ok(())
    }
    /// Explicit owner-selected existing ordinary editor file. The trusted
    /// native owner must exclude managed/immutable literature and bind the
    /// actual live edit buffer; this crate does not read its contents from
    /// disk or grant new permissions. UUID refers to that editor instance.
    pub fn open_document(&mut self,registry:&LanguageServerRegistry,id:Uuid,path:&Path,revision:u64,text:String)->Result<EditorStamp>{
        self.check_authority(registry)?;
        ensure!(!id.is_nil()&&!self.documents.contains_key(&id)&&revision>0&&revision<=MAX_SAFE_SEQUENCE,
            "Invalid or duplicate ordinary editor identity/revision");
        ensure!(matches_language(path,&self.launch),"File language differs from explicit reviewed server");
        let hash=text_hash(&text)?;
        let file=Arc::new(DocumentBinding::open(self.launch.workspace(),path)?);
        self.open_bound_document(registry,id,file,revision,text,hash,&||true)
    }
    /// Actual reserved worker path: preserve the very same held document
    /// binding and recheck owner state at didOpen writer admission. No
    /// external lock is held across the potentially blocking write.
    pub(crate) fn open_reserved_document(&mut self,registry:&LanguageServerRegistry,id:Uuid,file:Arc<DocumentBinding>,revision:u64,text:String,current:&dyn Fn()->bool)->Result<EditorStamp>{
        self.check_authority(registry)?;
        ensure!(!id.is_nil()&&!self.documents.contains_key(&id)&&revision>0&&revision<=MAX_SAFE_SEQUENCE,
            "Invalid or duplicate reserved editor identity/revision");
        ensure!(matches_language(file.path(),&self.launch),"Reserved file language differs from explicit reviewed server");
        let hash=text_hash(&text)?;file.check(self.launch.workspace())?;
        self.open_bound_document(registry,id,file,revision,text,hash,current)
    }
    fn open_bound_document(&mut self,registry:&LanguageServerRegistry,id:Uuid,file:Arc<DocumentBinding>,revision:u64,text:String,hash:[u8;32],current:&dyn Fn()->bool)->Result<EditorStamp>{
        let uri=DocumentUri::from_absolute_path(file.path())?;
        ensure!(!self.documents.values().any(|d|d.protocol.uri==uri),"This file already belongs to an active editor in this connection");
        let result={let (_,writer)=self.transport.io();
            ensure!(current(),"Editor launch reservation invalidated before didOpen writer admission");
            self.client.did_open(writer,uri,self.launch.language().wire(),revision,text)};
        let protocol=self.protocol_result(result)?;
        let editor=editor_stamp(id,&protocol);
        self.documents.insert(id,DocumentOwner{file,protocol,editor:editor.clone(),text_hash:hash,status:DiagnosticStatus::Awaiting,frame:None,semantic_status:SemanticStatus::Awaiting,semantic_frame:None});
        self.check_authority(registry)?;Ok(editor)
    }
    fn protocol_result<U>(&mut self,result:Result<U>)->Result<U>{
        if self.client.phase()==LspPhase::Failed{self.invalidate();}
        result
    }
    fn expected(&self,stamp:&EditorStamp)->Result<&DocumentOwner>{
        self.documents.get(&stamp.document_id).filter(|row|row.editor==*stamp&&self.client.is_current(&row.protocol))
            .context("LSP editor version, revision or epoch changed")
    }
    /// A native editor must increment its own revision when its exact text
    /// changes. Stale projection is dropped before any new document result.
    pub fn change_document(&mut self,registry:&LanguageServerRegistry,expected:&EditorStamp,revision:u64,text:String)->Result<EditorStamp>{
        self.change_document_guarded(registry,expected,revision,text,&||true)?.context("LSP editor change not admitted")
    }
    /// Same actual reviewed document/launch, but the owner may supersede
    /// its queued snapshot while source verification, transport access,
    /// cancellation or frame preparation is in progress. None is a skipped
    /// old edit, not a send, failure or revised document.
    pub(crate) fn change_document_guarded(&mut self,registry:&LanguageServerRegistry,expected:&EditorStamp,revision:u64,text:String,current:&dyn Fn()->bool)->Result<Option<EditorStamp>>{
        self.check_authority(registry)?;
        ensure!(revision>expected.revision&&revision<=MAX_SAFE_SEQUENCE,"LSP editor revision must advance");
        let prior=self.expected(expected)?.protocol.clone();
        let hash=text_hash(&text)?;
        if !current(){return Ok(None)}
        let result={let (_,writer)=self.transport.io();self.client.did_change_guarded(writer,&prior,revision,text,current)};
        let Some(protocol)=self.protocol_result(result)? else{return Ok(None)};
        let id=expected.document_id;let editor=editor_stamp(id,&protocol);
        let doc=self.documents.get_mut(&id).context("LSP editor retired")?;
        doc.protocol=protocol;doc.editor=editor.clone();doc.text_hash=hash;doc.status=DiagnosticStatus::Awaiting;doc.frame=None;doc.semantic_status=SemanticStatus::Awaiting;doc.semantic_frame=None;
        self.check_authority(registry)?;Ok(Some(editor))
    }
    pub fn request_diagnostics(&mut self,registry:&LanguageServerRegistry,expected:&EditorStamp)->Result<crate::RpcId>{
        self.check_authority(registry)?;
        let stamp=self.expected(expected)?.protocol.clone();
        let result={let (_,writer)=self.transport.io();self.client.request_diagnostics(writer,&stamp)};
        self.protocol_result(result)
    }
    pub fn request_semantic_tokens(&mut self,registry:&LanguageServerRegistry,expected:&EditorStamp)->Result<crate::RpcId>{
        self.check_authority(registry)?;
        let stamp=self.expected(expected)?.protocol.clone();
        let result={let (_,writer)=self.transport.io();self.client.request_semantic_tokens(writer,&stamp)};
        self.protocol_result(result)
    }
    pub fn close_document(&mut self,registry:&LanguageServerRegistry,expected:&EditorStamp)->Result<()>{
        self.check_authority(registry)?;
        let stamp=self.expected(expected)?.protocol.clone();
        let result={let (_,writer)=self.transport.io();self.client.did_close(writer,&stamp)};
        self.protocol_result(result)?;
        self.documents.remove(&expected.document_id);Ok(())
    }
    fn diagnostic_update(&mut self,stamp:DocumentStamp,rows:Option<Vec<Diagnostic>>,reason:Option<ProjectionUnavailable>)->Result<ServiceEvent>{
        if !self.client.is_current(&stamp){return Ok(ServiceEvent::Ignored)}
        let Some(doc)=self.documents.values_mut().find(|d|d.protocol==stamp)else{return Ok(ServiceEvent::Ignored)};
        let items=rows.and_then(editor_diagnostics);
        let status=if items.is_some(){DiagnosticStatus::Observed}else{
            DiagnosticStatus::Unavailable(reason.unwrap_or(ProjectionUnavailable::Malformed))
        };
        let sequence=self.sequence.checked_add(1).filter(|s|*s<=MAX_SAFE_SEQUENCE).context("Editor projection sequence exhausted")?;
        self.sequence=sequence;
        doc.status=status;
        doc.frame=Some(EditorFrame{stamp:doc.editor.clone(),sequence,update:EditorUpdate::Diagnostics{items}});
        Ok(ServiceEvent::DiagnosticsUpdated(doc.editor.clone()))
    }
    fn semantic_update(&mut self,stamp:DocumentStamp,result:Option<NormalizedSemanticTokens>,reason:Option<ProjectionUnavailable>)->Result<ServiceEvent>{
        if !self.client.is_current(&stamp){return Ok(ServiceEvent::Ignored)}
        let Some(doc)=self.documents.values_mut().find(|d|d.protocol==stamp)else{return Ok(ServiceEvent::Ignored)};
        let (tokens,result_id,status)=if let Some((tokens,id))=result.and_then(editor_semantics){
            (Some(tokens),id,SemanticStatus::Observed)
        }else{(None,None,SemanticStatus::Unavailable(reason.unwrap_or(ProjectionUnavailable::Malformed)))};
        let sequence=self.sequence.checked_add(1).filter(|s|*s<=MAX_SAFE_SEQUENCE).context("Editor projection sequence exhausted")?;
        self.sequence=sequence;doc.semantic_status=status;
        doc.semantic_frame=Some(EditorFrame{stamp:doc.editor.clone(),sequence,update:EditorUpdate::SemanticTokens{tokens,result_id}});
        Ok(ServiceEvent::SemanticTokensUpdated(doc.editor.clone()))
    }
    /// Single owner-worker receive. A stale event cannot acquire editor
    /// authority. A source/path/config change while waiting invalidates the
    /// connection before any projection is returned. No fabricated version.
    pub fn receive(&mut self,registry:&LanguageServerRegistry)->Result<ServiceEvent>{
        self.check_authority(registry)?;
        let result={let (reader,writer)=self.transport.io();self.client.receive(reader,writer)};
        let event=self.protocol_result(result)?;
        if matches!(&event,LspEvent::Disconnected|LspEvent::LifecycleRejected{..}){
            self.invalidate();return Ok(ServiceEvent::Failed)
        }
        self.check_authority(registry)?;
        match event{
            LspEvent::Initialized(c)=>Ok(ServiceEvent::Initialized(c)),
            LspEvent::Diagnostics{stamp,items}=>self.diagnostic_update(stamp,Some(items),None),
            LspEvent::Unavailable{stamp,feature:Feature::Diagnostics,reason}=>self.diagnostic_update(stamp,None,Some(reason)),
            LspEvent::SemanticTokens{stamp,result}=>self.semantic_update(stamp,Some(result),None),
            LspEvent::Unavailable{stamp,feature:Feature::SemanticTokens,reason}=>self.semantic_update(stamp,None,Some(reason)),
            LspEvent::ServerRequestDenied{..}=>Ok(ServiceEvent::ServerRequestDenied),
            LspEvent::Shutdown=>Ok(ServiceEvent::Shutdown),
            _=>Ok(ServiceEvent::Ignored),
        }
    }
    /// Reacquire on the owner worker before delivering a local UI frame.
    /// This checks native filesystem witnesses; don't call in a paint loop.
    /// Even before didChange reaches the worker, different actual text
    /// cannot display an old projection. Delayed frames additionally carry
    /// the exact renderer stamp/sequence for its existing own checks.
    pub fn current_diagnostics(&mut self,registry:&LanguageServerRegistry,stamp:&EditorStamp,actual_text:&str)->Result<Option<DiagnosticView<'_>>>{
        self.check_authority(registry)?;
        let Ok(doc)=self.expected(stamp)else{return Ok(None)};
        if actual_text.len()>MAX_EDITOR_BYTES||<[u8;32]>::from(Sha256::digest(actual_text.as_bytes()))!=doc.text_hash{return Ok(None)}
        Ok(Some(DiagnosticView{status:doc.status,frame:doc.frame.as_ref()}))
    }
    pub fn current_semantic_tokens(&mut self,registry:&LanguageServerRegistry,stamp:&EditorStamp,actual_text:&str)->Result<Option<SemanticView<'_>>>{
        self.check_authority(registry)?;
        let Ok(doc)=self.expected(stamp)else{return Ok(None)};
        if actual_text.len()>MAX_EDITOR_BYTES||<[u8;32]>::from(Sha256::digest(actual_text.as_bytes()))!=doc.text_hash{return Ok(None)}
        Ok(Some(SemanticView{status:doc.semantic_status,frame:doc.semantic_frame.as_ref()}))
    }
    pub fn shutdown(&mut self,registry:&LanguageServerRegistry)->Result<crate::RpcId>{
        self.check_authority(registry)?;
        let result={let (_,writer)=self.transport.io();self.client.shutdown(writer)};
        let id=self.protocol_result(result)?;self.documents.clear();Ok(id)
    }
    pub fn exit(&mut self,registry:&LanguageServerRegistry)->Result<()>{
        self.check_authority(registry)?;
        let result={let (_,writer)=self.transport.io();self.client.exit(writer)};
        self.protocol_result(result)
    }
    /// The native host may retire on any failure or user stop, including
    /// when authority has gone stale. No wire request is replayed. An
    /// actual retirement error remains unresolved; do not report reaped.
    pub fn retire(&mut self)->Result<()>{
        if self.retired{return Ok(())}
        self.documents.clear();
        if self.client.phase()!=LspPhase::Exited{self.client.transport_failed();}
        self.transport.retire()?;
        self.retired=true;Ok(())
    }
}
