//! Dedicated Add Agent owned-dialog request wire. Strict bounded span parser
//! (same JSON subset as native_task) so unknown/duplicate members cannot
//! become an alternate native command. No executable path, raw argv, install, probe, login or approval.
pub const ADD_AGENT_ENTRY:&str="/add-agent/add.html";
pub const MAX_ADD_AGENT_REQUEST:usize=3072;
pub const MAX_ADD_AGENT_SNAPSHOT:usize=16*1024;
const MAX_ID:u64=9_007_199_254_740_991;
fn safe(n:u64)->bool{n>0&&n<=MAX_ID}
pub fn valid_add_agent_scope(s:&str)->bool{super::native_reader::canonical_uuid(s,true)}
fn uuid(s:&str)->bool{valid_add_agent_scope(s)}
pub fn classify_add_agent_asset<'a>(method:&str,path:&'a str,query:Option<&str>,body:usize)->Option<&'a str>{
 if method!="GET"||body!=0||query.is_some(){return None}
 let leaf=path.strip_prefix("/add-agent/")?;
 let admitted=matches!(leaf,"add.html"|"main.js"|"styles.css")||super::asset_catalog::angular_chunk_name(leaf)||
  if let Some(icon)=leaf.strip_prefix("icons/"){icon.strip_suffix(".svg").is_some_and(|s|!s.is_empty()&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-'))}
  else{super::asset_catalog::role_media_icon(leaf).is_some()};
 admitted.then(||&path[1..])
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum AddAgentRequest{
 Read{binding:String,request_id:u64},Command{binding:String,request_id:u64,scope:String,revision:u64,intent_id:String}
}
impl AddAgentRequest{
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
 if bytes.is_empty()||bytes.len()>MAX_ADD_AGENT_REQUEST{return None}std::str::from_utf8(bytes).ok()?;
 let mut p=Parser{bytes,pos:0};let result=p.object(1)?;p.ws();(p.pos==bytes.len()).then_some(result)
}
fn get<'a>(f:&Fields<'a>,key:&str)->Option<Token<'a>>{f.iter().find(|(k,_)|*k==key).map(|(_,v)|*v)}
fn simple<'a>(f:&Fields<'a>,key:&str)->Option<&'a str>{
 let Token::String(s)=get(f,key)?else{return None};if s.contains(&b'\\'){return None}std::str::from_utf8(s).ok()
}
fn uint(f:&Fields<'_>,key:&str)->Option<u64>{let Token::Integer(n)=get(f,key)?else{return None};Some(n)}
fn object<'a>(f:&Fields<'a>,key:&str)->Option<&'a[u8]>{let Token::Object(s)=get(f,key)?else{return None};Some(s)}
fn id(f:&Fields<'_>,key:&str)->Option<String>{let v=simple(f,key)?;uuid(v).then(||v.into())}
pub fn parse_add_agent_request(bytes:&[u8])->Option<(AddAgentRequest,Option<&[u8]>)>{
 let f=fields(bytes)?;if uint(&f,"version")?!=1{return None}
 let binding=simple(&f,"binding")?;if !super::native_settings::valid_settings_binding(binding){return None}
 let binding=binding.to_owned();let request_id=uint(&f,"requestId")?;
 match simple(&f,"type")?{
  "add.agent.owner.read" if f.len()==4=>Some((AddAgentRequest::Read{binding,request_id},None)),
  "add.agent.owner.command" if f.len()==5=>{
   let raw=object(&f,"intent")?;if raw.len()>2048{return None}let intent=fields(raw)?;
   if intent.len()!=5||uint(&intent,"version")?!=1{return None}
   let scope=id(&intent,"scope")?;let revision=uint(&intent,"expectedRevision")?;let intent_id=id(&intent,"requestId")?;
   let c=fields(object(&intent,"command")?)?;
   match simple(&c,"kind")?{
    "browse_file"|"browse_folder"|"native_details"|"apply" if c.len()==1||c.len()==2&&matches!(get(&c,"name"),Some(Token::String(_)))=>{},
    "cancel" if c.len()==1=>{},
    "apply_detected" if c.len()==2&&matches!(simple(&c,"preset")?, "codex"|"antigravity"|"gemini"|"opencode")=>{},
    _=>return None,
   }
   Some((AddAgentRequest::Command{binding,request_id,scope,revision,intent_id},Some(raw)))
  },_=>None
 }
}
#[cfg(test)]mod tests{
 use super::*;
 const B:&str="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
 const S:&str="1a244cd0-c3a8-4a79-a6ca-72d69b9169de";
 const I:&str="bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
 fn command(c:&str)->String{format!(r#"{{"version":1,"type":"add.agent.owner.command","binding":"{B}","requestId":1,"intent":{{"version":1,"scope":"{S}","expectedRevision":7,"requestId":"{I}","command":{c}}}}}"#)}
 #[test]fn exact_closed_add_commands(){
  for c in [r#"{"kind":"apply","name":"Research Agent"}"#,r#"{"kind":"apply"}"#,r#"{"kind":"browse_file","name":""}"#,r#"{"kind":"browse_folder"}"#,r#"{"kind":"native_details"}"#,r#"{"kind":"cancel"}"#,r#"{"kind":"apply_detected","preset":"gemini"}"#]{
   let raw=command(c);assert!(matches!(parse_add_agent_request(raw.as_bytes()).map(|v|v.0),Some(AddAgentRequest::Command{revision:7,..})));
  }
  for c in [r#"{"kind":"apply","name":"x","name":"y"}"#,r#"{"kind":"browse_file","path":"/private"}"#,r#"{"kind":"apply_detected","preset":"other"}"#,r#"{"kind":"install"}"#,r#"{"kind":"authenticate"}"#,r#"{"kind":"approve"}"#,r#"{"kind":"cancel","name":"x"}"#,r#"{"kind":"apply","name":null}"#]{assert!(parse_add_agent_request(command(c).as_bytes()).is_none());}
 }
 #[test]fn isolated_assets(){
  assert_eq!(classify_add_agent_asset("GET",ADD_AGENT_ENTRY,None,0),Some("add-agent/add.html"));
  for p in ["/browser.html","/settings/settings.html","/reader-assistant/assistant.html","/archived-task/artifacts.html","/add-agent/browser.html","/add-agent/api/preview","/add-agent/../main.js"]{
   assert!(classify_add_agent_asset("GET",p,None,0).is_none());
  }
  assert!(classify_add_agent_asset("POST",ADD_AGENT_ENTRY,None,0).is_none());
 }
}
