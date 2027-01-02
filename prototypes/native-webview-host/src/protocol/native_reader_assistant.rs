//! Dedicated reader owned-dialog request wire. Strict bounded span parser
//! (same JSON subset as native_task) so unknown/duplicate members cannot
//! become an alternate native command. No source/path/profile/approval.
pub const READER_ASSISTANT_ENTRY:&str="/reader-assistant/assistant.html";
pub const MAX_READER_ASSISTANT_REQUEST:usize=128*1024+2048;
pub const MAX_READER_ASSISTANT_SNAPSHOT:usize=16*1024*1024+2048;
const MAX_ID:u64=9_007_199_254_740_991;
fn safe(n:u64)->bool{n>0&&n<=MAX_ID}
fn decimal(s:&str)->Option<u64>{let n=s.parse::<u64>().ok()?;(n>0&&n.to_string()==s).then_some(n)}
pub fn valid_reader_assistant_scope(s:&str)->bool{super::native_reader::canonical_uuid(s,true)}
fn uuid(s:&str)->bool{valid_reader_assistant_scope(s)}
pub fn classify_reader_assistant_asset<'a>(method:&str,path:&'a str,query:Option<&str>,body:usize)->Option<&'a str>{
 if method!="GET"||body!=0||query.is_some(){return None}
 let leaf=path.strip_prefix("/reader-assistant/")?;
 let admitted=matches!(leaf,"assistant.html"|"main.js"|"styles.css")||super::asset_catalog::angular_chunk_name(leaf)||
  if let Some(icon)=leaf.strip_prefix("icons/"){icon.strip_suffix(".svg").is_some_and(|s|!s.is_empty()&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-'))}
  else{super::asset_catalog::role_media_icon(leaf).is_some()};
 admitted.then(||&path[1..])
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ReaderAssistantRequest{
 Read{binding:String,request_id:u64},Command{binding:String,request_id:u64,scope:String,revision:u64}
}
impl ReaderAssistantRequest{
 pub fn binding(&self)->&str{match self{Self::Read{binding,..}|Self::Command{binding,..}=>binding}}
 pub fn request_id(&self)->u64{match self{Self::Read{request_id,..}|Self::Command{request_id,..}=>*request_id}}
}
#[derive(Clone,Copy)]enum Token<'a>{String(&'a[u8]),Integer(u64),Object(&'a[u8])}
struct Parser<'a>{bytes:&'a[u8],pos:usize}
type Fields<'a>=Vec<(&'a str,Token<'a>)>;
impl<'a> Parser<'a>{
 fn ws(&mut self){while self.bytes.get(self.pos).is_some_and(|b|matches!(b,b' '|b'\n'|b'\r'|b'\t')){self.pos+=1;}}
 fn take(&mut self,b:u8)->Option<()>{self.ws();if self.bytes.get(self.pos).copied()!=Some(b){return None}self.pos+=1;Some(())}
 fn hex4(&mut self)->Option<u16>{
  let end=self.pos.checked_add(4)?;let s=std::str::from_utf8(self.bytes.get(self.pos..end)?).ok()?;
  if !s.bytes().all(|b|b.is_ascii_hexdigit()){return None}let n=u16::from_str_radix(s,16).ok()?;self.pos=end;Some(n)
 }
 fn quoted(&mut self)->Option<&'a[u8]>{
  self.take(b'"')?;let start=self.pos;
  while let Some(&b)=self.bytes.get(self.pos){
   self.pos+=1;
   match b{
    b'"'=>return Some(&self.bytes[start..self.pos-1]),
    b'\\'=>{
     let escape=*self.bytes.get(self.pos)?;self.pos+=1;
     match escape{
      b'"'|b'\\'|b'/'|b'b'|b'f'|b'n'|b'r'|b't'=>{},
      b'u'=>{let unit=self.hex4()?;if (0xd800..=0xdbff).contains(&unit){
          if self.bytes.get(self.pos..self.pos.checked_add(2)?)?!=b"\\u"{return None}self.pos+=2;
          if !(0xdc00..=0xdfff).contains(&self.hex4()?){return None}
        }else if (0xdc00..=0xdfff).contains(&unit){return None}},
      _=>return None,
     }
    },0..=31=>return None,_=>{},
   }
  }None
 }
 fn token(&mut self,depth:usize)->Option<Token<'a>>{
  self.ws();match self.bytes.get(self.pos).copied()?{
   b'"'=>self.quoted().map(Token::String),
   b'{'=>{let start=self.pos;self.object(depth+1)?;Some(Token::Object(&self.bytes[start..self.pos]))},
   b'0'..=b'9'=>{let start=self.pos;while self.bytes.get(self.pos).is_some_and(|b|b.is_ascii_digit()){self.pos+=1}
     let s=std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;if s.len()>16||s.starts_with('0'){return None}
     let n=s.parse::<u64>().ok()?;safe(n).then_some(Token::Integer(n))},_=>None
  }
 }
 fn object(&mut self,depth:usize)->Option<Fields<'a>>{
  if depth>4{return None}self.take(b'{')?;let mut fields=Vec::with_capacity(8);
  loop{let key=self.quoted()?;if key.is_empty()||!key.iter().all(|b|b.is_ascii_alphanumeric()||*b==b'_')||fields.len()>=8{return None}
   let key=std::str::from_utf8(key).ok()?;if fields.iter().any(|(k,_)|*k==key){return None}
   self.take(b':')?;fields.push((key,self.token(depth)?));self.ws();match self.bytes.get(self.pos).copied()?{b'}'=>{self.pos+=1;return Some(fields)},b','=>self.pos+=1,_=>return None}
  }
 }
}
fn fields(bytes:&[u8])->Option<Fields<'_>>{
 if bytes.is_empty()||bytes.len()>MAX_READER_ASSISTANT_REQUEST{return None}std::str::from_utf8(bytes).ok()?;
 let mut p=Parser{bytes,pos:0};let result=p.object(1)?;p.ws();(p.pos==bytes.len()).then_some(result)
}
fn get<'a>(f:&Fields<'a>,key:&str)->Option<Token<'a>>{f.iter().find(|(k,_)|*k==key).map(|(_,v)|*v)}
fn simple<'a>(f:&Fields<'a>,key:&str)->Option<&'a str>{
 let Token::String(s)=get(f,key)?else{return None};if s.contains(&b'\\'){return None}std::str::from_utf8(s).ok()
}
fn uint(f:&Fields<'_>,key:&str)->Option<u64>{let Token::Integer(n)=get(f,key)?else{return None};Some(n)}
fn object<'a>(f:&Fields<'a>,key:&str)->Option<&'a[u8]>{let Token::Object(s)=get(f,key)?else{return None};Some(s)}
fn id(f:&Fields<'_>,key:&str)->Option<String>{let v=simple(f,key)?;uuid(v).then(||v.into())}
pub fn parse_reader_assistant_request(bytes:&[u8])->Option<(ReaderAssistantRequest,Option<&[u8]>)>{
 let f=fields(bytes)?;if uint(&f,"version")?!=1{return None}
 let binding=simple(&f,"binding")?;if !super::native_settings::valid_settings_binding(binding){return None}
 let binding=binding.to_owned();let request_id=uint(&f,"requestId")?;
 match simple(&f,"type")?{
  "reader.assistant.owner.read" if f.len()==4=>Some((ReaderAssistantRequest::Read{binding,request_id},None)),
  "reader.assistant.owner.command" if f.len()==5=>{
   let raw=object(&f,"intent")?;let intent=fields(raw)?;
   if intent.len()!=4||uint(&intent,"version")?!=1{return None}
   let scope=id(&intent,"scope")?;let revision=decimal(simple(&intent,"revision")?)?;
   let c=fields(object(&intent,"command")?)?;
   match simple(&c,"kind")?{
    "send" if c.len()==2&&matches!(get(&c,"question"),Some(Token::String(_)))=>{},
    "stop"|"allow-launch"|"deny-launch"|"allow-prompt"|"deny-prompt"|"summarize"|"retry-save"|"open-settings" if c.len()==1=>{},_=>return None
   }
   Some((ReaderAssistantRequest::Command{binding,request_id,scope,revision},Some(raw)))
  },_=>None
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 const B:&str="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
 const S:&str="1a244cd0-c3a8-4a79-a6ca-72d69b9169de";
 fn command(c:&str)->String{format!(r#"{{"version":1,"type":"reader.assistant.owner.command","binding":"{B}","requestId":1,"intent":{{"version":1,"scope":"{S}","revision":"7","command":{c}}}}}"#)}
 #[test] fn exact_dialog_wire(){
  let raw=command(r#"{"kind":"send","question":"中文\n question"}"#);
  let parsed=parse_reader_assistant_request(raw.as_bytes()).unwrap();
  assert!(matches!(parsed.0,ReaderAssistantRequest::Command{revision:7,..}));
  assert!(std::str::from_utf8(parsed.1.unwrap()).unwrap().contains(r#"中文\n question"#));
  for kind in ["stop","allow-launch","deny-launch","allow-prompt","deny-prompt","summarize","retry-save","open-settings"]{
   let c=format!(r#"{{"kind":"{kind}"}}"#);
   assert!(parse_reader_assistant_request(command(&c).as_bytes()).is_some());
  }
  assert!(parse_reader_assistant_request(command(r#"{"kind":"allow-launch","approved":true}"#).as_bytes()).is_none());
  for c in [r#"{"kind":"send","question":"x","question":"y"}"#,r#"{"kind":"send","question":"x","source":"x"}"#,r#"{"kind":"approve"}"#,r#"{"kind":"stop","question":"x"}"#,r#"{"kind":"send","question":"\uD800"}"#]{
   assert!(parse_reader_assistant_request(command(c).as_bytes()).is_none());
  }
 }
 #[test] fn isolated_assets(){
  assert_eq!(classify_reader_assistant_asset("GET",READER_ASSISTANT_ENTRY,None,0),Some("reader-assistant/assistant.html"));
  for p in ["/browser.html","/settings/settings.html","/reader-assistant/browser.html","/reader-assistant/api/preview","/reader-assistant/../main.js"]{
   assert!(classify_reader_assistant_asset("GET",p,None,0).is_none());
  }
 }
}
