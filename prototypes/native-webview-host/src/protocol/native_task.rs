//! Closed native task selection/action transport. Public read identities and
//! one actual owner projection only; no path, profile, launch, tool, review or
//! generic permission. The actual native owner gate still proves actor/route.
pub const MAX_TASK_TEXT:usize=128*1024;
pub const MAX_TASK_WIRE:usize=MAX_TASK_TEXT*6+2048;
const MAX_CONFIG_CHOICES:usize=64;
const MAX_ID:u64=9_007_199_254_740_991;
fn safe(n:u64)->bool{n>0&&n<=MAX_ID}
fn decimal(s:&str)->Option<u64>{let n=s.parse::<u64>().ok()?;(n>0&&n.to_string()==s).then_some(n)}
fn uuid(s:&str)->bool{super::native_reader::canonical_uuid(s,false)}
pub(crate) fn valid_task_offer_id(id:&str)->bool{super::native_reader::canonical_uuid(id,true)}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum NativeTaskSelection{
 Coordinator{project_id:String,generation:String,view_revision:u64,conversation_id:String,main_revision:String},
 Task{project_id:String,generation:String,view_revision:u64,task_id:String,task_revision:String},
 Independent{chat_id:String,catalog_revision:String},
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum NativeTaskOperation{Connect,Send,Stop,Close,ChooseModel(u64),ChooseThinking(u64)}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum NativeTaskRequest{Select{request_id:u64,selection:NativeTaskSelection,offer_id:String},Intent{request_id:u64,revision:u64,operation:NativeTaskOperation}}
impl NativeTaskRequest{pub fn request_id(&self)->u64{match self{Self::Select{request_id,..}|Self::Intent{request_id,..}=>*request_id}}}
// Small bounded *span* grammar, not general JSON transport. Objects at most
// 4 levels, keys unescaped ASCII, no duplicate/unknown keys, no arrays/null,
// numbers only safe positive canonical integers. Preserve original payload;
// only the explicit Send text may contain arbitrary JSON string escapes.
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
 if bytes.is_empty()||bytes.len()>MAX_TASK_WIRE{return None}std::str::from_utf8(bytes).ok()?;
 let mut p=Parser{bytes,pos:0};let result=p.object(1)?;p.ws();(p.pos==bytes.len()).then_some(result)
}
fn get<'a>(f:&Fields<'a>,key:&str)->Option<Token<'a>>{f.iter().find(|(k,_)|*k==key).map(|(_,v)|*v)}
fn simple<'a>(f:&Fields<'a>,key:&str)->Option<&'a str>{
 let Token::String(s)=get(f,key)?else{return None};if s.contains(&b'\\'){return None}std::str::from_utf8(s).ok()
}
fn uint(f:&Fields<'_>,key:&str)->Option<u64>{let Token::Integer(n)=get(f,key)?else{return None};Some(n)}
fn object<'a>(f:&Fields<'a>,key:&str)->Option<&'a[u8]>{let Token::Object(s)=get(f,key)?else{return None};Some(s)}
fn id(f:&Fields<'_>,key:&str)->Option<String>{let v=simple(f,key)?;uuid(v).then(||v.into())}
fn rev(f:&Fields<'_>,key:&str)->Option<String>{let v=simple(f,key)?;decimal(v)?;Some(v.into())}
pub fn parse_task_selection(bytes:&[u8])->Option<NativeTaskSelection>{
 if bytes.len()>2048{return None}let f=fields(bytes)?;
 match simple(&f,"kind")?{
  "coordinator" if f.len()==6=>Some(NativeTaskSelection::Coordinator{project_id:id(&f,"projectId")?,generation:rev(&f,"generation")?,view_revision:uint(&f,"viewRevision")?,conversation_id:id(&f,"conversationId")?,main_revision:rev(&f,"mainRevision")?}),
  "task" if f.len()==6=>Some(NativeTaskSelection::Task{project_id:id(&f,"projectId")?,generation:rev(&f,"generation")?,view_revision:uint(&f,"viewRevision")?,task_id:id(&f,"taskId")?,task_revision:rev(&f,"taskRevision")?}),
  "independent" if f.len()==3=>Some(NativeTaskSelection::Independent{chat_id:id(&f,"chatId")?,catalog_revision:rev(&f,"catalogRevision")?}),
  _=>None
 }
}
/// Returns exact original nested payload bytes, not reserialized model text.
/// Actual Windows ingress additionally decodes the bounded Send text and
/// native owner performs its existing domain validation. No raw actor identity.
pub fn parse_native_task_request(bytes:&[u8])->Option<(NativeTaskRequest,&[u8])>{
 let outer=fields(bytes)?;if uint(&outer,"version")?!=1{return None}
 let request_id=uint(&outer,"requestId")?;let payload=object(&outer,"payload")?;let request=fields(payload)?;
 if uint(&request,"version")?!=1{return None}
 let result=match simple(&outer,"type")?{
  "workbench.task.select" if outer.len()==5&&request.len()==3&&simple(&request,"type")?=="nativeOwner.select"=>{
    let offer_id=simple(&outer,"offerId")?;if !valid_task_offer_id(offer_id){return None}
    NativeTaskRequest::Select{request_id,selection:parse_task_selection(object(&request,"selection")?)?,offer_id:offer_id.into()}
  },
  "workbench.task.intent" if outer.len()==4&&simple(&request,"type")?=="nativeOwner.intent"=>{
   let revision=uint(&request,"revision")?;
   let operation=match simple(&request,"operation")?{
    "send" if request.len()==5&&matches!(get(&request,"text"),Some(Token::String(_)))=>NativeTaskOperation::Send,
    "connect" if request.len()==4=>NativeTaskOperation::Connect,
    "stop" if request.len()==4=>NativeTaskOperation::Stop,"close" if request.len()==4=>NativeTaskOperation::Close,
    "choose_model" if request.len()==5=>NativeTaskOperation::ChooseModel(uint(&request,"choice").filter(|n|*n<=MAX_CONFIG_CHOICES as u64)?),
    "choose_thinking" if request.len()==5=>NativeTaskOperation::ChooseThinking(uint(&request,"choice").filter(|n|*n<=MAX_CONFIG_CHOICES as u64)?),
    _=>return None,
   };
   NativeTaskRequest::Intent{request_id,revision,operation}
  },_=>return None
 };Some((result,payload))
}
/// Closed, display-only data sent by the existing native task owner. It
/// neither names a profile/session identity nor participates in permissions.
#[derive(Clone,Debug,PartialEq)]
pub(crate) struct TaskDisplay{
 pub(crate) revision:u64,pub(crate) runtime_revision:String,pub(crate) model:Option<String>,pub(crate) thinking:Option<String>,
 pub(crate) context:Option<TaskDisplayContext>,pub(crate) rounds:Option<u64>,pub(crate) tool_calls:Option<u64>,
 pub(crate) average_wall_tps:Option<f64>,pub(crate) capabilities:Option<TaskDisplayCapabilities>,pub(crate) cache_warning:Option<bool>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskDisplayContext{
 pub(crate) used:u64,pub(crate) size:u64,pub(crate) tools:Option<u64>,pub(crate) conversation:Option<u64>,
 pub(crate) system_prompt:Option<u64>,pub(crate) mcp:Option<u64>,pub(crate) unclassified:Option<u64>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskDisplayCapabilities{pub(crate) text:bool,pub(crate) image:bool,pub(crate) embedded_resource:bool,pub(crate) audio:bool}
fn display_label(value:&str)->bool{
 let lower=value.to_ascii_lowercase();
 !value.is_empty()&&value.len()<=96&&value==value.trim()&&
 value.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.'|'('|')'|'+'|','|'%'|'·'))&&
 !["sk-","sk_","aiza","ghp_","gho_","github_pat_"].iter().any(|prefix|lower.contains(prefix))&&
 !(value.len()>=32&&value.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'))
}
impl TaskDisplay{
 fn runtime(&self)->Option<u64>{let n=self.runtime_revision.parse::<u64>().ok()?;(n.to_string()==self.runtime_revision).then_some(n)}
 fn valid(&self,revision:u64)->bool{
  if self.revision!=revision||self.runtime().is_none()||!safe(revision)||
   self.model.as_deref().is_some_and(|v|!display_label(v))||self.thinking.as_deref().is_some_and(|v|!display_label(v))||
   [self.rounds,self.tool_calls].into_iter().flatten().any(|n|n>MAX_ID)||
   self.average_wall_tps.is_some_and(|n|!n.is_finite()||n<0.||n>MAX_ID as f64){return false}
  if let Some(c)=&self.context{
   if c.size==0||c.size>MAX_ID||c.used>MAX_ID{return false}
   let parts=[c.tools,c.conversation,c.system_prompt,c.mcp];
   if parts.iter().flatten().any(|n|*n>MAX_ID){return false}
   match c.unclassified{
    Some(n) if n<=MAX_ID&&parts.iter().any(Option::is_some)&&parts.into_iter().flatten().try_fold(n,|a,b|a.checked_add(b))==Some(c.used)=>{},
    None if parts.iter().all(Option::is_none)=>{},
    _=>return false,
   }
  }
  true
 }
}
// Directory is independent of the action projection and runtime modalities.
const MAX_DIRECTORY_ROWS:usize=1152;
const MAX_DIRECTORY_TEXT:usize=128*1024;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskCapabilityRow{pub(crate) kind:String,pub(crate) title:String,pub(crate) description:String,pub(crate) loaded:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskCapabilityDirectory{pub(crate) revision:u64,pub(crate) observation:u64,pub(crate) rows:Vec<TaskCapabilityRow>}
fn public_capability_text(s:&str)->bool{
    if s.is_empty()||s!=s.trim()||s.len()>1024||s.chars().any(|c|c.is_control()||matches!(c,
        '\u{00ad}'|'\u{034f}'|'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{e0000}'..='\u{e007f}')){return false}
    // The actual catalog already applies portable-path and ResultGuard checks.
    // Also deny obvious raw credentials/local locators at this closed wire.
    let lower=s.to_ascii_lowercase();
    if ["file:","~/","~\\","$home","${home}","$userprofile","${userprofile}","%userprofile%","%appdata%","%localappdata%","http://localhost","https://localhost","http://127.0.0.1","https://127.0.0.1","http://[::1]","https://[::1]"].iter().any(|p|lower.contains(p)){return false}
    if s.split(|c:char|c.is_whitespace()||matches!(c,'"'|'\''|'`'|'('|')'|'['|']'|'{'|'}'|'='|','|';'|'：'|'，'|'（'|'）')).any(|t|{
        let b=t.as_bytes();
        (t.starts_with('/')&&b.len()>1)||(t.starts_with("\\")&&b.len()>1)||
        b.len()>2&&b[0].is_ascii_alphabetic()&&b[1]==b':'&&matches!(b[2],b'/'|b'\\')
    }){return false}
    !lower.split(|c:char|!c.is_ascii_alphanumeric()&&!matches!(c,'_'|'-')).any(|token|
        [("sk-proj-",24),("sk-",20),("sk_",20),("aiza",20),("ghp_",30),("gho_",30),("github_pat_",30),("xoxb-",20),("akia",16)].iter().any(|(prefix,n)|token.strip_prefix(prefix).is_some_and(|tail|tail.len()>=*n)))
}
impl TaskCapabilityDirectory{
 fn valid(&self,revision:u64)->bool{
  if self.revision!=revision||!safe(revision)||!safe(self.observation)||self.rows.len()>MAX_DIRECTORY_ROWS{return false}
  let mut bytes=0usize;
  for row in &self.rows{
   if !matches!(row.kind.as_str(),"mcp"|"subagent"|"skill"|"workflow")||!public_capability_text(&row.title)||!public_capability_text(&row.description){return false}
   bytes=match bytes.checked_add(row.title.len()).and_then(|n|n.checked_add(row.description.len())){Some(n) if n<=MAX_DIRECTORY_TEXT=>n,_=>return false};
  }
  true
 }
}
// Exact user-selectable configuration, not a display modality or
// model profile. Only per-observation slots and public labels are published.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskConfigChoice {pub(crate) slot:u64,pub(crate) label:String,pub(crate) selected:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskConfigGroup {pub(crate) kind:String,pub(crate) current_label:String,pub(crate) choices:Vec<TaskConfigChoice>}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TaskConfiguration {pub(crate) revision:u64,pub(crate) groups:Vec<TaskConfigGroup>}
impl TaskConfiguration {
 fn valid(&self,revision:u64)->bool{
  if self.revision!=revision||!safe(revision)||self.groups.is_empty()||self.groups.len()>2{return false}
  let mut prior=None;
  for group in &self.groups{
   let rank=match group.kind.as_str(){"model"=>0,"thinking"=>1,_=>return false};
   if prior.is_some_and(|old|rank<=old)||!display_label(&group.current_label)||group.choices.len()<2||group.choices.len()>MAX_CONFIG_CHOICES{return false}
   prior=Some(rank);
   let mut labels=std::collections::BTreeSet::new();
   let mut selected=0;
   for (i,choice) in group.choices.iter().enumerate(){
    if choice.slot!=(i+1) as u64||!display_label(&choice.label)||!labels.insert(choice.label.as_str()){return false}
    if choice.selected{selected+=1;if group.current_label!=choice.label{return false}}
   }
   if selected!=1{return false}
  }
  true
 }
 fn permits(&self,operation:NativeTaskOperation)->bool{
  let (kind,slot)=match operation{NativeTaskOperation::ChooseModel(slot)=>("model",slot),NativeTaskOperation::ChooseThinking(slot)=>("thinking",slot),_=>return false};
  self.groups.iter().find(|group|group.kind==kind).is_some_and(|group|group.choices.iter().any(|c|c.slot==slot&&!c.selected))
 }
}
#[derive(Clone,Debug,PartialEq)]
pub(crate) struct TaskProjection{pub(crate) revision:u64,pub(crate) selection:NativeTaskSelection,pub(crate) kind:String,pub(crate) connect:bool,pub(crate) send:bool,pub(crate) stop:bool,pub(crate) close:bool,pub(crate) display:Option<TaskDisplay>,pub(crate) capability_directory:Option<TaskCapabilityDirectory>,pub(crate) configuration:Option<TaskConfiguration>}
impl TaskProjection{
 pub(crate) fn checked(revision:u64,selection:NativeTaskSelection,kind:String,connect:bool,send:bool,stop:bool,close:bool)->Option<Self>{
  let kind_ok=match &selection{NativeTaskSelection::Coordinator{..}=>kind=="coordinator",NativeTaskSelection::Independent{..}=>kind=="independent",
    NativeTaskSelection::Task{..}=>matches!(kind.as_str(),"manual"|"pending_task"|"running_task")};
  if !safe(revision)||!kind_ok||matches!(kind.as_str(),"pending_task"|"running_task")&&(connect||send||stop||close)
   ||connect&&(!matches!(kind.as_str(),"coordinator"|"manual"|"independent")||send||stop||close){return None}Some(Self{revision,selection,kind,connect,send,stop,close,display:None,capability_directory:None,configuration:None})
 }
 pub(crate) fn with_display(mut self,display:TaskDisplay)->Option<Self>{
  if self.connect||matches!(self.kind.as_str(),"pending_task"|"running_task")||!display.valid(self.revision){return None}
  self.display=Some(display);Some(self)
 }
 pub(crate) fn with_capability_directory(mut self,directory:TaskCapabilityDirectory)->Option<Self>{
  if self.connect||self.kind=="pending_task"||!directory.valid(self.revision){return None}
  self.capability_directory=Some(directory);Some(self)
 }
 pub(crate) fn with_configuration(mut self,configuration:TaskConfiguration)->Option<Self>{
  if self.kind!="independent"||self.connect||self.stop||!self.close||!configuration.valid(self.revision){return None}
  self.configuration=Some(configuration);Some(self)
 }
 fn same_authority(&self,other:&Self)->bool{
  self.revision==other.revision&&self.selection==other.selection&&self.kind==other.kind&&self.connect==other.connect&&self.send==other.send&&self.stop==other.stop&&self.close==other.close&&self.configuration==other.configuration
 }
 fn permits(&self,revision:u64,operation:NativeTaskOperation)->bool{self.revision==revision&&match operation{NativeTaskOperation::Connect=>self.connect,NativeTaskOperation::Send=>self.send,NativeTaskOperation::Stop=>self.stop,NativeTaskOperation::Close=>self.close,op@NativeTaskOperation::ChooseModel(_)|op@NativeTaskOperation::ChooseThinking(_)=>self.configuration.as_ref().is_some_and(|c|c.permits(op))}}
}
#[derive(Default)]
pub(crate) struct TaskProjectionGate{
 offered:Option<(u64,NativeTaskSelection,String)>,confirmed:bool,last_offered:Option<(u64,NativeTaskSelection,String)>,selected_serial:u64,publication:Option<TaskProjection>,last:Option<TaskProjection>,last_display:Option<TaskDisplay>,last_directory:Option<TaskCapabilityDirectory>,consumed_revision:u64,last_request:u64,
}
impl TaskProjectionGate{
 pub(crate) fn clear(&mut self){self.offered=None;self.confirmed=false;self.publication=None;}
 pub(crate) fn withdraw_actions(&mut self){self.publication=None;}
 pub(crate) fn new_document(&mut self){self.clear();self.last_request=0;}
 pub(crate) fn offer_selection(&mut self,selection:NativeTaskSelection,serial:u64,offer_id:&str)->bool{
  if serial==0||!valid_task_offer_id(offer_id){return false}
  if self.offered.as_ref()==Some(&(serial,selection.clone(),offer_id.to_owned())){return true}
  if self.last_offered.as_ref().is_some_and(|(old,_,_)|serial<=*old){return false}
  self.publication=None;self.confirmed=false;self.last_offered=Some((serial,selection.clone(),offer_id.to_owned()));self.offered=Some((serial,selection,offer_id.to_owned()));true
 }
 /// Native owner installed the exact retained read receipt after response
 /// delivery and staged offer; only now may the renderer select this row.
 pub(crate) fn confirm_offer(&mut self,selection:&NativeTaskSelection,serial:u64,offer_id:&str)->bool{
  if self.confirmed||self.offered.as_ref()!=Some(&(serial,selection.clone(),offer_id.to_owned())){return false}
  self.confirmed=true;true
 }
 pub(crate) fn offer_current(&self,selection:&NativeTaskSelection,serial:u64,offer_id:&str)->bool{
  self.confirmed&&self.offered.as_ref()==Some(&(serial,selection.clone(),offer_id.to_owned()))
 }
 pub(crate) fn current(&self,serial:u64)->bool{self.confirmed&&self.offered.as_ref().is_some_and(|(s,_,_)|*s==serial)&&self.publication.is_some()}
 pub(crate) fn current_running_selection(&self,serial:u64)->Option<&NativeTaskSelection>{
  if !self.current(serial){return None}
  let p=self.publication.as_ref()?;
  (p.kind=="running_task"&&self.offered.as_ref().is_some_and(|(s,sel,_)|*s==serial&&*sel==p.selection)).then_some(&p.selection)
 }
 pub(crate) fn can_publish(&self,p:&TaskProjection,serial:u64)->bool{
  self.confirmed&&self.offered.as_ref().is_some_and(|(s,sel,_)|*s==serial&&*sel==p.selection)&&p.revision>self.consumed_revision&&
  self.last.as_ref().is_none_or(|last|p.revision>last.revision||p.same_authority(last))&&
  p.display.as_ref().is_none_or(|next|next.valid(p.revision)&&!p.connect&&!matches!(p.kind.as_str(),"pending_task"|"running_task")&&
   self.last_display.as_ref().filter(|old|old.revision==p.revision).is_none_or(|old|next.runtime()>old.runtime()||next==old))&&
  p.capability_directory.as_ref().is_none_or(|next|next.valid(p.revision)&&!p.connect&&p.kind!="pending_task"&&
   self.last_directory.as_ref().filter(|old|old.revision==p.revision).is_none_or(|old|next.observation>old.observation||next==old))&&
  p.configuration.as_ref().is_none_or(|c|c.valid(p.revision)&&p.kind=="independent"&&!p.connect&&!p.stop&&p.close)
 }
 pub(crate) fn publish(&mut self,p:TaskProjection,serial:u64)->bool{
  if !self.can_publish(&p,serial){return false}
  if self.last.as_ref().is_none_or(|old|old.revision!=p.revision){self.last_display=None;self.last_directory=None;}
  if let Some(display)=p.display.as_ref(){self.last_display=Some(display.clone());}
  if let Some(directory)=p.capability_directory.as_ref(){self.last_directory=Some(directory.clone());}
  self.last=Some(p.clone());self.publication=Some(p);true
 }
 pub(crate) fn matches(&self,request:&NativeTaskRequest,serial:u64)->bool{
  if !self.confirmed{return false}
  let Some((bound,s,token))=self.offered.as_ref()else{return false};if *bound!=serial{return false}
  match request{
   NativeTaskRequest::Select{selection,offer_id,..}=>selection==s&&offer_id==token&&self.selected_serial!=serial,
   NativeTaskRequest::Intent{revision,operation,..}=>self.publication.as_ref().is_some_and(|p|p.selection==*s&&p.permits(*revision,*operation)),
  }
 }
 pub(crate) fn offer_request(&mut self,request:&NativeTaskRequest,serial:u64)->bool{
  if request.request_id()<=self.last_request||!self.matches(request,serial){return false}self.last_request=request.request_id();true
 }
 pub(crate) fn admit(&mut self,request:&NativeTaskRequest,serial:u64)->bool{
  if self.last_request!=request.request_id()||!self.matches(request,serial){return false}
  match request{NativeTaskRequest::Select{..}=>self.selected_serial=serial,NativeTaskRequest::Intent{revision,..}=>self.consumed_revision=*revision}
  self.publication=None;true
 }
}
#[cfg(test)]mod tests{
 use super::*;
 const CHAT:&str="12345678-aaaa-bbbb-cccc-123456789abc";const OFFER:&str="12345678-aaaa-4bbb-8ccc-123456789abc";const OTHER:&str="12345678-aaaa-4bbb-9ccc-123456789abc";
 fn selection()->String{format!(r#"{{"kind":"independent","chatId":"{CHAT}","catalogRevision":"18446744073709551615"}}"#)}
 fn select(id:u64)->String{format!(r#"{{"version":1,"type":"workbench.task.select","requestId":{id},"offerId":"{OFFER}","payload":{{"version":1,"type":"nativeOwner.select","selection":{}}}}}"#,selection())}
 fn action(id:u64,revision:u64)->String{format!(r#"{{"version":1,"type":"workbench.task.intent","requestId":{id},"payload":{{"version":1,"type":"nativeOwner.intent","revision":{revision},"operation":"stop"}}}}"#)}
 fn display(revision:u64,runtime:u64)->TaskDisplay{
  TaskDisplay{revision,runtime_revision:runtime.to_string(),model:Some("GPT 6.3".into()),thinking:Some("High".into()),
    context:Some(TaskDisplayContext{used:100,size:200,tools:Some(20),conversation:None,system_prompt:Some(10),mcp:None,unclassified:Some(70)}),
    rounds:Some(0),tool_calls:Some(3),average_wall_tps:Some(23.5),
    capabilities:Some(TaskDisplayCapabilities{text:true,image:false,embedded_resource:true,audio:false}),cache_warning:Some(false)}
 }
 fn directory(revision:u64,observation:u64)->TaskCapabilityDirectory{
  TaskCapabilityDirectory{revision,observation,rows:vec![
   TaskCapabilityRow{kind:"mcp".into(),title:"Search papers".into(),description:"Frozen search tool".into(),loaded:true},
   TaskCapabilityRow{kind:"skill".into(),title:"Read paper".into(),description:"Workspace review skill".into(),loaded:false}]}
 }
 #[test]fn directory_observation_is_read_only_and_retraction_retains_fence(){
  let selection=parse_task_selection(selection().as_bytes()).unwrap();let mut gate=TaskProjectionGate::default();
  assert!(gate.offer_selection(selection.clone(),2,OFFER));assert!(gate.confirm_offer(&selection,2,OFFER));
  let base=TaskProjection::checked(4,selection.clone(),"independent".into(),false,true,false,true).unwrap();
  let initial=base.clone().with_capability_directory(directory(4,1)).unwrap();
  assert!(gate.publish(initial.clone(),2));let higher=base.clone().with_capability_directory(directory(4,3)).unwrap();assert!(gate.publish(higher,2));
  assert!(!gate.publish(initial,2));assert!(gate.publish(base.clone(),2)); // unavailable, not a fabricated empty list
  assert!(!gate.publish(base.clone().with_capability_directory(directory(4,2)).unwrap(),2));
  let empty=TaskCapabilityDirectory{revision:4,observation:4,rows:vec![]};assert!(gate.publish(base.clone().with_capability_directory(empty).unwrap(),2));
  let request=NativeTaskRequest::Intent{request_id:1,revision:4,operation:NativeTaskOperation::Send};
  assert!(gate.offer_request(&request,2));assert!(gate.admit(&request,2));
  assert!(!gate.publish(base.with_capability_directory(directory(4,5)).unwrap(),2));
 }
 #[test]fn directory_shape_bounds_and_never_adds_running_task_rights(){
  let selection=NativeTaskSelection::Task{project_id:"12345678-aaaa-bbbb-cccc-123456789abc".into(),generation:"1".into(),view_revision:1,task_id:"12345678-aaaa-bbbb-cccc-123456789abd".into(),task_revision:"1".into()};
  let running=TaskProjection::checked(1,selection.clone(),"running_task".into(),false,false,false,false).unwrap();
  let shown=running.clone().with_capability_directory(directory(1,1)).unwrap();
  for op in [NativeTaskOperation::Connect,NativeTaskOperation::Send,NativeTaskOperation::Stop,NativeTaskOperation::Close]{assert!(!shown.permits(1,op))}
  assert!(TaskProjection::checked(1,selection.clone(),"pending_task".into(),false,false,false,false).unwrap().with_capability_directory(directory(1,1)).is_none());
  let valid=directory(1,1);for bad in ["", "/home/private", "C:\\Users\\secret", "file:///private", "sk-proj-SyntheticToken0123456789Secret"]{
   let mut d=valid.clone();d.rows[0].description=bad.into();assert!(running.clone().with_capability_directory(d).is_none());
  }
  let mut bad=valid.clone();bad.rows[0].kind="tool".into();assert!(running.clone().with_capability_directory(bad).is_none());
  let mut bad=valid.clone();bad.rows=vec![bad.rows[0].clone();MAX_DIRECTORY_ROWS+1];assert!(running.clone().with_capability_directory(bad).is_none());
  let mut bad=valid.clone();bad.rows=vec![TaskCapabilityRow{kind:"skill".into(),title:"a".repeat(1024),description:"b".repeat(1024),loaded:false};65];assert!(running.clone().with_capability_directory(bad).is_none());
  let mut bad=valid.clone();bad.observation=0;assert!(running.clone().with_capability_directory(bad).is_none());
  let mut bad=valid;bad.revision=2;assert!(running.with_capability_directory(bad).is_none());
 }
 fn configuration(revision:u64)->TaskConfiguration{
  TaskConfiguration{revision,groups:vec![
   TaskConfigGroup{kind:"model".into(),current_label:"GPT 6.3".into(),choices:vec![TaskConfigChoice{slot:1,label:"GPT 6.3".into(),selected:true},TaskConfigChoice{slot:2,label:"Claude Sonnet".into(),selected:false}]},
   TaskConfigGroup{kind:"thinking".into(),current_label:"High".into(),choices:vec![TaskConfigChoice{slot:1,label:"High".into(),selected:true},TaskConfigChoice{slot:2,label:"Low".into(),selected:false}]}]}
 }
 #[test]fn exact_configuration_choice_has_no_raw_ids_or_generic_command(){
  let choose=action(2,3).replace("\"operation\":\"stop\"","\"operation\":\"choose_model\",\"choice\":2");
  let (request,payload)=parse_native_task_request(choose.as_bytes()).unwrap();
  assert_eq!(request,NativeTaskRequest::Intent{request_id:2,revision:3,operation:NativeTaskOperation::ChooseModel(2)});
  assert!(std::str::from_utf8(payload).unwrap().contains("\"choice\":2"));
  let other=choose.replace("choose_model","choose_thinking");
  assert!(matches!(parse_native_task_request(other.as_bytes()).unwrap().0,NativeTaskRequest::Intent{operation:NativeTaskOperation::ChooseThinking(2),..}));
  for bad in [choose.replace("\"choice\":2","\"choice\":0"),choose.replace("\"choice\":2","\"choice\":65"),
   choose.replace("\"choice\":2","\"choice\":\"raw-option\""),choose.replace(",\"choice\":2",""),
   choose.replace("\"choice\":2","\"choice\":2,\"optionId\":\"private\""),choose.replace("choose_model","stop"),
   choose.replace("\"choice\":2","\"choice\":2,\"choice\":3"),choose.replace("\"choice\":2","\"choice\":2,\"text\":\"private\"")]{
   assert!(parse_native_task_request(bad.as_bytes()).is_none(),"{bad}");
  }
 }
 #[test]fn configuration_is_independent_exact_one_use_and_cannot_modify_research(){
  let sel=parse_task_selection(selection().as_bytes()).unwrap();
  let mut gate=TaskProjectionGate::default();assert!(gate.offer_selection(sel.clone(),2,OFFER));assert!(gate.confirm_offer(&sel,2,OFFER));
  let base=TaskProjection::checked(4,sel.clone(),"independent".into(),false,true,false,true).unwrap();
  let original=base.clone().with_configuration(configuration(4)).unwrap();assert!(gate.publish(original.clone(),2));
  assert!(!original.permits(4,NativeTaskOperation::ChooseModel(1)));
  assert!(original.permits(4,NativeTaskOperation::ChooseModel(2)));
  assert!(original.permits(4,NativeTaskOperation::ChooseThinking(2)));
  assert!(!original.permits(4,NativeTaskOperation::ChooseThinking(3)));
  assert!(!gate.publish(base.clone(),2)); // choice withdrawal requires new action revision
  let mut altered=configuration(4);altered.groups[0].choices[1].label="Other model".into();
  assert!(!gate.publish(base.with_configuration(altered).unwrap(),2));
  let request=NativeTaskRequest::Intent{request_id:1,revision:4,operation:NativeTaskOperation::ChooseModel(2)};
  assert!(gate.offer_request(&request,2));assert!(gate.admit(&request,2));assert!(!gate.publish(original,2));
  let newer=TaskProjection::checked(5,sel.clone(),"independent".into(),false,true,false,true).unwrap();
  let mut confirmed=configuration(5);confirmed.groups[0].current_label="Claude Sonnet".into();confirmed.groups[0].choices[0].selected=false;confirmed.groups[0].choices[1].selected=true;
  assert!(gate.publish(newer.with_configuration(confirmed).unwrap(),2));assert!(!gate.offer_request(&NativeTaskRequest::Intent{request_id:2,revision:5,operation:NativeTaskOperation::ChooseModel(2)},2));
  let task=NativeTaskSelection::Task{project_id:"12345678-aaaa-bbbb-cccc-123456789abc".into(),generation:"1".into(),view_revision:1,task_id:"12345678-aaaa-bbbb-cccc-123456789abd".into(),task_revision:"1".into()};
  assert!(TaskProjection::checked(4,task,"manual".into(),false,true,false,true).unwrap().with_configuration(configuration(4)).is_none());
  assert!(TaskProjection::checked(4,sel.clone(),"independent".into(),true,false,false,false).unwrap().with_configuration(configuration(4)).is_none());
  assert!(TaskProjection::checked(4,sel,"independent".into(),false,false,true,true).unwrap().with_configuration(configuration(4)).is_none());
 }
 #[test]fn configuration_labels_and_slots_are_unique_exact_and_bounded(){
  let sel=parse_task_selection(selection().as_bytes()).unwrap();
  let base=TaskProjection::checked(4,sel,"independent".into(),false,true,false,true).unwrap();
  let valid=configuration(4);
  for (label,slot,selected) in [("sk-proj-private",2,false),("GPT 6.3",2,false),("Other",1,false),("Other",2,true)]{
   let mut bad=valid.clone();bad.groups[0].choices[1]=TaskConfigChoice{slot,label:label.into(),selected};assert!(base.clone().with_configuration(bad).is_none());
  }
  let mut bad=valid.clone();bad.groups[0].current_label="Not selected".into();assert!(base.clone().with_configuration(bad).is_none());
  let mut bad=valid.clone();bad.groups.reverse();assert!(base.clone().with_configuration(bad).is_none());
  let mut bad=valid.clone();bad.revision=3;assert!(base.clone().with_configuration(bad).is_none());
  let mut bad=valid;bad.groups[0].choices=vec![bad.groups[0].choices[0].clone();MAX_CONFIG_CHOICES+1];assert!(base.with_configuration(bad).is_none());
 }
 #[test]fn display_is_bounded_separate_and_cannot_rearm_consumed_authority(){
  let sel=parse_task_selection(selection().as_bytes()).unwrap();let mut g=TaskProjectionGate::default();
  assert!(g.offer_selection(sel.clone(),2,OFFER));assert!(g.confirm_offer(&sel,2,OFFER));
  let p=TaskProjection::checked(4,sel.clone(),"independent".into(),false,false,true,false).unwrap();
  assert!(g.publish(p.clone().with_display(display(4,9)).unwrap(),2));
  assert!(g.publish(p.clone().with_display(display(4,10)).unwrap(),2));
  assert!(!g.publish(p.clone().with_display(display(4,9)).unwrap(),2));
  let mut changed=display(4,10);changed.model=Some("Different".into());assert!(!g.publish(p.clone().with_display(changed).unwrap(),2));
  assert!(g.publish(p.clone(),2)); // Missing display clears it, not its fence.
  assert!(!g.publish(p.clone().with_display(display(4,9)).unwrap(),2));
  let action_wire=action(3,4);let (req,_)=parse_native_task_request(action_wire.as_bytes()).unwrap();assert!(g.offer_request(&req,2));assert!(g.admit(&req,2));
  assert!(!g.publish(p.clone().with_display(display(4,11)).unwrap(),2));
  assert!(p.clone().with_display(display(5,11)).is_none());
  let connect=TaskProjection::checked(5,sel,"independent".into(),true,false,false,false).unwrap();
  assert!(connect.with_display(display(5,12)).is_none());
 }
 #[test]fn display_denies_secrets_noncanonical_runtime_and_invalid_telemetry(){
  let sel=parse_task_selection(selection().as_bytes()).unwrap();
  let p=TaskProjection::checked(4,sel,"independent".into(),false,true,false,false).unwrap();
  for bad in ["sk-private-key","/private/path","12345678-aaaa-bbbb-cccc-123456789abc","https://provider.example","abcdabcdabcdabcdabcdabcdabcdabcd"]{
   let mut d=display(4,1);d.model=Some(bad.into());assert!(p.clone().with_display(d).is_none());
  }
  let mut d=display(4,1);d.runtime_revision="01".into();assert!(p.clone().with_display(d).is_none());
  let mut d=display(4,1);d.average_wall_tps=Some(f64::NAN);assert!(p.clone().with_display(d).is_none());
  let mut d=display(4,1);d.rounds=Some(MAX_ID+1);assert!(p.clone().with_display(d).is_none());
  let mut d=display(4,1);d.context.as_mut().unwrap().unclassified=Some(71);assert!(p.clone().with_display(d).is_none());
  assert!(p.with_display(display(4,1)).is_some());
 }
 #[test]fn exact_selection_and_original_unicode_send_span(){
  let i=select(1);let (request,_)=parse_native_task_request(i.as_bytes()).unwrap();assert!(matches!(request,NativeTaskRequest::Select{..}));
  let s=action(2,3).replace("\"operation\":\"stop\"","\"operation\":\"send\",\"text\":\"中文 \\n \\uD83D\\uDE00 \\\"x\\\"\"");let (req,payload)=parse_native_task_request(s.as_bytes()).unwrap();
  assert!(matches!(req,NativeTaskRequest::Intent{operation:NativeTaskOperation::Send,..}));assert!(std::str::from_utf8(payload).unwrap().contains("\\uD83D\\uDE00"));
 }
 #[test]fn rejects_unreviewed_operations_and_extra_duplicate_fields(){
  let s=action(1,1);for bad in [s.replace("stop","approve"),s.replace("stop","review_task"),s.replace("stop","cancel_task"),
   s.replace("\"operation\":\"stop\"","\"operation\":\"stop\",\"text\":\"unexpected\""),
   s.replace("\"operation\":\"stop\"","\"operation\":\"send\",\"text\":\"\\uD800\""),
   s.replace("\"operation\":\"stop\"","\"operation\":\"send\",\"text\":\"x\",\"path\":\"private\""),
   s.replace("\"revision\":1","\"revision\":1,\"revision\":1"),s.replace("\"revision\":1","\"\\u0072evision\":1"),
   s.replace("\"revision\":1","\"revision\":9007199254740992"),select(1).replace(OFFER,"private-path"),select(1).replace(format!("\"offerId\":\"{OFFER}\",").as_str(),""),s.replace("\"payload\":",&format!("\"offerId\":\"{OFFER}\",\"payload\":")),format!("{}{}",s," ".repeat(MAX_TASK_WIRE))]{assert!(parse_native_task_request(bad.as_bytes()).is_none(),"{:.200}",bad)}
 }
 #[test]fn connect_only_exact_native_review_projection_and_no_text(){
  let raw=action(1,1).replace("stop","connect");let (request,_)=parse_native_task_request(raw.as_bytes()).unwrap();
  assert!(matches!(request,NativeTaskRequest::Intent{operation:NativeTaskOperation::Connect,..}));
  assert!(parse_native_task_request(raw.replace("\"operation\":\"connect\"","\"operation\":\"connect\",\"text\":\"launch\"").as_bytes()).is_none());
  let independent=parse_task_selection(selection().as_bytes()).unwrap();
  assert!(TaskProjection::checked(1,independent.clone(),"independent".into(),true,false,false,false).is_some());
  assert!(TaskProjection::checked(1,independent,"independent".into(),true,true,false,false).is_none());
  let coordinator=NativeTaskSelection::Coordinator{project_id:CHAT.into(),generation:"1".into(),view_revision:1,conversation_id:CHAT.into(),main_revision:"1".into()};
  let live=TaskProjection::checked(1,coordinator.clone(),"coordinator".into(),true,false,false,false).unwrap();
  assert!(live.permits(1,NativeTaskOperation::Connect));assert!(!live.permits(1,NativeTaskOperation::Send));
  assert!(TaskProjection::checked(1,coordinator,"coordinator".into(),true,true,false,false).is_none());
  let task=NativeTaskSelection::Task{project_id:CHAT.into(),generation:"1".into(),view_revision:1,task_id:CHAT.into(),task_revision:"1".into()};
  assert!(TaskProjection::checked(1,task.clone(),"pending_task".into(),true,false,false,false).is_none());
  assert!(TaskProjection::checked(1,task,"manual".into(),true,false,false,false).is_some());
 }
 #[test]fn actual_offer_serial_rights_and_consumed_revision_cannot_replay(){
  let sel=parse_task_selection(selection().as_bytes()).unwrap();let mut g=TaskProjectionGate::default();
  let s=select(1);let (req,_)=parse_native_task_request(s.as_bytes()).unwrap();assert!(!g.offer_request(&req,1));
  assert!(g.offer_selection(sel.clone(),2,OFFER));assert!(!g.offer_request(&req,2));assert!(!g.confirm_offer(&sel,1,OFFER));assert!(!g.confirm_offer(&sel,2,OTHER));assert!(g.confirm_offer(&sel,2,OFFER));assert!(g.offer_current(&sel,2,OFFER));assert!(!g.confirm_offer(&sel,2,OFFER));assert!(!g.offer_request(&req,1));assert!(g.offer_request(&req,2));assert!(g.admit(&req,2));assert!(!g.admit(&req,2));
  let p=TaskProjection::checked(4,sel.clone(),"independent".into(),false,false,true,false).unwrap();assert!(g.publish(p.clone(),2));let a=action(2,4);let (intent,_)=parse_native_task_request(a.as_bytes()).unwrap();assert!(g.offer_request(&intent,2));assert!(g.admit(&intent,2));assert!(!g.admit(&intent,2));assert!(!g.publish(p,2));
  g.clear();assert!(!g.offer_current(&sel,2,OFFER));assert!(g.offer_selection(sel.clone(),3,OTHER));assert!(!g.confirm_offer(&sel,2,OFFER));assert!(g.confirm_offer(&sel,3,OTHER));assert!(g.publish(TaskProjection::checked(5,sel,"independent".into(),false,false,true,false).unwrap(),3));
  assert!(!g.offer_request(&intent,3));g.withdraw_actions();assert!(!g.current(3));let stale=select(3);assert!(!g.offer_request(&parse_native_task_request(stale.as_bytes()).unwrap().0,3));let fresh=stale.replace(OFFER,OTHER);assert!(g.offer_request(&parse_native_task_request(fresh.as_bytes()).unwrap().0,3));g.new_document();assert!(!g.current(3));
 }
}
