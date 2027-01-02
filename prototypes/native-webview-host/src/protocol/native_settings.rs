//! Dedicated device settings presentation protocol. No generic IPC, profile
//! arbitrary configuration, permission decision, path or secret command.
//! A consumed receipt is a native form request or a named explicit Apply.
use std::collections::{BTreeMap,BTreeSet};
pub const SETTINGS_ENTRY:&str="/settings/settings.html";
// Only dedicated global Rules Apply can exceed the old ordinary 2KiB
// bound. Eight UTF-8 1024-byte rules may be sixfold JSON escaped.
const ORDINARY_SETTINGS_REQUEST:usize=2048;
pub const MAX_SETTINGS_REQUEST:usize=52*1024;
pub const MAX_SETTINGS_SNAPSHOT:usize=512*1024;
const MAX_SAFE:u64=9_007_199_254_740_991;
pub fn valid_settings_binding(s:&str)->bool{s.len()==64&&s.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f'))&&s.bytes().any(|c|c!=b'0')}
fn safe_id(s:&str)->bool{!s.is_empty()&&s.len()<=64&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'))}
pub(crate) fn add_preset(s:&str)->bool{matches!(s,"codex"|"antigravity"|"gemini"|"opencode"|"custom")}
pub(crate) fn builtin_id(s:&str)->bool{
 let Some(slug)=s.strip_prefix("builtin.skills.").or_else(||s.strip_prefix("builtin.workflows."))else{return false};
 !slug.is_empty()&&slug.len()<=64&&slug.as_bytes()[0].is_ascii_lowercase()&&slug.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-')
}
fn safe_revision(n:u64)->bool{n>0&&n<=MAX_SAFE}
fn uuid4(s:&str)->bool{super::native_reader::canonical_uuid(s,true)}
const ALL_ROLES:[&str;8]=["coordinator","executor","verifier","writer","reviewer","translator","assistant","researcher"];
fn context_budget(s:&str)->Option<Option<u32>>{if s=="default"{return Some(None)}let n=s.parse::<u32>().ok()?;(n>0&&n.to_string()==s).then_some(Some(n))}
pub(crate) fn role(s:&str)->bool{matches!(s,"coordinator"|"executor"|"verifier"|"writer"|"reviewer"|"translator"|"assistant"|"researcher")}
/// Distinct physical settings document, never admitted by main Router.
pub fn classify_settings_asset<'a>(method:&str,path:&'a str,query:Option<&str>,body:usize)->Option<&'a str>{
 if method!="GET"||body!=0||query.is_some(){return None}
 let leaf=path.strip_prefix("/settings/")?;
 let admitted=matches!(leaf,"settings.html"|"main.js"|"styles.css")||super::asset_catalog::angular_chunk_name(leaf)||
  if let Some(icon)=leaf.strip_prefix("icons/"){icon.strip_suffix(".svg").is_some_and(|s|!s.is_empty()&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-'))}
  else{super::asset_catalog::role_media_icon(leaf).is_some()};
 admitted.then(||&path[1..])
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum SettingsCommand{
 AddProfile,
 AddProfilePreset{preset:String},
 OpenMcpManager,
 OpenMcpNew,
 OpenMcpRow{row:String,action:String},
 ApplyGlobalBuiltin{resource_id:String,resource_revision:u64,enabled:bool},
 ApplyGlobalRules{saved_revision:u64,rules:Vec<String>},
 EditProfile{profile_id:String,profile_revision:u64},
 ReviewProfileProbe{profile_id:String,profile_revision:u64},
 DeleteProfile{profile_id:String,profile_revision:u64},
 SetRole{profile_id:String,profile_revision:u64,role:String,enabled:bool},
 /// Only saved host-local limit and eligibility draft; not a model override, save or grant.
 ReviewProfileDefaults{profile_id:String,profile_revision:u64,context_budget:Option<u32>,roles:BTreeSet<String>},
 /// Distinct explicit user Apply; an old REVIEW cannot acquire save semantics.
 ApplyProfileDefaults{profile_id:String,profile_revision:u64,context_budget:Option<u32>,roles:BTreeSet<String>},
 ApplyProfileConfiguration{profile_id:String,profile_revision:u64,name:Option<String>,enabled:bool,timeout_seconds:u32,context_budget:Option<u32>,roles:BTreeSet<String>,choices:BTreeMap<String,u8>},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct SettingsReview{pub view_id:String,pub revision:u64,pub request_id:String,pub command:SettingsCommand}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum SettingsRequest{Read{binding:String},Review{binding:String,review:SettingsReview}}
impl SettingsRequest{
 pub fn binding(&self)->&str{match self{Self::Read{binding}|Self::Review{binding,..}=>binding}}
}
#[derive(Clone,Copy)]enum Token<'a>{Text(&'a str),Int(u64),Bool(bool),Object(&'a[u8]),Array(&'a[u8])}
type Fields<'a>=Vec<(&'a str,Token<'a>)>;
struct Parser<'a>{b:&'a[u8],p:usize}
impl<'a>Parser<'a>{
 fn ws(&mut self){while self.b.get(self.p).is_some_and(|c|matches!(c,b' '|b'\t'|b'\n'|b'\r')){self.p+=1}}
 fn take(&mut self,c:u8)->Option<()>{self.ws();if self.b.get(self.p)!=Some(&c){return None}self.p+=1;Some(())}
 // Keep the original bounded JSON string span; only the optional display
 // name and owner rule decoders may interpret escapes/Unicode. Keywords, IDs, role names
 // and all keys reject escaped spellings, duplicate/unknown fields.
 fn text(&mut self)->Option<&'a str>{
  self.take(b'"')?;let start=self.p;
  while let Some(&c)=self.b.get(self.p){
   self.p+=1;match c{
    b'"'=>return std::str::from_utf8(&self.b[start..self.p-1]).ok(),
    b'\\'=>{let escape=*self.b.get(self.p)?;self.p+=1;match escape{
      b'"'|b'\\'|b'/'|b'b'|b'f'|b'n'|b'r'|b't'=>{},
      b'u'=>{let end=self.p.checked_add(4)?;if !self.b.get(self.p..end)?.iter().all(u8::is_ascii_hexdigit){return None}self.p=end;},
      _=>return None,
    }},0..=31=>return None,_=>{}
   }
  }None
 }
 fn token(&mut self,depth:usize)->Option<Token<'a>>{
  self.ws();match self.b.get(self.p).copied()?{
   b'"'=>self.text().map(Token::Text),
   b'{'=>{let start=self.p;self.object(depth+1)?;Some(Token::Object(&self.b[start..self.p]))},
   b'['=>{let start=self.p;self.rule_array()?;Some(Token::Array(&self.b[start..self.p]))},
   b'1'..=b'9'=>{let start=self.p;while self.b.get(self.p).is_some_and(u8::is_ascii_digit){self.p+=1}
     let n=std::str::from_utf8(&self.b[start..self.p]).ok()?.parse().ok()?;safe_revision(n).then_some(Token::Int(n))},
   b't' if self.b.get(self.p..self.p+4)==Some(b"true")=>{self.p+=4;Some(Token::Bool(true))},
   b'f' if self.b.get(self.p..self.p+5)==Some(b"false")=>{self.p+=5;Some(Token::Bool(false))},
   _=>None,
  }
 }
 // Only a bounded array of JSON string tokens: no generic nested values.
 fn rule_array(&mut self)->Option<Vec<&'a str>>{
  self.take(b'[')?;self.ws();let mut out=Vec::new();
  if self.b.get(self.p)==Some(&b']'){self.p+=1;return Some(out)}
  loop{
   if out.len()>=8{return None}out.push(self.text()?);self.ws();
   match self.b.get(self.p)?{b']'=>{self.p+=1;return Some(out)},b','=>self.p+=1,_=>return None}
  }
 }
 fn object(&mut self,depth:usize)->Option<Fields<'a>>{
  if depth>4{return None}self.take(b'{')?;let mut out=Vec::new();
  loop{let k=self.text()?;if k.is_empty()||!k.bytes().all(|c|c.is_ascii_alphanumeric())||out.len()>=9||out.iter().any(|(old,_)|*old==k){return None}
   self.take(b':')?;out.push((k,self.token(depth)?));self.ws();
   match self.b.get(self.p)?{b'}'=>{self.p+=1;return Some(out)},b','=>self.p+=1,_=>return None}
  }
 }
}
fn fields(bytes:&[u8])->Option<Fields<'_>>{if bytes.len()>MAX_SETTINGS_REQUEST{return None}let mut p=Parser{b:bytes,p:0};let f=p.object(1)?;p.ws();(p.p==bytes.len()).then_some(f)}
fn get<'a>(f:&Fields<'a>,k:&str)->Option<Token<'a>>{f.iter().find(|(key,_)|*key==k).map(|(_,v)|*v)}
fn text<'a>(f:&Fields<'a>,k:&str)->Option<&'a str>{if let Token::Text(x)=get(f,k)?{(!x.contains('\\')).then_some(x)}else{None}}
fn safe_configuration_name(name:&str)->bool{
 let lower=name.to_ascii_lowercase();
 !name.trim().is_empty()&&name==name.trim()&&name.len()<=256&&
 !name.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))&&
 !["sk-","sk_","aiza","ghp_","gho_","github_pat_","bearer ","authorization:","password=","password:","secret=","secret:","api_key=","apikey=","api key:","access_token=","refresh_token=","token=","-----begin","eyj","x-amz-signature"].iter().any(|p|lower.contains(p))
}
fn four_hex(chars:&mut std::str::Chars<'_>)->Option<u32>{let mut n=0;for _ in 0..4{n=n*16+chars.next()?.to_digit(16)?;}Some(n)}
pub(crate) fn owner_rule_revision(s:&str)->Option<u64>{
 let n=s.parse::<u64>().ok()?;(n.to_string()==s).then_some(n)
}
pub(crate) fn owner_rule_rows(rows:&[String])->bool{
 rows.len()<=8&&rows.iter().all(|s|!s.trim().is_empty()&&s.len()<=1024&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')))
}
fn decode_rule(raw:&str)->Option<String>{
 let mut out=String::new();let mut chars=raw.chars();
 while let Some(c)=chars.next(){
  if c!='\\'{out.push(c);continue}
  match chars.next()?{
   '"'=>out.push('"'),'\\'=>out.push('\\'),'/'=>out.push('/'),'n'=>out.push('\n'),'r'=>out.push('\r'),'t'=>out.push('\t'),
   'u'=>{
    let first=four_hex(&mut chars)?;
    let code=if (0xd800..=0xdbff).contains(&first){
     if chars.next()!=Some('\\')||chars.next()!=Some('u'){return None}
     let second=four_hex(&mut chars)?;if !(0xdc00..=0xdfff).contains(&second){return None}
     0x10000+(first-0xd800)*0x400+(second-0xdc00)
    }else{first};
    out.push(char::from_u32(code)?);
   },_=>return None,
  }
 }
 Some(out)
}
fn decode_rules(f:&Fields<'_>,k:&str)->Option<Vec<String>>{
 let Token::Array(x)=get(f,k)? else{return None};let mut p=Parser{b:x,p:0};
 let rows=p.rule_array()?.into_iter().map(decode_rule).collect::<Option<Vec<_>>>()?;
 (p.p==x.len()&&owner_rule_rows(&rows)).then_some(rows)
}
fn profile_name(raw:&str)->Option<String>{
 let mut out=String::new();let mut chars=raw.chars();
 while let Some(c)=chars.next(){
  if c!='\\'{out.push(c);continue}
  match chars.next()?{
   '"'=>out.push('"'),
   'u'=>{
    let first=four_hex(&mut chars)?;
    let code=if (0xd800..=0xdbff).contains(&first){
     if chars.next()!=Some('\\')||chars.next()!=Some('u'){return None}
     let second=four_hex(&mut chars)?;if !(0xdc00..=0xdfff).contains(&second){return None}
     0x10000+(first-0xd800)*0x400+(second-0xdc00)
    }else{first};
    out.push(char::from_u32(code)?);
   },_=>return None, // controls, slashes and other escape forms never names
  }
 }
 safe_configuration_name(&out).then_some(out)
}
fn number(f:&Fields<'_>,k:&str)->Option<u64>{if let Token::Int(x)=get(f,k)?{Some(x)}else{None}}
fn boolean(f:&Fields<'_>,k:&str)->Option<bool>{if let Token::Bool(x)=get(f,k)?{Some(x)}else{None}}
fn object<'a>(f:&Fields<'a>,k:&str)->Option<&'a[u8]>{if let Token::Object(x)=get(f,k)?{Some(x)}else{None}}
fn id(f:&Fields<'_>,k:&str)->Option<String>{let s=text(f,k)?;safe_id(s).then(||s.into())}
pub fn parse_settings_request(bytes:&[u8])->Option<(SettingsRequest,Option<&[u8]>)>{
 let top=fields(bytes)?;if number(&top,"version")?!=1{return None}
 let binding=text(&top,"binding")?;if !valid_settings_binding(binding){return None}let binding=binding.into();
 match text(&top,"type")?{
  "agent.settings.owner.read" if top.len()==3&&bytes.len()<=ORDINARY_SETTINGS_REQUEST=>Some((SettingsRequest::Read{binding},None)),
  "agent.settings.owner.request" if top.len()==4=>{
   let raw=object(&top,"intent")?;let f=fields(raw)?;
   if f.len()!=6||number(&f,"version")?!=1||text(&f,"type")?!="agent.settings.review"{return None}
   let view_id=id(&f,"viewId")?;let revision=number(&f,"expectedRevision")?;
   let request_id=text(&f,"requestId")?;if !uuid4(request_id){return None}
   let c=fields(object(&f,"command")?)?;
   let command=match text(&c,"kind")?{
    "add_profile" if c.len()==1=>SettingsCommand::AddProfile,
    "open_mcp_manager" if c.len()==1=>SettingsCommand::OpenMcpManager,
    "open_mcp_new" if c.len()==1=>SettingsCommand::OpenMcpNew,
    "open_mcp_row" if c.len()==3=>{
     let row=text(&c,"row")?;let action=text(&c,"action")?;
     if !uuid4(row)||!matches!(action,"edit"|"reconnect"|"delete"|"inspect"|"disconnect"){return None}
     SettingsCommand::OpenMcpRow{row:row.into(),action:action.into()}
    },
    "apply_global_rules" if c.len()==3=>SettingsCommand::ApplyGlobalRules{saved_revision:owner_rule_revision(text(&c,"savedRevision")?)?,rules:decode_rules(&c,"rules")?},
    "apply_global_builtin" if c.len()==4=>{
     let resource_id=text(&c,"resourceId")?;if !builtin_id(resource_id){return None}
     SettingsCommand::ApplyGlobalBuiltin{resource_id:resource_id.to_owned(),resource_revision:number(&c,"resourceRevision")?,enabled:boolean(&c,"enabled")?}
    },
    "add_profile_preset" if c.len()==2=>{let preset=text(&c,"preset")?;if !add_preset(preset){return None}SettingsCommand::AddProfilePreset{preset:preset.into()}},
    "edit_profile" if c.len()==3=>SettingsCommand::EditProfile{profile_id:id(&c,"profileId")?,profile_revision:number(&c,"profileRevision")?},
    "review_profile_probe" if c.len()==3=>SettingsCommand::ReviewProfileProbe{profile_id:id(&c,"profileId")?,profile_revision:number(&c,"profileRevision")?},
    "delete_profile" if c.len()==3=>SettingsCommand::DeleteProfile{profile_id:id(&c,"profileId")?,profile_revision:number(&c,"profileRevision")?},
    "set_role" if c.len()==5=>{
     let r=text(&c,"role")?;if !role(r){return None}
     SettingsCommand::SetRole{profile_id:id(&c,"profileId")?,profile_revision:number(&c,"profileRevision")?,role:r.into(),enabled:boolean(&c,"enabled")?}
    },
    kind @ ("review_profile_defaults"|"apply_profile_defaults") if c.len()==5=>{
     let budget=context_budget(text(&c,"contextBudget")?)?;
     let f=fields(object(&c,"roles")?)?;if f.len()!=ALL_ROLES.len(){return None}
     let mut roles=BTreeSet::new();for name in ALL_ROLES{if boolean(&f,name)?{roles.insert(name.to_owned());}}
     let profile_id=id(&c,"profileId")?;let profile_revision=number(&c,"profileRevision")?;
     if kind=="apply_profile_defaults"{SettingsCommand::ApplyProfileDefaults{profile_id,profile_revision,context_budget:budget,roles}}
     else{SettingsCommand::ReviewProfileDefaults{profile_id,profile_revision,context_budget:budget,roles}}
    },
    "apply_profile_configuration" if (7..=9).contains(&c.len())=>{
     let name=match get(&c,"name"){Some(Token::Text(s))=>Some(profile_name(s)?),None=>None,_=>return None};
     let mut choices=BTreeMap::new();
     if get(&c,"choices").is_some(){
       let patch=fields(object(&c,"choices")?)?;if patch.is_empty()||patch.len()>2{return None}
       for (key,_) in &patch{if !matches!(*key,"model"|"thinking"){return None}let index=u8::try_from(number(&patch,key)?).ok()?;if !(1..=65).contains(&index){return None}choices.insert((*key).to_owned(),index);}
     }
     if c.len()!=7+usize::from(name.is_some())+usize::from(!choices.is_empty()){return None}
     let timeout=u32::try_from(number(&c,"timeoutSeconds")?).ok()?;if !(1..=3600).contains(&timeout){return None}
     let budget=context_budget(text(&c,"contextBudget")?)?;
     let f=fields(object(&c,"roles")?)?;if f.len()!=ALL_ROLES.len(){return None}
     let mut roles=BTreeSet::new();for name in ALL_ROLES{if boolean(&f,name)?{roles.insert(name.to_owned());}}
     SettingsCommand::ApplyProfileConfiguration{profile_id:id(&c,"profileId")?,profile_revision:number(&c,"profileRevision")?,name,enabled:boolean(&c,"enabled")?,timeout_seconds:timeout,context_budget:budget,roles,choices}
    },_=>return None,
   };
   if bytes.len()>ORDINARY_SETTINGS_REQUEST&&!matches!(&command,SettingsCommand::ApplyGlobalRules{..}){return None}
   Some((SettingsRequest::Review{binding,review:SettingsReview{view_id,revision,request_id:request_id.into(),command}},Some(raw)))
  },_=>None,
 }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct SettingsProfile{pub(crate) revision:u64,pub(crate) name:String,pub(crate) enabled:bool,pub(crate) timeout_seconds:Option<u32>,pub(crate) context_budget:Option<u32>,pub(crate) roles:BTreeSet<String>,pub(crate) probe_choices:BTreeMap<String,(u8,u8)>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct SettingsCapabilities{pub(crate) add:bool,pub(crate) edit:bool,pub(crate) delete:bool,pub(crate) roles:bool,pub(crate) mcp_manager:bool,pub(crate) global_builtin:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct SettingsProjection{pub(crate) view_id:String,pub(crate) revision:u64,pub(crate) profiles:BTreeMap<String,SettingsProfile>,pub(crate) capabilities:SettingsCapabilities,pub(crate) add_presets:BTreeSet<String>,pub(crate) global_builtins:BTreeMap<String,(u64,bool)>,pub(crate) global_rules:Option<(u64,Vec<String>)>,pub(crate) mcp_rows:Option<BTreeMap<String,(String,String)>>}
fn mcp_allowed(kind:&str,status:&str,action:&str)->bool{
 match kind{"preset"=>status=="saved"&&matches!(action,"edit"|"reconnect"|"delete"),"connection"=>matches!(status,"ready"|"busy"|"revoked")&&(action=="inspect"||action=="disconnect"&&status!="busy"),_=>false}
}
impl SettingsProjection{
 fn valid(&self)->bool{
  safe_id(&self.view_id)&&safe_revision(self.revision)&&self.profiles.len()<=64&&
   self.mcp_rows.as_ref().is_none_or(|rows|self.capabilities.mcp_manager&&rows.len()<=128&&rows.iter().all(|(alias,(kind,status))|uuid4(alias)&&(mcp_allowed(kind,status,"edit")||mcp_allowed(kind,status,"inspect"))))&&
   self.global_rules.as_ref().is_none_or(|(revision,rows)|(*revision>0||rows.is_empty())&&owner_rule_rows(rows))&&
   (if self.capabilities.global_builtin{!self.global_builtins.is_empty()&&self.global_builtins.len()<=16&&self.global_builtins.iter().all(|(id,(revision,_))|builtin_id(id)&&*revision==self.revision)}else{self.global_builtins.is_empty()})&&
   (!self.capabilities.add||self.profiles.len()<64)&&(self.add_presets.is_empty()||self.capabilities.add&&self.add_presets.len()==5&&self.add_presets.iter().all(|p|add_preset(p)))&&self.profiles.iter().all(|(id,p)|safe_id(id)&&safe_revision(p.revision)&&!p.name.trim().is_empty()&&p.name.len()<=256&&p.timeout_seconds.is_none_or(|n|(1..=3600).contains(&n))&&p.context_budget.is_none_or(|n|n>0)&&p.roles.len()<=8&&p.roles.iter().all(|v|role(v))&&p.probe_choices.iter().all(|(k,(selected,max))|matches!(k.as_str(),"model"|"thinking")&&*selected>=1&&*selected<=*max&&(2..=65).contains(max)))
 }
 fn matches(&self,r:&SettingsReview)->bool{
  if self.view_id!=r.view_id||self.revision!=r.revision{return false}
  match &r.command{
   SettingsCommand::AddProfile=>self.capabilities.add,
   SettingsCommand::OpenMcpManager=>self.capabilities.mcp_manager,
   SettingsCommand::OpenMcpNew=>self.capabilities.mcp_manager&&self.mcp_rows.is_some(),
   SettingsCommand::OpenMcpRow{row,action}=>self.capabilities.mcp_manager&&self.mcp_rows.as_ref().and_then(|rows|rows.get(row)).is_some_and(|(kind,status)|mcp_allowed(kind,status,action)),
   SettingsCommand::ApplyGlobalRules{saved_revision,rules}=>self.global_rules.as_ref().is_some_and(|(revision,previous)|revision==saved_revision&&previous!=rules&&owner_rule_rows(rules)),
   SettingsCommand::ApplyGlobalBuiltin{resource_id,resource_revision,enabled}=>self.capabilities.global_builtin&&
     self.global_builtins.get(resource_id).is_some_and(|(revision,selected)|revision==resource_revision&&selected!=enabled),
   SettingsCommand::AddProfilePreset{preset}=>self.capabilities.add&&self.add_presets.contains(preset),
   SettingsCommand::EditProfile{profile_id,profile_revision}=>self.capabilities.edit&&self.profiles.get(profile_id).is_some_and(|p|p.revision==*profile_revision),
   SettingsCommand::ReviewProfileProbe{profile_id,profile_revision}=>self.capabilities.edit&&self.profiles.get(profile_id).is_some_and(|p|p.revision==*profile_revision&&p.enabled),
   SettingsCommand::DeleteProfile{profile_id,profile_revision}=>self.capabilities.delete&&self.profiles.get(profile_id).is_some_and(|p|p.revision==*profile_revision),
   SettingsCommand::SetRole{profile_id,profile_revision,role,enabled}=>self.capabilities.roles&&self.profiles.get(profile_id).is_some_and(|p|p.revision==*profile_revision&&p.roles.contains(role)!=*enabled),
   SettingsCommand::ReviewProfileDefaults{profile_id,profile_revision,context_budget,roles}|SettingsCommand::ApplyProfileDefaults{profile_id,profile_revision,context_budget,roles}=>self.capabilities.edit&&self.profiles.get(profile_id).is_some_and(|p|{
    let budget_changed=p.context_budget!=*context_budget;let roles_changed=p.roles!=*roles;
    p.revision==*profile_revision&&(budget_changed||roles_changed)&&(!roles_changed||self.capabilities.roles)&&context_budget.is_none_or(|n|n>0)&&roles.iter().all(|r|role(r))
   }),
   SettingsCommand::ApplyProfileConfiguration{profile_id,profile_revision,name,enabled,timeout_seconds,context_budget,roles,choices}=>self.capabilities.edit&&self.profiles.get(profile_id).is_some_and(|p|{
    let roles_changed=p.roles!=*roles;
    let changed=name.as_ref().is_some_and(|name|&p.name!=name)||p.enabled!=*enabled||p.timeout_seconds!=Some(*timeout_seconds)||p.context_budget!=*context_budget||roles_changed;
    let valid_choices=choices.len()<=2&&choices.iter().all(|(k,i)|p.probe_choices.get(k).is_some_and(|(old,max)|*i>=1&&*i<=*max&&i!=old));
    p.revision==*profile_revision&&p.timeout_seconds.is_some()&&valid_choices&&(changed||!choices.is_empty())&&(!roles_changed||self.capabilities.roles)&&
     name.as_ref().is_none_or(|name|safe_configuration_name(name))&&(1..=3600).contains(timeout_seconds)&&context_budget.is_none_or(|n|n>0)&&roles.iter().all(|r|role(r))
   }),
  }
 }
}
/// Host-only settlement of the explicit Apply. Unknown publication is
/// never denial/rollback, and only an actual save receipt can carry revision.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SettingsDefaultsResult{Applied{profile_revision:u64},Rejected,Uncertain}
impl SettingsDefaultsResult{
 pub(crate) fn matches(self,r:&SettingsReview)->bool{
  let profile_revision=match &r.command{SettingsCommand::ApplyProfileDefaults{profile_revision,..}|SettingsCommand::ApplyProfileConfiguration{profile_revision,..}=>profile_revision,_=>return false};
  match self{Self::Applied{profile_revision:next}=>safe_revision(next)&&profile_revision.checked_add(1)==Some(next),Self::Rejected|Self::Uncertain=>true}
 }
}
/// A separate Global preference publication; no profile revision, grant
/// or native form return can stand in for this result.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SettingsGlobalBuiltinResult{Applied,Rejected,Uncertain}
impl SettingsGlobalBuiltinResult{
 pub(crate) fn matches(self,r:&SettingsReview)->bool{matches!(&r.command,SettingsCommand::ApplyGlobalBuiltin{..})}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SettingsGlobalRulesResult{Applied,Rejected,Uncertain}
impl SettingsGlobalRulesResult{
 pub(crate) fn matches(self,r:&SettingsReview)->bool{matches!(&r.command,SettingsCommand::ApplyGlobalRules{..})}
}
/// One physical document, one binding, one outstanding operation. Clear or
/// retirement cannot rearm a consumed view; only a strictly newer real
/// snapshot after explicit host read/return may grant FORM handoff controls.
pub(crate) struct SettingsGate{
 binding:String,ready:bool,retired:bool,read_offered:bool,reading:bool,last:u64,projection:Option<SettingsProjection>,review:Option<SettingsReview>,seen:BTreeSet<String>,
}
impl SettingsGate{
 pub(crate) fn new(binding:String)->Option<Self>{valid_settings_binding(&binding).then(||Self{binding,ready:false,retired:false,read_offered:false,reading:false,last:0,projection:None,review:None,seen:BTreeSet::new()})}
 pub(crate) fn binding(&self)->&str{&self.binding}
 pub(crate) fn ready(&mut self)->bool{if self.retired||self.ready{return false}self.ready=true;true}
 pub(crate) fn retired(&self)->bool{self.retired}
 pub(crate) fn last(&self)->u64{self.last}
 pub(crate) fn offer(&mut self,r:&SettingsRequest)->bool{
  if self.retired||!self.ready||r.binding()!=self.binding||self.reading||self.review.is_some(){return false}
  match r{
   SettingsRequest::Read{..}=>{if self.read_offered{return false}self.read_offered=true;self.projection=None;self.reading=true;true},
   SettingsRequest::Review{review,..}=>{
    if self.seen.len()>=256||self.seen.contains(&review.request_id)||!self.projection.as_ref().is_some_and(|p|p.matches(review)){return false}
    self.projection=None;self.seen.insert(review.request_id.clone());self.review=Some(review.clone());true
   }
  }
 }
 pub(crate) fn can_publish(&self,p:&SettingsProjection)->bool{!self.retired&&self.ready&&self.reading&&self.review.is_none()&&p.valid()&&p.revision>self.last}
 pub(crate) fn publish(&mut self,p:SettingsProjection)->bool{
  if !self.can_publish(&p){return false}self.reading=false;self.last=p.revision;self.projection=Some(p);true
 }
 pub(crate) fn review_current(&self,r:&SettingsReview)->bool{!self.retired&&self.review.as_ref()==Some(r)}
 fn settle_review(&mut self,r:&SettingsReview)->bool{
  if !self.review_current(r){return false}self.review=None;self.reading=true;true
 }
 pub(crate) fn review_ended(&mut self,r:&SettingsReview)->bool{
  !matches!(&r.command,SettingsCommand::ApplyProfileDefaults{..}|SettingsCommand::ApplyProfileConfiguration{..}|SettingsCommand::ApplyGlobalBuiltin{..}|SettingsCommand::ApplyGlobalRules{..})&&self.settle_review(r)
 }
 pub(crate) fn defaults_result(&mut self,r:&SettingsReview,result:SettingsDefaultsResult)->bool{
  result.matches(r)&&self.settle_review(r)
 }
 pub(crate) fn global_builtin_result(&mut self,r:&SettingsReview,result:SettingsGlobalBuiltinResult)->bool{
  result.matches(r)&&self.settle_review(r)
 }
 pub(crate) fn global_rules_result(&mut self,r:&SettingsReview,result:SettingsGlobalRulesResult)->bool{
  result.matches(r)&&self.settle_review(r)
 }
 pub(crate) fn clear(&mut self,revision:u64)->bool{
  if self.retired||!safe_revision(revision)||revision<self.last{return false}
  self.last=revision;self.projection=None;self.reading=false;self.review=None;true
 }
 pub(crate) fn retire(&mut self){self.retired=true;self.ready=false;self.reading=false;self.projection=None;self.review=None}
}
#[cfg(test)]mod tests{
 use super::*;
 fn bind()->String{"a".repeat(64)}
 fn request(kind:&str)->String{format!(r#"{{"version":1,"type":"agent.settings.owner.request","binding":"{}","intent":{{"version":1,"type":"agent.settings.review","viewId":"view-a","expectedRevision":3,"requestId":"11111111-1111-4111-8111-111111111111","command":{kind}}}}}"#,bind())}
 fn projection(rev:u64)->SettingsProjection{SettingsProjection{view_id:"view-a".into(),revision:rev,profiles:BTreeMap::from([("profile-1".into(),SettingsProfile{revision:7,name:"Saved".into(),enabled:true,timeout_seconds:Some(180),context_budget:Some(4096),roles:BTreeSet::from(["researcher".into()]),probe_choices:BTreeMap::new()})]),capabilities:SettingsCapabilities{add:true,edit:true,delete:true,roles:true,mcp_manager:false,global_builtin:false},add_presets:BTreeSet::new(),global_builtins:BTreeMap::new(),global_rules:None,mcp_rows:None}}
 fn read()->SettingsRequest{SettingsRequest::Read{binding:bind()}}
 #[test]fn mcp_manager_is_a_distinct_current_one_use_form_not_apply(){
  let wire=request(r#"{"kind":"open_mcp_manager"}"#);let(r,_)=parse_settings_request(wire.as_bytes()).unwrap();
  let SettingsRequest::Review{review,..}=&r else{panic!("expected review")};assert!(matches!(review.command,SettingsCommand::OpenMcpManager));
  for raw in [r#"{"kind":"open_mcp_manager","endpoint":"private"}"#,r#"{"kind":"open_mcp_manager","presetId":"preset-1"}"#,r#"{"kind":"open_mcp_manager","approved":true}"#,r#"{"kind":"open_mcp_manager","kind":"open_mcp_manager"}"#]{assert!(parse_settings_request(request(raw).as_bytes()).is_none())}
  assert!(!projection(3).matches(review));
  let mut v=projection(3);v.capabilities.mcp_manager=true;let mut g=SettingsGate::new(bind()).unwrap();assert!(g.ready());assert!(g.offer(&read()));assert!(g.publish(v));
  for wrong in [wire.replace("expectedRevision\":3","expectedRevision\":2"),wire.replace("view-a","view-b"),wire.replace(&bind(),&"b".repeat(64))]{assert!(!g.offer(&parse_settings_request(wrong.as_bytes()).unwrap().0));}
  assert!(!SettingsDefaultsResult::Rejected.matches(review));assert!(g.offer(&r));assert!(!g.offer(&r));assert!(g.review_ended(review));assert!(!g.review_ended(review));g.retire();assert!(!g.offer(&r));
 }
 #[test]fn mcp_row_alias_never_accepts_raw_endpoint_or_second_review(){
  let alias="33333333-3333-4333-8333-333333333333";
  let good=format!(r#"{{"kind":"open_mcp_row","row":"{alias}","action":"delete"}}"#);
  let (request_ok,_)=parse_settings_request(request(&good).as_bytes()).unwrap();
  for invalid in [
   format!(r#"{{"kind":"open_mcp_row","row":"{alias}","action":"delete","endpoint":"hidden"}}"#),
   format!(r#"{{"kind":"open_mcp_row","row":"{alias}","action":"delete","approved":true}}"#),
   good.replace("delete","apply"),good.replace(alias,"server-1")
  ]{assert!(parse_settings_request(request(&invalid).as_bytes()).is_none())}
  let mut p=projection(3);p.capabilities.mcp_manager=true;p.mcp_rows=Some(BTreeMap::from([(alias.into(),("preset".into(),"saved".into()))]));
  let (wrong,_)=parse_settings_request(request(&good.replace("delete","disconnect")).as_bytes()).unwrap();
  let mut gate=SettingsGate::new(bind()).unwrap();assert!(gate.ready());assert!(gate.offer(&read()));assert!(gate.publish(p));
  assert!(!gate.offer(&wrong));assert!(gate.offer(&request_ok));assert!(!gate.offer(&request_ok));
  let SettingsRequest::Review{review,..}=&request_ok else{panic!()};
  assert!(!SettingsDefaultsResult::Rejected.matches(review));assert!(gate.review_ended(review));assert!(!gate.review_ended(review));
 }
 #[test]fn preset_requires_exact_issued_view_and_closed_choice(){
  let text=request(r#"{"kind":"add_profile_preset","preset":"gemini"}"#);
  let (r,_)=parse_settings_request(text.as_bytes()).unwrap();
  let mut untouched=SettingsGate::new(bind()).unwrap();untouched.ready();untouched.offer(&read());untouched.publish(projection(3));
  assert!(!untouched.offer(&r));
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());
  let mut p=projection(3);p.add_presets=["codex","antigravity","gemini","opencode","custom"].into_iter().map(String::from).collect();
  assert!(g.publish(p));
  for bad in ["unknown","/private"]{assert!(parse_settings_request(text.replace("gemini",bad).as_bytes()).is_none());}
  assert!(parse_settings_request(request(r#"{"kind":"add_profile_preset","preset":"gemini","install":true}"#).as_bytes()).is_none());
  assert!(!g.offer(&parse_settings_request(text.replace("expectedRevision\":3","expectedRevision\":2").as_bytes()).unwrap().0));
  assert!(g.offer(&r));assert!(!g.offer(&r));
 }
 #[test]fn asset_namespace_is_exclusive(){
  assert_eq!(classify_settings_asset("GET",SETTINGS_ENTRY,None,0),Some("settings/settings.html"));
  for path in ["/browser.html","/settings/browser.html","/settings/../main.js","/settings/chunk-a12345.js","/settings/icons/../x.svg","/settings/api/preview/agent/settings","/settings/settings/settings.html"]{assert!(classify_settings_asset("GET",path,None,0).is_none(),"{path}")}
  assert!(classify_settings_asset("POST",SETTINGS_ENTRY,None,0).is_none());assert!(classify_settings_asset("GET",SETTINGS_ENTRY,Some("x"),0).is_none());
  assert!(super::super::classify("GET",SETTINGS_ENTRY,None,false,false,0).is_none());
  assert_eq!(classify_settings_asset("GET","/settings/chunk-ABCDEFGH.js",None,0),Some("settings/chunk-ABCDEFGH.js"));
 }
 #[test]fn exact_wire_rejects_duplicate_extra_paths_and_generic_commands(){
  for c in [r#"{"kind":"add_profile"}"#,r#"{"kind":"edit_profile","profileId":"profile-1","profileRevision":7}"#,r#"{"kind":"delete_profile","profileId":"profile-1","profileRevision":7}"#,r#"{"kind":"set_role","profileId":"profile-1","profileRevision":7,"role":"researcher","enabled":false}"#]{
   let w=request(c);let (_,raw)=parse_settings_request(w.as_bytes()).unwrap();assert!(raw.unwrap().ends_with(b"}"));
  }
  for c in [r#"{"kind":"add_profile","kind":"add_profile"}"#,r#"{"kind":"edit_profile","profileId":"../x","profileRevision":7}"#,r#"{"kind":"add_profile","program":"/private"}"#,r#"{"kind":"set_role","profileId":"profile-1","profileRevision":7,"role":"researcher","enabled":false,"approved":true}"#,r#"{"kind":"answer_permission","reviewId":"x"}"#,r#"{"kind":"set_resource","resourceId":"x"}"#,r#"{"kind":"edit_profile","profileId":"profile-1","profileRevision":9007199254740992}"#]{assert!(parse_settings_request(request(c).as_bytes()).is_none(),"{c}")}
  let w=request(r#"{"kind":"add_profile"}"#);
  for bad in [w.replace("viewId",r"view\u0049d"),w.replace("expectedRevision\":3","expectedRevision\":03"),w.replace("4111","1111"),w.replace(&bind(),&"0".repeat(64)),w.replace("\"intent\":","\"scope\":\"x\",\"intent\":"),w.replace("agent.settings.review","agent.settings.commit")]{assert!(parse_settings_request(bad.as_bytes()).is_none(),"{bad}")}
 }
 #[test]fn current_binding_revision_role_and_unique_view_consumption(){
  let mut g=SettingsGate::new(bind()).unwrap();assert!(!g.offer(&read()));assert!(g.ready());assert!(!g.ready());
  assert!(!g.offer(&SettingsRequest::Read{binding:"b".repeat(64)}));assert!(g.offer(&read()));assert!(!g.offer(&read()));assert!(g.publish(projection(3)));
  let valid=request(r#"{"kind":"set_role","profileId":"profile-1","profileRevision":7,"role":"researcher","enabled":false}"#);
  let (r,_)=parse_settings_request(valid.as_bytes()).unwrap();
  for bad in [valid.replace("expectedRevision\":3","expectedRevision\":2"),valid.replace("profileRevision\":7","profileRevision\":8"),valid.replace("false","true"),valid.replace("view-a","view-b"),valid.replace(&bind(),&"c".repeat(64))]{
   assert!(!g.offer(&parse_settings_request(bad.as_bytes()).unwrap().0));
  }
  assert!(g.offer(&r));assert!(!g.offer(&r));assert!(!g.offer(&read()));assert!(!g.publish(projection(4)));
  let SettingsRequest::Review{review,..}=r.clone()else{unreachable!()};
  let mut other=review.clone();other.request_id="22222222-2222-4222-8222-222222222222".into();assert!(!g.review_ended(&other));assert!(g.review_ended(&review));assert!(!g.review_ended(&review));
  assert!(!g.publish(projection(3)));assert!(g.publish(projection(4)));assert!(!g.offer(&r));
  assert!(g.clear(4));assert!(!g.offer(&r));assert!(!g.offer(&read()));assert!(!g.publish(projection(4)));g.retire();assert!(g.retired());assert!(!g.ready());assert!(!g.offer(&read()));assert!(!g.publish(projection(5)));
 }
 #[test]fn read_only_and_unavailable_are_never_edit_authority(){
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());
  let mut v=projection(3);v.capabilities=SettingsCapabilities{add:false,edit:false,delete:false,roles:false,mcp_manager:false,global_builtin:false};assert!(g.publish(v));
  let (r,_)=parse_settings_request(request(r#"{"kind":"add_profile"}"#).as_bytes()).unwrap();assert!(!g.offer(&r));assert!(!g.offer(&read()));assert!(g.clear(4));assert!(!g.offer(&r));
 }
 #[test]fn bounded_defaults_are_exact_changed_local_draft_only(){
  let roles=r#"{"coordinator":false,"executor":false,"verifier":false,"writer":true,"reviewer":false,"translator":false,"assistant":false,"researcher":true}"#;
  let command=format!(r#"{{"kind":"review_profile_defaults","profileId":"profile-1","profileRevision":7,"contextBudget":"8192","roles":{roles}}}"#);
  let w=request(&command);let (r,_)=parse_settings_request(w.as_bytes()).unwrap();
  let SettingsRequest::Review{review,..}=r.clone()else{unreachable!()};
  let SettingsCommand::ReviewProfileDefaults{context_budget,roles,..}=review.command else{unreachable!()};
  assert_eq!(context_budget,Some(8192));assert_eq!(roles,BTreeSet::from(["writer".into(),"researcher".into()]));
  for bad in [w.replace("8192","0"),w.replace("8192","08192"),w.replace("8192","4294967296"),w.replace("8192","8k"),w.replace("\"writer\":true","\"writer\":1"),w.replace(",\"assistant\":false",""),w.replace("\"writer\":true","\"writer\":true,\"writer\":false"),w.replace("\"contextBudget\":","\"maxOutput\":12,\"contextBudget\":")]{
   assert!(parse_settings_request(bad.as_bytes()).is_none(),"{bad}")
  }
  let (reset,_)=parse_settings_request(w.replace("8192","default").as_bytes()).unwrap();
  let SettingsRequest::Review{review,..}=reset else{unreachable!()};
  assert!(matches!(review.command,SettingsCommand::ReviewProfileDefaults{context_budget:None,..}));
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());
  let mut p=projection(3);p.capabilities.roles=false;assert!(g.publish(p));
  assert!(!g.offer(&r)); // role edit disabled despite profile edit enabled.
  let same=w.replace("8192","4096").replace("\"writer\":true","\"writer\":false");
  assert!(!g.offer(&parse_settings_request(same.as_bytes()).unwrap().0)); // no-op not a reviewed draft.
  let budget_only=w.replace("\"writer\":true","\"writer\":false");
  assert!(g.offer(&parse_settings_request(budget_only.as_bytes()).unwrap().0));
  assert!(!g.offer(&r)); // consumed view never rearmed.
 }

 #[test]fn apply_is_distinct_from_review_and_only_exact_result_allows_refresh(){
  let roles=r#"{"coordinator":false,"executor":false,"verifier":false,"writer":true,"reviewer":false,"translator":false,"assistant":false,"researcher":true}"#;
  let old_command=format!(r#"{{"kind":"review_profile_defaults","profileId":"profile-1","profileRevision":7,"contextBudget":"8192","roles":{roles}}}"#);
  let old=request(&old_command);let apply=old.replace("review_profile_defaults","apply_profile_defaults");
  let old_request=parse_settings_request(old.as_bytes()).unwrap().0;
  let apply_request=parse_settings_request(apply.as_bytes()).unwrap().0;
  let SettingsRequest::Review{review:old_review,..}=old_request.clone()else{unreachable!()};
  let SettingsRequest::Review{review,..}=apply_request.clone()else{unreachable!()};
  assert!(matches!(review.command,SettingsCommand::ApplyProfileDefaults{..}));
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(projection(3)));assert!(g.offer(&old_request));
  assert!(!g.defaults_result(&old_review,SettingsDefaultsResult::Applied{profile_revision:8}));
  assert!(g.review_ended(&old_review));assert!(g.publish(projection(4)));
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());g.publish(projection(3));assert!(g.offer(&apply_request));
  assert!(!g.defaults_result(&review,SettingsDefaultsResult::Applied{profile_revision:7}));
  assert!(!g.defaults_result(&old_review,SettingsDefaultsResult::Applied{profile_revision:8}));
  assert!(!g.publish(projection(4)));assert!(!g.review_ended(&review));assert!(g.defaults_result(&review,SettingsDefaultsResult::Applied{profile_revision:8}));
  assert!(!g.defaults_result(&review,SettingsDefaultsResult::Rejected));assert!(!g.offer(&read()));assert!(g.publish(projection(4)));
  // Unknown publication consumes the exact request and permits only a fresh
  // host read, not replay or a made-up revision.
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());g.publish(projection(3));assert!(g.offer(&apply_request));
  assert!(g.defaults_result(&review,SettingsDefaultsResult::Uncertain));assert!(!g.offer(&apply_request));assert!(g.publish(projection(4)));
 }

 #[test]fn metadata_apply_unicode_name_bounded_timeout_and_no_private_fields(){
  let roles=r#"{"coordinator":false,"executor":false,"verifier":false,"writer":false,"reviewer":false,"translator":false,"assistant":false,"researcher":true}"#;
  let command=format!(r#"{{"kind":"apply_profile_configuration","profileId":"profile-1","profileRevision":7,"name":"实验 \"A\"","enabled":false,"timeoutSeconds":240,"contextBudget":"4096","roles":{roles}}}"#);
  let w=request(&command);let (r,_)=parse_settings_request(w.as_bytes()).unwrap();
  let SettingsRequest::Review{review,..}=r.clone()else{unreachable!()};
  assert!(matches!(&review.command,SettingsCommand::ApplyProfileConfiguration{name:Some(n),enabled:false,timeout_seconds:240,..} if n=="实验 \"A\""));
  for bad in [w.replace("实验","sk-secret"),w.replace("实验","../path"),w.replace("实验",r"\u202e"),w.replace("timeoutSeconds\":240","timeoutSeconds\":3601"),w.replace("timeoutSeconds\":240","timeoutSeconds\":0"),
   w.replace("\"name\":","\"apiKey\":"),w.replace("\"name\":","\"name\":\"duplicate\",\"name\":"),w.replace("\"name\":","\"program\":\"private\",\"name\":")]{
   assert!(parse_settings_request(bad.as_bytes()).is_none(),"{bad}");
  }
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(projection(3)));assert!(g.offer(&r));
  assert!(!g.review_ended(&review));assert!(g.defaults_result(&review,SettingsDefaultsResult::Applied{profile_revision:8}));
  let mut missing=projection(3);missing.profiles.get_mut("profile-1").unwrap().timeout_seconds=None;
  let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(missing));assert!(!g.offer(&r));
 }

 #[test]fn actual_probe_review_and_private_ordinals_require_exact_view_profile_and_change(){
  let roles=r#"{"coordinator":false,"executor":false,"verifier":false,"writer":false,"reviewer":false,"translator":false,"assistant":false,"researcher":true}"#;
  let wire=format!(r#"{{"kind":"apply_profile_configuration","profileId":"profile-1","profileRevision":7,"enabled":true,"timeoutSeconds":180,"contextBudget":"4096","roles":{roles},"choices":{{"model":3}}}}"#);
  let parse=|s:&str|parse_settings_request(request(s).as_bytes()).map(|(r,_)|r);
  let apply=parse(&wire).unwrap();
  for bad in [wire.replace(r#""model":3"#,r#""model":0"#),wire.replace(r#""model":3"#,r#""model":66"#),wire.replace(r#""model":3"#,r#""model":"gpt-5""#),wire.replace(r#""model":3"#,r#""providerId":3"#),wire.replace(r#""model":3"#,r#""model":3,"model":2"#),wire.replace(r#""model":3"#,"")]{
   assert!(parse(&bad).is_none(),"{bad}");
  }
  let gate=|projection|{let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(projection));g};
  let mut unprobed=gate(projection(3));assert!(!unprobed.offer(&apply));
  let mut shown=projection(3);shown.profiles.get_mut("profile-1").unwrap().probe_choices.insert("model".into(),(2,3));
  for bad in [wire.replace(r#""model":3"#,r#""model":2"#),wire.replace(r#""model":3"#,r#""model":4"#),wire.replace(r#""model":3"#,r#""thinking":2"#)]{
   assert!(!gate(shown.clone()).offer(&parse(&bad).unwrap()),"{bad}");
  }
  let mut g=gate(shown.clone());assert!(g.offer(&apply));assert!(!g.offer(&apply));
  let probe=parse(r#"{"kind":"review_profile_probe","profileId":"profile-1","profileRevision":7}"#).unwrap();
  assert!(gate(shown.clone()).offer(&probe));shown.profiles.get_mut("profile-1").unwrap().enabled=false;assert!(!gate(shown).offer(&probe));
  assert!(parse(r#"{"kind":"review_profile_probe","profileId":"profile-1","profileRevision":7,"approved":true}"#).is_none());
 }

 #[test]fn global_builtin_apply_is_closed_current_row_and_receipt_only(){
  let wire=r#"{"kind":"apply_global_builtin","resourceId":"builtin.skills.author-skill","resourceRevision":3,"enabled":false}"#;
  let parse=|s:&str|parse_settings_request(request(s).as_bytes()).map(|(r,_)|r);
  let apply=parse(wire).unwrap();let SettingsRequest::Review{review,..}=&apply else{panic!("expected review")};
  let make=|p|{let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(p));g};
  let mut read_only=make(projection(3));assert!(!read_only.offer(&apply));
  let mut shown=projection(3);shown.capabilities.global_builtin=true;shown.global_builtins.insert("builtin.skills.author-skill".into(),(3,true));
  for bad in [wire.replace("builtin.skills.author-skill","workspace.skills.author-skill"),wire.replace("builtin.skills.author-skill","../private"),wire.replace(r#""enabled":false"#,r#""enabled":false,"level":"global""#),wire.replace(r#""enabled":false"#,r#""enabled":false,"digest":"private""#)]{
   assert!(parse(&bad).is_none(),"{bad}");
  }
  for stale in [wire.replace("author-skill","unknown"),wire.replace(r#""resourceRevision":3"#,r#""resourceRevision":4"#),wire.replace(r#""enabled":false"#,r#""enabled":true"#)]{
   assert!(!make(shown.clone()).offer(&parse(&stale).unwrap()));
  }
  let mut g=make(shown.clone());assert!(g.offer(&apply));assert!(!g.offer(&apply));
  assert!(!g.review_ended(review));assert!(!g.defaults_result(review,SettingsDefaultsResult::Rejected));
  let mut other=review.clone();other.request_id="22222222-2222-4222-8222-222222222222".into();
  assert!(!g.global_builtin_result(&other,SettingsGlobalBuiltinResult::Applied));
  assert!(g.global_builtin_result(review,SettingsGlobalBuiltinResult::Uncertain));assert!(!g.offer(&apply));assert!(!g.global_builtin_result(review,SettingsGlobalBuiltinResult::Applied));
  assert!(g.publish(projection(4)));assert!(!g.offer(&apply));
 }


 #[test]fn actual_rules_apply_requires_exact_rule_witness_and_distinct_receipt(){
  let wire=r#"{"kind":"apply_global_rules","savedRevision":"0","rules":["保持边界","Line\nTwo","quoted \"value\"","UTF-16 \ud83d\ude00"]}"#;
  let parse=|s:&str|parse_settings_request(request(s).as_bytes()).map(|(r,_)|r);
  let apply=parse(wire).unwrap();let SettingsRequest::Review{review,..}=&apply else{panic!("expected review")};
  assert_eq!(review.command,SettingsCommand::ApplyGlobalRules{saved_revision:0,rules:vec!["保持边界".into(),"Line\nTwo".into(),"quoted \"value\"".into(),"UTF-16 😀".into()]});
  let make=|p|{let mut g=SettingsGate::new(bind()).unwrap();g.ready();g.offer(&read());assert!(g.publish(p));g};
  assert!(!make(projection(3)).offer(&apply));
  let mut shown=projection(3);shown.global_rules=Some((0,vec![]));
  for bad in [
   wire.replace(r#""savedRevision":"0""#,r#""savedRevision":0"#),
   wire.replace(r#""savedRevision":"0""#,r#""savedRevision":"00""#),
   wire.replace(r#""savedRevision":"0""#,r#""savedRevision":"0","scope":"global""#),
   wire.replace(r#""savedRevision":"0""#,r#""savedRevision":"0","path":"private""#),
   wire.replace("保持边界",r#"\u0000"#),
   wire.replace("保持边界",&"中".repeat(342)),
   wire.replace("保持边界",r#"\ud800"#),
  ]{assert!(parse(&bad).is_none(),"{bad}");}
  let stale=parse(&wire.replace(r#""savedRevision":"0""#,r#""savedRevision":"1""#)).unwrap();assert!(!make(shown.clone()).offer(&stale));
  let unchanged=parse(r#"{"kind":"apply_global_rules","savedRevision":"0","rules":[]}"#).unwrap();assert!(!make(shown.clone()).offer(&unchanged));
  let long=format!(r#"{{"kind":"apply_global_rules","savedRevision":"0","rules":["{}","{}","{}"]}}"#,"a".repeat(1024),"b".repeat(1024),"c".repeat(1024));
  assert!(request(&long).len()>ORDINARY_SETTINGS_REQUEST&&parse(&long).is_some());
  let ordinary=request(r#"{"kind":"add_profile"}"#)+" ".repeat(ORDINARY_SETTINGS_REQUEST).as_str();
  assert!(parse_settings_request(ordinary.as_bytes()).is_none());
  let mut gate=make(shown);assert!(gate.offer(&apply));assert!(!gate.offer(&apply));
  assert!(!gate.review_ended(review));assert!(!gate.global_builtin_result(review,SettingsGlobalBuiltinResult::Applied));
  assert!(gate.global_rules_result(review,SettingsGlobalRulesResult::Uncertain));assert!(!gate.global_rules_result(review,SettingsGlobalRulesResult::Applied));
  assert!(gate.publish(projection(4)));assert!(!gate.offer(&apply));
 }
}
