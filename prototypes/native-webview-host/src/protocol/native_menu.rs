//! Closed top-level native menu messages, not a general WebView IPC/RPC API.
//! No application command numbers, file paths, role credentials, approval
//! receipts or arbitrary body fields. The actual owner still decides actions.
pub const MAX_MENU_BODY:usize=2048;
pub const MAX_SAFE_ID:u64=9_007_199_254_740_991;
#[derive(Clone,Copy,Debug,Eq,PartialEq,Hash)]
pub enum NativeMenuAction{
 NewLiterature,
 ImportLiteraturePackage,
 ImportZotero,
 ExportLiteraturePackage,
 OpenLibraryFolder,
 OpenEditableText,
 ReopenLibrary,
 Find,
 AdvancedSearch,
 BatchEdit,
 DuplicateFinder,
 ShowLibrary,
 ToggleInspector,
 ToggleColumns,
 ToggleReaderNavigation,
 LibraryConfiguration,
 SyncAndBackup,
 Plugins,
 Citations,
 LiteratureSearch,
 ShowResearch,
 AgentSettings,
 NewIndependentChat,
 Settings,
 About
}
impl NativeMenuAction{
 pub fn parse(value:&str)->Option<Self>{Some(match value{
 "new-literature"=>Self::NewLiterature,
 "import-literature-package"=>Self::ImportLiteraturePackage,
 "import-zotero"=>Self::ImportZotero,
 "export-literature-package"=>Self::ExportLiteraturePackage,
 "open-library-folder"=>Self::OpenLibraryFolder,
 "open-editable-text"=>Self::OpenEditableText,
 "reopen-library"=>Self::ReopenLibrary,
 "find"=>Self::Find,
 "advanced-search"=>Self::AdvancedSearch,
 "batch-edit"=>Self::BatchEdit,
 "duplicate-finder"=>Self::DuplicateFinder,
 "show-library"=>Self::ShowLibrary,
 "toggle-inspector"=>Self::ToggleInspector,
 "toggle-columns"=>Self::ToggleColumns,
 "toggle-reader-navigation"=>Self::ToggleReaderNavigation,
 "library-configuration"=>Self::LibraryConfiguration,
 "sync-and-backup"=>Self::SyncAndBackup,
 "plugins"=>Self::Plugins,
 "citations"=>Self::Citations,
 "literature-search"=>Self::LiteratureSearch,
 "show-research"=>Self::ShowResearch,
 "agent-settings"=>Self::AgentSettings,
 "new-independent-chat"=>Self::NewIndependentChat,
 "settings"=>Self::Settings,
 "about"=>Self::About,
 _=>return None
 })}
 pub fn as_str(self)->&'static str{match self{
 Self::NewLiterature=>"new-literature",
 Self::ImportLiteraturePackage=>"import-literature-package",
 Self::ImportZotero=>"import-zotero",
 Self::ExportLiteraturePackage=>"export-literature-package",
 Self::OpenLibraryFolder=>"open-library-folder",
 Self::OpenEditableText=>"open-editable-text",
 Self::ReopenLibrary=>"reopen-library",
 Self::Find=>"find",
 Self::AdvancedSearch=>"advanced-search",
 Self::BatchEdit=>"batch-edit",
 Self::DuplicateFinder=>"duplicate-finder",
 Self::ShowLibrary=>"show-library",
 Self::ToggleInspector=>"toggle-inspector",
 Self::ToggleColumns=>"toggle-columns",
 Self::ToggleReaderNavigation=>"toggle-reader-navigation",
 Self::LibraryConfiguration=>"library-configuration",
 Self::SyncAndBackup=>"sync-and-backup",
 Self::Plugins=>"plugins",
 Self::Citations=>"citations",
 Self::LiteratureSearch=>"literature-search",
 Self::ShowResearch=>"show-research",
 Self::AgentSettings=>"agent-settings",
 Self::NewIndependentChat=>"new-independent-chat",
 Self::Settings=>"settings",
 Self::About=>"about",
 }}
}
fn binding_ok(b:&str)->bool{b.len()==64&&b.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&b.bytes().any(|b|b!=b'0')}
fn id_ok(n:u64)->bool{(1..=MAX_SAFE_ID).contains(&n)}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeMenuIntent{binding:String,revision:u64,request_id:u64,action:NativeMenuAction}
impl NativeMenuIntent{
 pub fn binding(&self)->&str{&self.binding}
 pub fn revision(&self)->u64{self.revision}
 pub fn request_id(&self)->u64{self.request_id}
 pub fn action(&self)->NativeMenuAction{self.action}
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum NativeMenuRequest {Read,Intent(NativeMenuIntent)}
/// Native host projection only: constructed from the same actual owner
/// gate. A matching transport capability is not operation authority.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeMenuCapability{binding:String,revision:u64,actions:Vec<NativeMenuAction>}
impl NativeMenuCapability{
 pub fn new(binding:String,revision:u64,actions:Vec<NativeMenuAction>)->Option<Self>{
  if !binding_ok(&binding)||!id_ok(revision)||actions.len()>24||
      actions.iter().enumerate().any(|(i,x)|actions[..i].contains(x)){return None}
  Some(Self{binding,revision,actions})
 }
 pub fn binding(&self)->&str{&self.binding}
 pub fn revision(&self)->u64{self.revision}
 pub fn actions(&self)->&[NativeMenuAction]{&self.actions}
 pub fn matches(&self,intent:&NativeMenuIntent)->bool{self.binding==intent.binding&&self.revision==intent.revision&&self.actions.contains(&intent.action)}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum NativeMenuOutcome{Rejected,HandlerReturned,HandlerFailed}
impl NativeMenuOutcome{pub fn as_str(self)->&'static str{match self{Self::Rejected=>"rejected",Self::HandlerReturned=>"handler-returned",Self::HandlerFailed=>"handler-failed"}}}

// All legitimate keys and enum values are ASCII without escape sequences.
// Reject JSON strings with escapes (including escaped duplicate keys), Unicode,
// noncanonical integer spelling, duplicate/extra/missing keys, nested values,
// signs/floats/exponents, and trailing data. No lossy parse-then-map overwrite.
#[derive(Clone,Copy)]enum Token<'a>{String(&'a str),Integer(u64)}
struct Flat<'a>{bytes:&'a[u8],pos:usize}
impl<'a> Flat<'a>{
 fn ws(&mut self){while self.bytes.get(self.pos).is_some_and(|b|matches!(b,b' '|b'\n'|b'\r'|b'\t')){self.pos+=1;}}
 fn take(&mut self,b:u8)->Option<()>{self.ws();if self.bytes.get(self.pos).copied()!=Some(b){return None}self.pos+=1;Some(())}
 fn string(&mut self)->Option<&'a str>{
  self.take(b'"')?;let start=self.pos;
  while let Some(&b)=self.bytes.get(self.pos){
   if b==b'"'{let s=std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;self.pos+=1;return Some(s)}
   if !(b.is_ascii_alphanumeric()||b==b'-'||b==b'.'){return None}
   self.pos+=1;
  }None
 }
 fn token(&mut self)->Option<Token<'a>>{
  self.ws();if self.bytes.get(self.pos)==Some(&b'"'){return self.string().map(Token::String)}
  let start=self.pos;while self.bytes.get(self.pos).is_some_and(|b|b.is_ascii_digit()){self.pos+=1}
  let s=std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
  if s.is_empty()||s.len()>16||(s.len()>1&&s.starts_with('0')){return None}
  let n=s.parse::<u64>().ok()?;id_ok(n).then_some(Token::Integer(n))
 }
}
pub fn parse_native_menu_request(bytes:&[u8])->Option<NativeMenuRequest>{
 if bytes.is_empty()||bytes.len()>MAX_MENU_BODY{return None}
 let mut p=Flat{bytes,pos:0};p.take(b'{')?;let mut fields=Vec::with_capacity(6);
 loop{
  let key=p.string()?;if fields.len()>=6||fields.iter().any(|(k,_)|*k==key){return None}
  p.take(b':')?;fields.push((key,p.token()?));p.ws();
  match p.bytes.get(p.pos).copied()?{b'}'=>{p.pos+=1;break},b','=>p.pos+=1,_=>return None}
 }
 p.ws();if p.pos!=bytes.len(){return None}
 let get=|key:&str|fields.iter().find(|(k,_)|*k==key).map(|(_,v)|*v);
 if !matches!(get("version"),Some(Token::Integer(1))){return None}
 match get("type")?{
  Token::String("workbench.menu.read") if fields.len()==2=>Some(NativeMenuRequest::Read),
  Token::String("workbench.menu.intent") if fields.len()==6=>{
   let Token::String(binding)=get("binding")? else{return None};
   let Token::Integer(revision)=get("revision")? else{return None};
   let Token::Integer(request_id)=get("requestId")? else{return None};
   let Token::String(action)=get("action")? else{return None};
   if !binding_ok(binding){return None}
   Some(NativeMenuRequest::Intent(NativeMenuIntent{binding:binding.into(),revision,request_id,action:NativeMenuAction::parse(action)?}))
  }
  _=>None
 }
}
/// Pure transport admission witness. Current publication is cleared on
/// physical conceal/document change, while the last identity and accepted
/// request sequence survive that clear. Cannot resurrect old same-revision
/// intents, change the advertised action set without a new revision, or
/// turn a matching capability into a native permission.
#[derive(Default)]
pub(crate) struct MenuProjectionGate{current:Option<NativeMenuCapability>,last:Option<NativeMenuCapability>,last_request:u64}
impl MenuProjectionGate{
 pub(crate) fn can_publish(&self,cap:&NativeMenuCapability)->bool{
  match self.last.as_ref(){
   Some(last) if last.binding==cap.binding=>{
    cap.revision>last.revision||cap.revision==last.revision&&last==cap
   },_=>true,
  }
 }
 pub(crate) fn publish(&mut self,cap:NativeMenuCapability)->bool{
  if !self.can_publish(&cap){return false}
  if self.last.as_ref().is_none_or(|last|last.binding!=cap.binding||last.revision!=cap.revision){self.last_request=0}
  self.current=Some(cap.clone());self.last=Some(cap);true
 }
 pub(crate) fn clear(&mut self){self.current=None;}
 pub(crate) fn matches(&self,intent:&NativeMenuIntent)->bool{self.current.as_ref().is_some_and(|cap|cap.matches(intent))}
 pub(crate) fn admit(&mut self,intent:&NativeMenuIntent)->bool{
  if !self.matches(intent)||intent.request_id<=self.last_request{return false}
  self.last_request=intent.request_id;true
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 fn intent()->String{format!(r#"{{"version":1,"type":"workbench.menu.intent","binding":"{}","revision":1,"requestId":2,"action":"open-editable-text"}}"#,"a".repeat(64))}
 #[test]fn exact_read_and_intent_schema(){
  assert_eq!(parse_native_menu_request(br#"{"type":"workbench.menu.read","version":1}"#),Some(NativeMenuRequest::Read));
  let NativeMenuRequest::Intent(i)=parse_native_menu_request(intent().as_bytes()).unwrap()else{panic!()};
  assert_eq!(i.action(),NativeMenuAction::OpenEditableText);assert_eq!(i.request_id(),2);
 }
 #[test]fn sidebar_create_is_one_closed_capability_not_a_generic_command(){
  let wire=intent().replace("open-editable-text","new-independent-chat");
  let NativeMenuRequest::Intent(request)=parse_native_menu_request(wire.as_bytes()).unwrap()else{panic!()};
  let mut gate=MenuProjectionGate::default();
  assert!(!gate.admit(&request));
  assert!(gate.publish(NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::AgentSettings]).unwrap()));
  assert!(!gate.admit(&request));
  assert!(parse_native_menu_request(wire.replace("\"requestId\":2","\"requestId\":2,\"profile\":\"raw\"").as_bytes()).is_none());
  let wire=wire.replace("\"revision\":1","\"revision\":2");
  let NativeMenuRequest::Intent(request)=parse_native_menu_request(wire.as_bytes()).unwrap()else{panic!()};
  assert!(gate.publish(NativeMenuCapability::new("a".repeat(64),2,vec![NativeMenuAction::NewIndependentChat]).unwrap()));
  assert!(gate.admit(&request));assert!(!gate.admit(&request));gate.clear();assert!(!gate.admit(&request));
 }
 #[test]fn rejects_foreign_values_duplicates_and_size(){
  for malformed in [
    intent().replace("open-editable-text","exec"),intent().replace("\"version\":1","\"version\":1,\"version\":1"),
    intent().replace("\"version\":1","\"version\":1,\"\\u0076ersion\":1"),
    intent().replace("\"revision\":1","\"revision\":1.0"),
    intent().replace("\"revision\":1","\"revision\":9007199254740992"),
    intent().replace("\"requestId\":2","\"requestId\":02"),
    intent().replace("\"requestId\":2","\"path\":\"C.foo\",\"requestId\":2"),
    intent().replace(&"a".repeat(64),&"0".repeat(64)),
    format!("{}x",intent()),format!("{}{}",intent()," ".repeat(MAX_MENU_BODY)),
    format!("{:?}",intent()),
  ]{assert!(parse_native_menu_request(malformed.as_bytes()).is_none(),"{malformed}")}
 }
 #[test]fn projection_clear_keeps_replay_fence_and_rejects_same_revision_drift(){
  let NativeMenuRequest::Intent(i)=parse_native_menu_request(intent().as_bytes()).unwrap()else{panic!()};
  let cap=NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::OpenEditableText]).unwrap();
  let mut gate=MenuProjectionGate::default();assert!(!gate.admit(&i));assert!(gate.publish(cap.clone()));
  assert!(gate.admit(&i));assert!(!gate.admit(&i));gate.clear();assert!(!gate.admit(&i));
  assert!(gate.publish(cap.clone()));assert!(!gate.admit(&i));
  assert!(!gate.publish(NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::Find]).unwrap()));
  assert!(gate.publish(NativeMenuCapability::new("a".repeat(64),2,vec![NativeMenuAction::Find]).unwrap()));
  assert!(!gate.publish(cap));assert!(!gate.admit(&i));
 }
 #[test]fn capability_matches_only_exact_revision_binding_action(){
  let NativeMenuRequest::Intent(i)=parse_native_menu_request(intent().as_bytes()).unwrap()else{panic!()};
  let cap=NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::OpenEditableText]).unwrap();
  assert!(cap.matches(&i));
  assert!(!NativeMenuCapability::new("a".repeat(64),2,vec![NativeMenuAction::OpenEditableText]).unwrap().matches(&i));
  assert!(!NativeMenuCapability::new("b".repeat(64),1,vec![NativeMenuAction::OpenEditableText]).unwrap().matches(&i));
  assert!(!NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::Find]).unwrap().matches(&i));
  assert!(NativeMenuCapability::new("a".repeat(64),1,vec![NativeMenuAction::Find,NativeMenuAction::Find]).is_none());
 }
}
