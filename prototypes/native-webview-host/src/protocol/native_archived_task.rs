//! Closed ASCII wire for the dedicated sealed-result child. No user paths,
//! raw project/attempt IDs, arbitrary strings, unreviewed commands or RPC.
pub const ARCHIVED_TASK_ENTRY:&str="/archived-task/artifacts.html";
pub const MAX_ARCHIVED_TASK_REQUEST:usize=2048;
pub const MAX_ARCHIVED_TASK_SNAPSHOT:usize=256*1024;
const MAX_REV:u64=9_007_199_254_740_991;
pub fn valid_archived_task_view(v:&str)->bool{super::native_reader::canonical_uuid(v,true)}
pub fn classify_archived_task_asset<'a>(method:&str,path:&'a str,query:Option<&str>,body:usize)->Option<&'a str>{
 if method!="GET"||body!=0||query.is_some(){return None}
 let leaf=path.strip_prefix("/archived-task/")?;
 let admitted=matches!(leaf,"artifacts.html"|"main.js"|"styles.css")||super::asset_catalog::angular_chunk_name(leaf)||
  if let Some(icon)=leaf.strip_prefix("icons/"){icon.strip_suffix(".svg").is_some_and(|s|!s.is_empty()&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-'))}else{false};
 admitted.then(||&path[1..])
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ArchivedTaskCommand{Page{page:usize},Select{task_choice:String},Read{attempt_view:String,file_choice:String}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ArchivedTaskRequest{
 Initial{binding:String,result_view:String},
 Command{binding:String,result_view:String,expected_revision:u64,request_id:String,command:ArchivedTaskCommand}
}
impl ArchivedTaskRequest{
 pub fn binding(&self)->&str{match self{Self::Initial{binding,..}|Self::Command{binding,..}=>binding}}
 pub fn result_view(&self)->&str{match self{Self::Initial{result_view,..}|Self::Command{result_view,..}=>result_view}}
}
#[derive(Clone,Copy)]enum Token<'a>{Str(&'a str),Num(u64),Obj(&'a[u8])}
type Fields<'a>=Vec<(&'a str,Token<'a>)>;
struct Parser<'a>{b:&'a[u8],p:usize}
impl<'a> Parser<'a>{
 fn ws(&mut self){while self.b.get(self.p).is_some_and(|c|matches!(c,b' '|b'\n'|b'\r'|b'\t')){self.p+=1}}
 fn take(&mut self,v:u8)->Option<()>{self.ws();if self.b.get(self.p).copied()!=Some(v){return None}self.p+=1;Some(())}
 fn string(&mut self)->Option<&'a str>{self.take(b'"')?;let start=self.p;while let Some(&c)=self.b.get(self.p){self.p+=1;if c==b'"'{return std::str::from_utf8(&self.b[start..self.p-1]).ok()}if !c.is_ascii_alphanumeric()&&c!=b'-'&&c!=b'.'{return None}}None}
 fn token(&mut self,depth:usize)->Option<Token<'a>>{self.ws();match *self.b.get(self.p)?{
  b'"'=>self.string().map(Token::Str),
  b'{'=>{let start=self.p;self.object(depth+1)?;Some(Token::Obj(&self.b[start..self.p]))},
  b'0'..=b'9'=>{let start=self.p;while self.b.get(self.p).is_some_and(u8::is_ascii_digit){self.p+=1}
   let s=std::str::from_utf8(&self.b[start..self.p]).ok()?;if s.len()>16||s.len()>1&&s.starts_with('0'){return None}
   let n=s.parse().ok()?;(n<=MAX_REV).then_some(Token::Num(n))},_=>None}}
 fn object(&mut self,depth:usize)->Option<Fields<'a>>{
  if depth>2{return None}self.take(b'{')?;let mut f=Vec::with_capacity(8);
  loop{let k=self.string()?;if k.is_empty()||f.len()>=8||f.iter().any(|(key,_)|*key==k){return None}
   self.take(b':')?;f.push((k,self.token(depth)?));self.ws();match self.b.get(self.p).copied()?{b'}'=>{self.p+=1;return Some(f)},b','=>self.p+=1,_=>return None}}
 }
}
fn fields(b:&[u8])->Option<Fields<'_>>{if b.is_empty()||b.len()>MAX_ARCHIVED_TASK_REQUEST{return None}let mut p=Parser{b,p:0};let f=p.object(1)?;p.ws();(p.p==b.len()).then_some(f)}
fn get<'a>(f:&Fields<'a>,k:&str)->Option<Token<'a>>{f.iter().find(|(key,_)|*key==k).map(|(_,v)|*v)}
fn str<'a>(f:&Fields<'a>,k:&str)->Option<&'a str>{let Token::Str(s)=get(f,k)?else{return None};Some(s)}
fn num(f:&Fields<'_>,k:&str)->Option<u64>{let Token::Num(v)=get(f,k)?else{return None};Some(v)}
fn id(f:&Fields<'_>,k:&str)->Option<String>{let s=str(f,k)?;valid_archived_task_view(s).then(||s.into())}
pub fn parse_archived_task_request(raw:&[u8])->Option<ArchivedTaskRequest>{
 // The only string punctuation needed is the protocol type's dots; parser
 // accepts ASCII dot in strings, exact known values disallow it elsewhere.
 let f=fields(raw)?;if num(&f,"version")?!=1{return None}
 let b=str(&f,"binding")?;if !super::native_settings::valid_settings_binding(b){return None}
 let binding=b.to_owned();let result_view=id(&f,"resultView")?;
 match str(&f,"type")?{
  "sealed-task-artifact.initial" if f.len()==4=>Some(ArchivedTaskRequest::Initial{binding,result_view}),
  "sealed-task-artifact.request" if f.len()==7=>{
   let expected_revision=num(&f,"expectedRevision")?;if expected_revision==0{return None}
   let request_id=id(&f,"requestId")?;let Token::Obj(raw)=get(&f,"command")?else{return None};let c=fields(raw)?;
   let command=match str(&c,"kind")?{
    "page" if c.len()==2=>{let page=usize::try_from(num(&c,"page")?).ok()?;if page>=171{return None}ArchivedTaskCommand::Page{page}},
    "select" if c.len()==2=>ArchivedTaskCommand::Select{task_choice:id(&c,"taskChoice")?},
    "read" if c.len()==3=>ArchivedTaskCommand::Read{attempt_view:id(&c,"attemptView")?,file_choice:id(&c,"fileChoice")?},
    _=>return None,
   };Some(ArchivedTaskRequest::Command{binding,result_view,expected_revision,request_id,command})
  },_=>None,
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 const B:&str="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
 const V:&str="1a244cd0-c3a8-4a79-a6ca-72d69b9169de";
 const R:&str="2a244cd0-c3a8-4a79-a6ca-72d69b9169de";
 fn cmd(c:&str)->String{format!(r#"{{"version":1,"type":"sealed-task-artifact.request","binding":"{B}","resultView":"{V}","expectedRevision":1,"requestId":"{R}","command":{c}}}"#)}
 #[test]fn exact_archive_child_only(){
  assert!(matches!(parse_archived_task_request(format!(r#"{{"version":1,"type":"sealed-task-artifact.initial","binding":"{B}","resultView":"{V}"}}"#).as_bytes()),Some(ArchivedTaskRequest::Initial{..})));
  assert!(matches!(parse_archived_task_request(cmd(r#"{"kind":"page","page":0}"#).as_bytes()),Some(ArchivedTaskRequest::Command{command:ArchivedTaskCommand::Page{page:0},..})));
  assert!(parse_archived_task_request(cmd(&format!(r#"{{"kind":"read","attemptView":"{R}","fileChoice":"{V}"}}"#)).as_bytes()).is_some());
  for c in [r#"{"kind":"page","page":171}"#,r#"{"kind":"page","page":00}"#,r#"{"kind":"page","page":1,"page":2}"#,r#"{"kind":"page","page":1,"approved":true}"#,r#"{"kind":"read","path":"secret"}"#,r#"{"kind":"restore"}"#]{
   assert!(parse_archived_task_request(cmd(c).as_bytes()).is_none());
  }
  assert!(parse_archived_task_request(cmd(r#"{"kind":"page","page":0}"#).replace("\"expectedRevision\":1","\"expectedRevision\":0").as_bytes()).is_none());
 }
 #[test]fn dedicated_assets_no_browser_routes(){
  assert_eq!(classify_archived_task_asset("GET",ARCHIVED_TASK_ENTRY,None,0),Some("archived-task/artifacts.html"));
  for p in ["/browser.html","/settings/settings.html","/archived-task/api/preview","/archived-task/../main.js","/archived-task/assistant.html"]{assert!(classify_archived_task_asset("GET",p,None,0).is_none());}
 }
}
