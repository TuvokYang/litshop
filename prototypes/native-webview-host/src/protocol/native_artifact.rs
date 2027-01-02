//! Closed presented artifact admission identifies only an already published
//! native choice, never raw paths, task identities, or generic commands.
use super::{NativeTaskSelection,native_reader::{Flat,Token,canonical_uuid}};
pub const MAX_ARTIFACT_REQUEST:usize=2048;
/// Only an explicit pre-COM busy result is retryable. Once publication has
/// started, an unsuccessful result may have reached the renderer and is
/// definitive: never replay that publication.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ArtifactPublicationOutcome{Published,BusyBeforePost,Rejected}
/// Application-private unposted stage, not a renderer grant. No lifetime
/// extension and no persistence/automatic user action. The actual owner
/// must prove exact current stage at every attempt.
pub struct PendingArtifactPublication<T>{stage:T,until:std::time::Instant}
pub enum ArtifactPublicationAttempt<T>{Pending(PendingArtifactPublication<T>),Published(T),Retired}
impl<T> PendingArtifactPublication<T>{
 pub fn new(stage:T,now:std::time::Instant)->Self{Self{stage,until:now+std::time::Duration::from_secs(3)}}
 pub fn attempt(self,now:impl Fn()->std::time::Instant,current:impl FnOnce(&T)->bool,
  publish:impl FnOnce(&T)->ArtifactPublicationOutcome)->ArtifactPublicationAttempt<T>{
  if now()>=self.until||!current(&self.stage)||now()>=self.until{return ArtifactPublicationAttempt::Retired}
  match publish(&self.stage){
   ArtifactPublicationOutcome::BusyBeforePost=>ArtifactPublicationAttempt::Pending(self),
   ArtifactPublicationOutcome::Published=>ArtifactPublicationAttempt::Published(self.stage),
   ArtifactPublicationOutcome::Rejected=>ArtifactPublicationAttempt::Retired,
  }
 }
}

const MAX_ID:u64=9_007_199_254_740_991;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ArtifactOperation{Open,Preview,Diff}
impl ArtifactOperation{pub fn wire(self)->&'static str{match self{Self::Open=>"open",Self::Preview=>"preview",Self::Diff=>"diff"}}}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct ArtifactIntent{pub request_id:u64,pub owner:String,pub view_revision:u64,pub choice:String,pub operation:ArtifactOperation}
pub fn parse_artifact_intent(bytes:&[u8])->Option<ArtifactIntent>{
 if bytes.is_empty()||bytes.len()>MAX_ARTIFACT_REQUEST{return None}
 let mut p=Flat{bytes,pos:0};p.take(b'{')?;let mut fields=Vec::with_capacity(7);
 loop{let key=p.string()?;if fields.len()>=7||fields.iter().any(|(k,_)|*k==key){return None}
  p.take(b':')?;fields.push((key,p.token()?));p.ws();match p.bytes.get(p.pos).copied()?{b'}'=>{p.pos+=1;break},b','=>p.pos+=1,_=>return None}}
 p.ws();if p.pos!=bytes.len()||fields.len()!=7{return None}
 let get=|key:&str|fields.iter().find(|(k,_)|*k==key).map(|(_,v)|*v);
 if !matches!(get("version"),Some(Token::Integer(1)))||!matches!(get("type"),Some(Token::String("workbench.artifact.intent"))){return None}
 let Token::Integer(request_id)=get("requestId")?else{return None};
 let Token::Integer(view_revision)=get("viewRevision")?else{return None};
 let Token::String(owner)=get("owner")?else{return None};
 let Token::String(choice)=get("choice")?else{return None};
 let Token::String(operation)=get("operation")?else{return None};
 let operation=match operation{"open"=>ArtifactOperation::Open,"preview"=>ArtifactOperation::Preview,"diff"=>ArtifactOperation::Diff,_=>return None};
 if !canonical_uuid(owner,true)||!canonical_uuid(choice,true)||owner==choice{return None}
 Some(ArtifactIntent{request_id,owner:owner.into(),view_revision,choice:choice.into(),operation})
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct ArtifactChoice{pub(crate) id:String,pub(crate) preview:bool,pub(crate) diff:bool}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct ArtifactProjection{pub(crate) serial:u64,pub(crate) selection:NativeTaskSelection,pub(crate) owner:String,pub(crate) lineage:String,pub(crate) revision:u64,pub(crate) choices:Vec<ArtifactChoice>}
impl ArtifactProjection{
 pub(crate) fn checked(serial:u64,selection:NativeTaskSelection,owner:String,lineage:String,revision:u64,choices:Vec<ArtifactChoice>)->Option<Self>{
  if serial==0||!matches!(selection,NativeTaskSelection::Task{..})||!canonical_uuid(&owner,true)||!canonical_uuid(&lineage,true)||owner==lineage||!(1..=MAX_ID).contains(&revision)||choices.is_empty()||choices.len()>64
    ||choices.iter().enumerate().any(|(i,c)|!canonical_uuid(&c.id,true)||c.id==owner||c.id==lineage||choices[..i].iter().any(|prior|prior.id==c.id)){return None}
  Some(Self{serial,selection,owner,lineage,revision,choices})
 }
 fn matches(&self,i:&ArtifactIntent,serial:u64,selection:&NativeTaskSelection)->bool{
  self.serial==serial&&&self.selection==selection&&self.owner==i.owner&&self.revision==i.view_revision&&self.choices.iter().any(|c|c.id==i.choice&&match i.operation{ArtifactOperation::Open=>true,ArtifactOperation::Preview=>c.preview,ArtifactOperation::Diff=>c.diff})
 }
}
#[derive(Default)]
pub(crate) struct ArtifactGate{current:Option<ArtifactProjection>,last_revision:u64,last_request:u64,pending:Option<u64>}
impl ArtifactGate{
 pub(crate) fn clear(&mut self){self.current=None;self.pending=None;}
 pub(crate) fn new_document(&mut self){self.clear();self.last_request=0;}
 pub(crate) fn current(&self,serial:u64,selection:&NativeTaskSelection)->bool{self.current.as_ref().is_some_and(|p|p.serial==serial&&&p.selection==selection)}
 pub(crate) fn can_publish(&self,p:&ArtifactProjection,serial:u64,selection:&NativeTaskSelection)->bool{self.pending.is_none()&&p.revision>self.last_revision&&p.serial==serial&&&p.selection==selection}
 pub(crate) fn publish(&mut self,p:ArtifactProjection,serial:u64,selection:&NativeTaskSelection)->bool{
  if !self.can_publish(&p,serial,selection){return false}self.last_revision=p.revision;self.current=Some(p);true
 }
 pub(crate) fn offer(&mut self,i:&ArtifactIntent,serial:u64,selection:&NativeTaskSelection)->bool{
  if i.request_id<=self.last_request||self.pending.is_some()||!self.current.as_ref().is_some_and(|p|p.matches(i,serial,selection)){return false}
  self.last_request=i.request_id;self.pending=Some(i.request_id);true
 }
 pub(crate) fn admit(&mut self,i:&ArtifactIntent,serial:u64,selection:&NativeTaskSelection)->bool{
  if self.pending!=Some(i.request_id)||!self.current.as_ref().is_some_and(|p|p.matches(i,serial,selection)){return false}
  self.pending=None;true
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 const OWNER:&str="12345678-aaaa-4bbb-8ccc-123456789abc";const CHOICE:&str="12345678-aaaa-4bbb-9ccc-123456789abc";const LINEAGE:&str="12345678-aaaa-4bbb-accc-123456789abc";
 fn selection(rev:&str)->NativeTaskSelection{NativeTaskSelection::Task{project_id:OWNER.into(),task_id:CHOICE.into(),generation:"1".into(),task_revision:rev.into(),view_revision:3}}
 fn intent(id:u64,operation:&str)->String{format!(r#"{{"version":1,"type":"workbench.artifact.intent","requestId":{id},"owner":"{OWNER}","viewRevision":2,"choice":"{CHOICE}","operation":"{operation}"}}"#)}
 #[test]fn rejects_paths_duplicates_unknown_and_unsafe_ints(){
  let good=intent(1,"open");assert!(parse_artifact_intent(good.as_bytes()).is_some());
  for bad in [good.replace(CHOICE,"../../raw"),good.replace(CHOICE,OWNER),good.replace("open","execute"),good.replace("\"version\":1","\"version\":1,\"version\":1"),good.replace("\"choice\"","\"\\u0063hoice\""),good.replace("\"version\":1","\"version\":1,\"path\":\"x\""),good.replace("\"requestId\":1","\"requestId\":9007199254740992")]{assert!(parse_artifact_intent(bad.as_bytes()).is_none(),"{bad}")}
 }
 #[test]fn lineage_is_an_opaque_distinct_display_stamp_only(){
  let choice=||vec![ArtifactChoice{id:CHOICE.into(),preview:true,diff:false}];
  assert!(ArtifactProjection::checked(1,selection("1"),OWNER.into(),OWNER.into(),1,choice()).is_none());
  assert!(ArtifactProjection::checked(1,selection("1"),OWNER.into(),CHOICE.into(),1,choice()).is_none());
  assert!(ArtifactProjection::checked(1,selection("1"),OWNER.into(),"actual-attempt".into(),1,choice()).is_none());
  assert!(ArtifactProjection::checked(1,selection("1"),OWNER.into(),LINEAGE.into(),1,choice()).is_some());
 }
 #[test]fn exact_selection_distinct_single_requests_preserve_current_view(){
  let mut gate=ArtifactGate::default();let sel=selection("1");let p=ArtifactProjection::checked(4,sel.clone(),OWNER.into(),LINEAGE.into(),2,vec![ArtifactChoice{id:CHOICE.into(),preview:true,diff:false}]).unwrap();
  let a=parse_artifact_intent(intent(1,"open").as_bytes()).unwrap();let b=parse_artifact_intent(intent(2,"preview").as_bytes()).unwrap();
  assert!(!gate.offer(&a,4,&sel));assert!(gate.publish(p.clone(),4,&sel));assert!(!gate.offer(&a,5,&sel));assert!(!gate.offer(&a,4,&selection("2")));
  assert!(gate.offer(&a,4,&sel));assert!(gate.admit(&a,4,&sel));assert!(!gate.admit(&a,4,&sel));assert!(!gate.offer(&a,4,&sel));assert!(gate.offer(&b,4,&sel));assert!(gate.admit(&b,4,&sel));
  assert!(!gate.offer(&parse_artifact_intent(intent(3,"diff").as_bytes()).unwrap(),4,&sel));gate.clear();assert!(!gate.publish(p,4,&sel));
 }
}


#[cfg(test)]
mod publication_tests{
 use super::*;
 use std::{cell::Cell,time::{Duration,Instant}};
 #[test]
 fn retry_only_unposted_busy_retains_original_deadline_and_exact_stage(){
  let now=Instant::now();let posts=Cell::new(0);
  let stage=PendingArtifactPublication::new("exact prepared bytes",now);
  let ArtifactPublicationAttempt::Pending(stage)=stage.attempt(||now,|s|*s=="exact prepared bytes",|_|ArtifactPublicationOutcome::BusyBeforePost)else{panic!("pre-post busy must hold unpublished stage")};
  let ArtifactPublicationAttempt::Pending(stage)=stage.attempt(||now+Duration::from_millis(2900),|s|*s=="exact prepared bytes",|_|ArtifactPublicationOutcome::BusyBeforePost)else{panic!("same deadline must remain")};
  assert!(matches!(stage.attempt(||now+Duration::from_secs(3),|_|true,|_|{posts.set(posts.get()+1);ArtifactPublicationOutcome::Published}),ArtifactPublicationAttempt::Retired));
  assert_eq!(posts.get(),0);

  let stage=PendingArtifactPublication::new("exact prepared bytes",now);
  let ArtifactPublicationAttempt::Pending(stage)=stage.attempt(||now,|_|true,|_|ArtifactPublicationOutcome::BusyBeforePost)else{panic!("busy")};
  assert!(matches!(stage.attempt(||now+Duration::from_millis(350),|s|*s=="exact prepared bytes",|_|{posts.set(posts.get()+1);ArtifactPublicationOutcome::Published}),ArtifactPublicationAttempt::Published("exact prepared bytes")));
  assert_eq!(posts.get(),1);
 }
 #[test]
 fn revoked_scope_and_uncertain_publication_are_definitive(){
  let now=Instant::now();let calls=Cell::new(0);
  let stage=PendingArtifactPublication::new(1,now);
  let ArtifactPublicationAttempt::Pending(stage)=stage.attempt(||now,|_|true,|_|ArtifactPublicationOutcome::BusyBeforePost)else{panic!("busy")};
  assert!(matches!(stage.attempt(||now+Duration::from_millis(350),|_|false,|_|{calls.set(calls.get()+1);ArtifactPublicationOutcome::Published}),ArtifactPublicationAttempt::Retired));
  assert_eq!(calls.get(),0);
  assert!(matches!(PendingArtifactPublication::new(2,now).attempt(||now,|_|true,|_|{calls.set(calls.get()+1);ArtifactPublicationOutcome::Rejected}),ArtifactPublicationAttempt::Retired));
  assert_eq!(calls.get(),1);
 }
 #[test]
 fn scope_check_crossing_deadline_cannot_publish(){
  let now=Instant::now();let clock=Cell::new(now);let calls=Cell::new(0);
  let stage=PendingArtifactPublication::new(1,now);
  assert!(matches!(stage.attempt(||clock.get(),|_|{clock.set(now+Duration::from_secs(3));true},
   |_|{calls.set(calls.get()+1);ArtifactPublicationOutcome::Published}),ArtifactPublicationAttempt::Retired));
  assert_eq!(calls.get(),0);
 }
}
