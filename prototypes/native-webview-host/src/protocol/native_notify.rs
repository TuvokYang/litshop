//! Closed notification presentation messages. Only the actual native owner
//! can project or mutate its Notify object; this lane holds no file or tool authority.
pub const MAX_NOTIFY_BODY:usize=2048;
pub const MAX_NOTIFY_REPLY:usize=24*1024;
const MAX_SAFE_ID:u64=9_007_199_254_740_991;
fn id_ok(n:u64)->bool{(1..=MAX_SAFE_ID).contains(&n)}
fn scope_ok(value:&str)->bool{value.len()==64&&value.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&value.bytes().any(|b|b!=b'0')}
pub(crate) fn decimal(value:&str,zero:bool)->Option<u64>{let n=value.parse::<u64>().ok()?;if (!zero&&n==0)||n.to_string()!=value{return None}Some(n)}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum NativeNotifyCommand{Toggle,Mute,Clear,Remove(u64)}
impl NativeNotifyCommand{pub fn kind(self)->&'static str{match self{Self::Toggle=>"toggle",Self::Mute=>"mute",Self::Clear=>"clear",Self::Remove(_)=>"remove"}}}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeNotifyIntent{scope:String,epoch:u64,revision:u64,command:NativeNotifyCommand}
impl NativeNotifyIntent{pub fn scope(&self)->&str{&self.scope}pub fn epoch(&self)->u64{self.epoch}pub fn revision(&self)->u64{self.revision}pub fn command(&self)->NativeNotifyCommand{self.command}}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum NativeNotifyRequest{Read{request_id:u64},Intent{request_id:u64,intent:NativeNotifyIntent}}
impl NativeNotifyRequest{pub fn request_id(&self)->u64{match self{Self::Read{request_id}|Self::Intent{request_id,..}=>*request_id}}}
// Flat canonical ASCII transport. The actual owner body is reconstructed
// from this closed typed intent, matching NativeNotifyBridge's nested command.
// Duplicate/escaped keys, noncanonical numbers, arbitrary JSON and actions denied.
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

pub fn parse_native_notify_request(bytes:&[u8])->Option<NativeNotifyRequest>{
 if bytes.is_empty()||bytes.len()>MAX_NOTIFY_BODY{return None}
 let mut p=Flat{bytes,pos:0};p.take(b'{')?;let mut fields=Vec::with_capacity(8);
 loop{let key=p.string()?;if fields.len()>=8||fields.iter().any(|(k,_)|*k==key){return None}
  p.take(b':')?;fields.push((key,p.token()?));p.ws();match p.bytes.get(p.pos).copied()?{b'}'=>{p.pos+=1;break},b','=>p.pos+=1,_=>return None}}
 p.ws();if p.pos!=bytes.len(){return None}
 let get=|key:&str|fields.iter().find(|(k,_)|*k==key).map(|(_,v)|*v);
 if !matches!(get("version"),Some(Token::Integer(1))){return None}
 let Token::Integer(request_id)=get("requestId")?else{return None};
 match get("type")?{
  Token::String("workbench.notify.read") if fields.len()==3=>Some(NativeNotifyRequest::Read{request_id}),
  Token::String("workbench.notify.intent")=>{
   let Token::String(scope)=get("scope")?else{return None};
   let Token::String(epoch)=get("epoch")?else{return None};
   let Token::String(revision)=get("revision")?else{return None};
   let Token::String(kind)=get("command")?else{return None};
   if !scope_ok(scope){return None}
   let command=match kind{
    "toggle" if fields.len()==7=>NativeNotifyCommand::Toggle,
    "mute" if fields.len()==7=>NativeNotifyCommand::Mute,
    "clear" if fields.len()==7=>NativeNotifyCommand::Clear,
    "remove" if fields.len()==8=>{let Token::String(id)=get("id")?else{return None};NativeNotifyCommand::Remove(decimal(id,true)?)},
    _=>return None,
   };
   Some(NativeNotifyRequest::Intent{request_id,intent:NativeNotifyIntent{scope:scope.into(),epoch:decimal(epoch,false)?,revision:decimal(revision,false)?,command}})
  },_=>None
 }
}
/// Only validated actual owner projection bytes are accepted by the Windows
/// wrapper. Keep the scope/epoch fixed for this physical Notify owner.
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct NotifyReceipt{pub(crate) scope:String,pub(crate) epoch:u64,pub(crate) revision:u64,pub(crate) canonical:Vec<u8>}
impl NotifyReceipt{pub(crate) fn checked(scope:String,epoch:u64,revision:u64,canonical:Vec<u8>)->Option<Self>{
 if !scope_ok(&scope)||epoch==0||revision==0||canonical.len()>MAX_NOTIFY_REPLY{return None}
 Some(Self{scope,epoch,revision,canonical})
}}
#[derive(Default)]
pub(crate) struct NotifyProjectionGate{current:bool,last:Option<NotifyReceipt>,last_request:u64}
impl NotifyProjectionGate{
 pub(crate) fn current(&self)->bool{self.current}
 pub(crate) fn clear(&mut self){self.current=false;}
 pub(crate) fn new_document(&mut self){self.clear();self.last_request=0;}
 pub(crate) fn matches(&self,intent:&NativeNotifyIntent)->bool{self.current&&self.last.as_ref().is_some_and(|last|
 last.scope==intent.scope&&last.epoch==intent.epoch&&last.revision==intent.revision)}
 pub(crate) fn can_publish(&self,receipt:&NotifyReceipt)->bool{self.last.as_ref().is_none_or(|last|
 last.scope==receipt.scope&&last.epoch==receipt.epoch&&(receipt.revision>last.revision||receipt==last))}
 pub(crate) fn publish(&mut self,receipt:NotifyReceipt)->bool{
  if !self.can_publish(&receipt){return false}self.current=true;self.last=Some(receipt);true
 }
 pub(crate) fn offer(&mut self,request:&NativeNotifyRequest)->bool{
  if request.request_id()<=self.last_request{return false}
  if let NativeNotifyRequest::Intent{intent,..}=request{if !self.matches(intent){return false}}
  self.last_request=request.request_id();true
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn intent(id:u64,revision:u64)->String{format!(r#"{{"version":1,"type":"workbench.notify.intent","requestId":{id},"scope":"{}","epoch":"3","revision":"{revision}","command":"remove","id":"0"}}"#,"a".repeat(64))}
 fn receipt(rev:u64)->NotifyReceipt{NotifyReceipt::checked("a".repeat(64),3,rev,vec![1]).unwrap()}
 #[test]fn exact_read_and_scoped_remove(){assert_eq!(parse_native_notify_request(br#"{"version":1,"type":"workbench.notify.read","requestId":1}"#),Some(NativeNotifyRequest::Read{request_id:1}));let NativeNotifyRequest::Intent{intent,..}=parse_native_notify_request(intent(2,1).as_bytes()).unwrap()else{panic!()};assert_eq!(intent.command(),NativeNotifyCommand::Remove(0));}
 #[test]fn rejects_duplicate_foreign_and_noncanonical_intents(){
  let input=intent(2,1);for bad in [input.replace("remove","delete-file"),input.replace("\"version\":1","\"version\":1,\"version\":1"),
   input.replace("\"epoch\":\"3\"","\"epoch\":\"03\""),input.replace("\"revision\":\"1\"","\"revision\":\"0\""),
   input.replace("\"id\":\"0\"","\"id\":\"00\""),input.replace("\"id\":\"0\"","\"id\":\"/private\""),input.replace("\"id\":\"0\"","\"id\":\"0\",\"path\":\"x\""),
   input.replace("\"requestId\":2","\"requestId\":9007199254740992"),input.replace("\"scope\"","\"\\u0073cope\""),format!("{}{}",input," ".repeat(MAX_NOTIFY_BODY))]{assert!(parse_native_notify_request(bad.as_bytes()).is_none(),"{bad}")}
 }
 #[test]fn projection_same_scope_epoch_and_revision_monotonic_no_replay(){
  let mut gate=NotifyProjectionGate::default();let i=parse_native_notify_request(intent(2,1).as_bytes()).unwrap();
  assert!(!gate.offer(&i));assert!(gate.publish(receipt(1)));assert!(gate.current());assert!(gate.offer(&i));assert!(!gate.offer(&i));
  gate.clear();assert!(!gate.current());let newer=parse_native_notify_request(intent(3,1).as_bytes()).unwrap();assert!(!gate.offer(&newer));
  assert!(gate.publish(receipt(1)));assert!(!gate.offer(&i));assert!(gate.offer(&newer));
  let mut changed=receipt(1);changed.canonical.push(2);assert!(!gate.publish(changed));
  let mut foreign=receipt(2);foreign.epoch=4;assert!(!gate.publish(foreign));
  assert!(gate.publish(receipt(2)));assert!(!gate.publish(receipt(1)));assert!(!gate.offer(&newer));
  gate.new_document();assert!(!gate.current());assert!(!gate.offer(&newer));assert!(gate.publish(receipt(2)));assert!(gate.offer(&parse_native_notify_request(intent(1,2).as_bytes()).unwrap()));
 }
}
