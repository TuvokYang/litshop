//! Closed native document open transport. Opaque aliases refer only to the
//! exact owner-issued literature row and attachment choice, never a path or
//! raw attachment/version identifier. Native owner still proves the source.
pub const MAX_READER_BODY:usize=2048;
const MAX_SAFE_ID:u64=9_007_199_254_740_991;
fn id_ok(n:u64)->bool{(1..=MAX_SAFE_ID).contains(&n)}
pub(crate) fn canonical_uuid(value:&str,v4:bool)->bool{
 let b=value.as_bytes();
 b.len()==36&&b.iter().enumerate().all(|(i,c)|if matches!(i,8|13|18|23){*c==b'-'}else{c.is_ascii_digit()||(b'a'..=b'f').contains(c)})
 &&value!="00000000-0000-0000-0000-000000000000"&&(!v4||b[14]==b'4'&&matches!(b[19],b'8'|b'9'|b'a'|b'b'))
}
fn revision(value:&str)->Option<u64>{let n=value.parse::<u64>().ok()?;(n>0&&n.to_string()==value).then_some(n)}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeReaderIntent{request_id:u64,item_id:String,item_revision:String,reader_owner:String,reader_view_revision:u64,target:String}
impl NativeReaderIntent{
 pub fn request_id(&self)->u64{self.request_id}
 pub fn item_id(&self)->&str{&self.item_id}
 pub fn item_revision(&self)->&str{&self.item_revision}
 pub fn reader_owner(&self)->&str{&self.reader_owner}
 pub fn reader_view_revision(&self)->u64{self.reader_view_revision}
 pub fn target(&self)->&str{&self.target}
}
#[derive(Clone,Copy)]pub(super) enum Token<'a>{String(&'a str),Integer(u64)}
pub(super) struct Flat<'a>{pub(super) bytes:&'a[u8],pub(super) pos:usize}
impl<'a> Flat<'a>{
 pub(super) fn ws(&mut self){while self.bytes.get(self.pos).is_some_and(|b|matches!(b,b' '|b'\n'|b'\r'|b'\t')){self.pos+=1;}}
 pub(super) fn take(&mut self,b:u8)->Option<()>{self.ws();if self.bytes.get(self.pos).copied()!=Some(b){return None}self.pos+=1;Some(())}
 pub(super) fn string(&mut self)->Option<&'a str>{
  self.take(b'"')?;let start=self.pos;
  while let Some(&b)=self.bytes.get(self.pos){
   if b==b'"'{let s=std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;self.pos+=1;return Some(s)}
   if !(b.is_ascii_alphanumeric()||b==b'-'||b==b'.'||b==b'_'){return None}
   self.pos+=1;
  }None
 }
 pub(super) fn token(&mut self)->Option<Token<'a>>{
  self.ws();if self.bytes.get(self.pos)==Some(&b'"'){return self.string().map(Token::String)}
  let start=self.pos;while self.bytes.get(self.pos).is_some_and(|b|b.is_ascii_digit()){self.pos+=1}
  let s=std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
  if s.is_empty()||s.len()>16||(s.len()>1&&s.starts_with('0')){return None}
  let n=s.parse::<u64>().ok()?;id_ok(n).then_some(Token::Integer(n))
 }
}


// Exact flat request. Closed grammar rejects duplicate fields (including
// escapes), arbitrary nested data, any operation other than actual open.
pub fn parse_native_reader_intent(bytes:&[u8])->Option<NativeReaderIntent>{
 if bytes.is_empty()||bytes.len()>MAX_READER_BODY{return None}
 let mut p=Flat{bytes,pos:0};p.take(b'{')?;let mut fields=Vec::with_capacity(9);
 loop{let key=p.string()?;if fields.len()>=9||fields.iter().any(|(k,_)|*k==key){return None}
  p.take(b':')?;fields.push((key,p.token()?));p.ws();match p.bytes.get(p.pos).copied()?{b'}'=>{p.pos+=1;break},b','=>p.pos+=1,_=>return None}}
 p.ws();if p.pos!=bytes.len()||fields.len()!=9{return None}
 let get=|key:&str|fields.iter().find(|(k,_)|*k==key).map(|(_,v)|*v);
 if !matches!(get("version"),Some(Token::Integer(1)))||!matches!(get("type"),Some(Token::String("workbench.reader.intent")))||!matches!(get("kind"),Some(Token::String("open_native_document"))){return None}
 let Token::Integer(request_id)=get("requestId")?else{return None};
 let Token::String(item_id)=get("itemId")?else{return None};
 let Token::String(item_revision)=get("expectedRevision")?else{return None};
 let Token::String(reader_owner)=get("readerOwner")?else{return None};
 let Token::Integer(reader_view_revision)=get("readerViewRevision")?else{return None};
 let Token::String(target)=get("target")?else{return None};
 if !canonical_uuid(item_id,false)||!canonical_uuid(reader_owner,true)||!canonical_uuid(target,true)||reader_owner==target{return None}
 revision(item_revision)?;
 Some(NativeReaderIntent{request_id,item_id:item_id.into(),item_revision:item_revision.into(),reader_owner:reader_owner.into(),reader_view_revision,target:target.into()})
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct ReaderProjection{pub(crate) read_serial:u64,item_id:String,item_revision:String,owner:String,view_revision:u64,targets:Vec<String>}
impl ReaderProjection{
 pub(crate) fn checked(read_serial:u64,item_id:String,item_revision:String,owner:String,view_revision:u64,mut targets:Vec<String>,default:Option<String>)->Option<Self>{
  if read_serial==0||!canonical_uuid(&item_id,false)||revision(&item_revision).is_none()||!canonical_uuid(&owner,true)||!id_ok(view_revision)||targets.len()>64||targets.is_empty()&&default.is_none()||
    targets.iter().enumerate().any(|(i,t)|!canonical_uuid(t,true)||t==&owner||targets[..i].contains(t)){return None}
  if let Some(default)=default{
   if !canonical_uuid(&default,true)||default==owner||targets.contains(&default){return None}
   targets.push(default);
  }
  Some(Self{read_serial,item_id,item_revision,owner,view_revision,targets})
 }
 fn matches(&self,intent:&NativeReaderIntent,serial:u64)->bool{self.read_serial==serial&&self.item_id==intent.item_id&&self.item_revision==intent.item_revision&&self.owner==intent.reader_owner&&self.view_revision==intent.reader_view_revision&&self.targets.contains(&intent.target)}
}
#[derive(Default)]
pub(crate) struct ReaderProjectionGate{current:Option<ReaderProjection>,last_request:u64,last_serial:u64}
impl ReaderProjectionGate{
 pub(crate) fn current(&self,serial:u64)->bool{self.current.as_ref().is_some_and(|p|p.read_serial==serial)}
 pub(crate) fn clear(&mut self){self.current=None;}
 pub(crate) fn new_document(&mut self){self.clear();self.last_request=0;}
 pub(crate) fn publish(&mut self,p:ReaderProjection,serial:u64)->bool{
  if p.read_serial!=serial||serial<=self.last_serial{return false}
  self.last_serial=serial;self.current=Some(p);true
 }
 pub(crate) fn offer(&mut self,intent:&NativeReaderIntent,serial:u64)->bool{
  if intent.request_id<=self.last_request||!self.matches(intent,serial){return false}
  self.last_request=intent.request_id;true
 }
 pub(crate) fn matches(&self,intent:&NativeReaderIntent,serial:u64)->bool{self.current.as_ref().is_some_and(|p|p.matches(intent,serial))}
 pub(crate) fn admit(&mut self,intent:&NativeReaderIntent,serial:u64)->bool{
  if !self.matches(intent,serial)||self.last_request!=intent.request_id{return false}self.clear();true
 }
}
#[cfg(test)]mod tests{
 use super::*;
 const ITEM:&str="12345678-aaaa-bbbb-cccc-123456789abc";const OWNER:&str="12345678-aaaa-4bbb-8ccc-123456789abc";const TARGET:&str="12345678-aaaa-4bbb-9ccc-123456789abc";
 fn intent(id:u64)->String{format!(r#"{{"version":1,"type":"workbench.reader.intent","requestId":{id},"kind":"open_native_document","itemId":"{ITEM}","expectedRevision":"18446744073709551615","readerOwner":"{OWNER}","readerViewRevision":1,"target":"{TARGET}"}}"#)}
 fn projection(serial:u64)->ReaderProjection{ReaderProjection::checked(serial,ITEM.into(),u64::MAX.to_string(),OWNER.into(),1,vec![TARGET.into()],None).unwrap()}
 #[test]fn only_exact_scoped_native_document_open(){let i=parse_native_reader_intent(intent(1).as_bytes()).unwrap();assert_eq!(i.target(),TARGET);assert_eq!(i.item_revision(),u64::MAX.to_string());}
 #[test]fn denies_unknown_paths_duplicate_fields_and_noncanonical_ids(){
  let s=intent(1);for bad in [s.replace("open_native_document","open_path"),s.replace(TARGET,"a.txt"),s.replace(TARGET,OWNER),s.replace(OWNER,ITEM),s.replace("\"version\":1","\"version\":1,\"version\":1"),
   s.replace("\"readerViewRevision\":1","\"readerViewRevision\":9007199254740992"),s.replace("\"expectedRevision\":\"18446744073709551615\"","\"expectedRevision\":\"18446744073709551616\""),
   s.replace("\"version\":1","\"version\":1,\"path\":\"private\""),s.replace("\"target\"","\"\\u0074arget\""),format!("{}{}",s," ".repeat(MAX_READER_BODY))]{assert!(parse_native_reader_intent(bad.as_bytes()).is_none(),"{bad}")}
 }
 #[test]fn default_reference_is_exact_distinct_one_use_alias_even_without_children(){
  let row=ITEM.to_owned();let owner=OWNER.to_owned();let rev="5".to_owned();
  assert!(ReaderProjection::checked(1,row.clone(),rev.clone(),owner.clone(),1,vec![],None).is_none());
  assert!(ReaderProjection::checked(1,row.clone(),rev.clone(),owner.clone(),1,vec![TARGET.into()],Some(TARGET.into())).is_none());
  assert!(ReaderProjection::checked(1,row.clone(),rev.clone(),owner.clone(),1,vec![],Some(OWNER.into())).is_none());
  let p=ReaderProjection::checked(1,row,rev,owner,1,vec![],Some(TARGET.into())).unwrap();
  let i=parse_native_reader_intent(intent(1).replace("18446744073709551615","5").as_bytes()).unwrap();
  let mut g=ReaderProjectionGate::default();assert!(g.publish(p,1));assert!(g.offer(&i,1));assert!(g.admit(&i,1));assert!(!g.admit(&i,1));
 }
 #[test]fn exact_delivered_serial_one_use_no_stale_republish(){
  let mut g=ReaderProjectionGate::default();let i=parse_native_reader_intent(intent(1).as_bytes()).unwrap();
  assert!(!g.offer(&i,1));assert!(!g.publish(projection(2),3));assert!(g.publish(projection(3),3));assert!(g.current(3));
  let foreign=parse_native_reader_intent(intent(2).replace(TARGET,"12345678-aaaa-4bbb-accc-123456789abc").as_bytes()).unwrap();assert!(!g.offer(&foreign,3));
  let other_owner=parse_native_reader_intent(intent(2).replace(OWNER,"12345678-aaaa-4bbb-bccc-123456789abc").as_bytes()).unwrap();assert!(!g.offer(&other_owner,3));
  assert!(!g.current(4));assert!(!g.offer(&i,4));assert!(g.offer(&i,3));assert!(!g.offer(&i,3));assert!(g.admit(&i,3));assert!(!g.admit(&i,3));assert!(!g.current(3));assert!(!g.publish(projection(3),3));
  assert!(g.publish(projection(4),4));assert!(!g.offer(&i,4));g.new_document();assert!(!g.current(4));assert!(!g.publish(projection(4),4));
  assert!(g.publish(projection(5),5));assert!(g.offer(&i,5));
 }
}
