//! Host-only activation ledger. Discovery, activation, authorization and successful
//! execution are four separate events. No host policy enters the model view.
use std::{collections::{BTreeMap, BTreeSet},sync::{Arc,Weak}};
use crate::research_session::ResearchSessionLease;
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use uuid::Uuid;

const MAX_ENTRIES: usize = 1024;
const MAX_PRELOAD: usize = 8;
const MIN_CALLS: u64 = 2;
pub const MAX_DESCRIPTION_BYTES: usize = 1024;
pub const LOAD: &str = "load";
pub const READER: &str = "read_workspace_file";

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum CapabilityKind {Tool, Mcp, Skill, Workflow}

/// Owner-only display of the frozen reviewed directory. Loaded is a catalogue
/// observation, not an effect grant. No stable alias, revision or schema.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ComposerCapabilityKind{Mcp,Subagent,Skill,Workflow}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ComposerCapability{pub kind:ComposerCapabilityKind,pub title:String,pub description:String,pub loaded:bool}
/// Only descriptive fields from an actual reviewed helper directory. No
/// candidate token, profile identity, path or child tool grant is included.
fn composer_row(kind:ComposerCapabilityKind,title:&str,description:&str,loaded:bool)->Option<ComposerCapability>{
    if crate::prompt_framework::portable_text_has_local_path(title)||crate::prompt_framework::portable_text_has_local_path(description){return None}
    Some(ComposerCapability{kind,title:short_public_description(title).ok()?,description:short_public_description(description).ok()?,loaded})
}
pub fn composer_subagents(directory:&[serde_json::Value])->Vec<ComposerCapability>{
    directory.iter().take(128).filter_map(|v|{
        let title=v.get("label").or_else(||v.get("alias"))?.as_str()?;
        let description=v.get("description").or_else(||v.get("purpose"))?.as_str()?;
        composer_row(ComposerCapabilityKind::Subagent,title,description,false)
    }).collect()
}

fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 192
        && value.split('/').all(|s| !s.is_empty() && s.bytes().all(|b|
            b.is_ascii_alphanumeric() || matches!(b,b'_' | b'-' | b'.' | b':')) && s != "." && s != "..")
}

/// This is a *public* description supplied by a host adapter, not a manifest,
/// configuration dump, credential, role grant or a stringified tool definition.
fn short_public_description(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(!text.is_empty() && !text.chars().any(char::is_control), "invalid capability description");
    let mut end = text.len().min(MAX_DESCRIPTION_BYTES);
    while !text.is_char_boundary(end) { end -= 1; }
    Ok(text[..end].to_owned())
}

#[derive(Debug, Clone)]
pub struct Entry { kind: CapabilityKind, name: String, description: String, revision: String }

#[derive(Serialize)]
pub struct PublicEntry<'a> { pub name: &'a str, pub description: &'a str }

impl Entry {
    pub fn new(kind: CapabilityKind, name: &str, description: &str, revision: &str) -> Result<Self> {
        ensure!(valid_name(name) && name != LOAD, "invalid or reserved capability name");
        ensure!(name != READER || kind == CapabilityKind::Tool, "reserved file reader");
        ensure!(revision.len()==64 && revision.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "invalid capability revision");
        Ok(Self {kind, name:name.into(), description:short_public_description(description)?, revision:revision.into()})
    }
    pub fn name(&self) -> &str { &self.name }
    pub fn kind(&self) -> CapabilityKind { self.kind }
    pub fn revision(&self) -> &str { &self.revision }
    pub fn public(&self) -> PublicEntry<'_> { PublicEntry {name:&self.name, description:&self.description} }
}

/// Role capability metadata deliberately has no identity/configuration/policy slot.
#[derive(Serialize)]
pub struct SubagentCapability { role: &'static str, tools: Vec<String> }
#[derive(Clone,Copy,Debug)]
pub enum Role { Coordinator, Executor, Verifier, Reviewer, Writer, Researcher }
impl SubagentCapability {
    /// The host maps the role binding to a tool surface; this list is descriptive,
    /// not a credential and never grants child tasks the parent's authorizations.
    pub fn new(role: Role, tools: impl IntoIterator<Item=String>) -> Result<Self> {
        let mut sorted=BTreeSet::new();
        for name in tools {
            ensure!(valid_name(&name), "invalid subagent tool name");
            sorted.insert(name);
            ensure!(sorted.len()<=MAX_ENTRIES,"too many subagent tools");
        }
        let role=match role {Role::Coordinator=>"coordinator",Role::Executor=>"executor",Role::Verifier=>"verifier",Role::Reviewer=>"reviewer",Role::Writer=>"writer",Role::Researcher=>"researcher"};
        Ok(Self{role,tools:sorted.into_iter().collect()})
    }
}

#[derive(Clone,Default,Debug)]
struct Usage {calls:u64,last:u64}
/// Host-to-host only, deliberately not serializable or cloneable. Consumed at
/// confirmed compaction handoff, never created from an agent's summary.
pub struct PreloadReceipt {scope:CatalogScope,source:Uuid, frequent: Vec<(String,String)>,
    // Declarative recipes additionally require the exact already-reviewed
    // source lease. A receipt cannot keep that authority alive or transfer
    // it to a freshly approved lease, including a same-ID restored project.
    recipe_source:Option<Weak<ResearchSessionLease>>,
}
impl PreloadReceipt{
    pub(crate) fn bind_recipe_source(&mut self,source:Weak<ResearchSessionLease>){
        self.recipe_source=Some(source);
    }
    pub(crate) fn same_recipe_source(&self,held:&Arc<ResearchSessionLease>)->bool{
        self.recipe_source.as_ref().and_then(Weak::upgrade).is_some_and(|source|Arc::ptr_eq(&source,held))
    }
    pub(crate) fn candidates(&self)->impl Iterator<Item=(&str,&str)>{
        self.frequent.iter().map(|(name,revision)|(name.as_str(),revision.as_str()))
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum CatalogScope { Research{workspace:Uuid,task:Option<Uuid>}, IndependentChat(Uuid) }

pub struct SessionCatalog {
    scope:CatalogScope, session:Uuid,
    frozen:BTreeMap<String,Entry>, staged:BTreeMap<String,Entry>, active:BTreeSet<String>, uses:BTreeMap<String,Usage>,
    clock:u64, fresh:bool,
}
impl SessionCatalog {
    pub fn new(workspace:Uuid,task:Option<Uuid>,entries:Vec<Entry>,live:impl FnMut(&Entry)->bool)->Result<Self>{
        Self::new_scoped(CatalogScope::Research{workspace,task},entries,live)
    }
    pub(crate) fn independent(chat:Uuid,entries:Vec<Entry>)->Result<Self>{
        ensure!(!chat.is_nil()&&chat.get_version_num()==4&&entries.iter().all(|e|e.kind==CapabilityKind::Tool),"Invalid independent capability catalogue");
        Self::new_scoped(CatalogScope::IndependentChat(chat),entries,|_|true)
    }
    fn new_scoped(scope:CatalogScope,entries:Vec<Entry>,mut live:impl FnMut(&Entry)->bool)->Result<Self>{
        ensure!(entries.len()<=MAX_ENTRIES,"too many capabilities");
        let mut frozen=BTreeMap::new();
        for e in entries { ensure!(frozen.insert(e.name.clone(),e).is_none(),"duplicate capability"); }
        let mut active=BTreeSet::new();
        if frozen.get(READER).is_some_and(&mut live) { active.insert(READER.into()); }
        Ok(Self{scope,session:Uuid::new_v4(),frozen,staged:BTreeMap::new(),active,uses:BTreeMap::new(),clock:0,fresh:true})
    }
    pub fn get(&self,name:&str)->Option<&Entry>{self.staged.get(name).or_else(||self.frozen.get(name))}
    /// Host control-plane only: explicitly publish an exact reviewed executable
    /// or declarative PTC revision. Not an agent tool. The host must authenticate
    /// the review for this workspace/task, check the live source/build receipt
    /// and never accept a claim of approval from the requesting model.
    /// The bootstrap catalog remains frozen; activation is still a separate load.
    pub fn stage_reviewed_ptc(&mut self,entry:Entry,expected_revision:&str,host_check:impl FnOnce(&Entry)->bool)->Result<()>{
        ensure!(entry.kind==CapabilityKind::Tool && litshop_plugins::ptc_wire::is_name(&entry.name),"invalid PTC name");
        ensure!(entry.revision==expected_revision && host_check(&entry),"candidate unavailable");
        let prior=self.get(&entry.name);
        if let Some(prior)=prior{
            ensure!(prior.kind==CapabilityKind::Tool,"name collision");
            if prior.revision==entry.revision{
                ensure!(prior.description==entry.description,"candidate description changed");
                return Ok(());
            }
            ensure!(!self.active.contains(&entry.name),"active capability revision is pinned");
        }
        // Count distinct effective names, not duplicate staged overrides.
        if prior.is_none(){
            let extra=self.staged.keys().filter(|k|!self.frozen.contains_key(*k)).count();
            ensure!(self.frozen.len()+extra<MAX_ENTRIES,"too many capabilities");
        }
        self.staged.insert(entry.name.clone(),entry);
        Ok(())
    }
    pub fn descriptors(&self,kind:CapabilityKind)->impl Iterator<Item=PublicEntry<'_>> {
        self.frozen.values().filter(move |e| e.kind==kind).map(Entry::public)
    }
    pub(crate) fn composer_research_rows(&self,project:Uuid,task:Uuid)->Option<Vec<ComposerCapability>>{
        if self.scope!=(CatalogScope::Research{workspace:project,task:Some(task)}){return None}
        Some(self.frozen.values().filter_map(|e|{
            let (kind,title)=match e.kind{
                CapabilityKind::Mcp=>(ComposerCapabilityKind::Mcp,e.description.clone()),
                CapabilityKind::Skill=>(ComposerCapabilityKind::Skill,e.name.rsplit('/').next()?.to_owned()),
                CapabilityKind::Workflow=>(ComposerCapabilityKind::Workflow,e.name.rsplit('/').next()?.to_owned()),
                CapabilityKind::Tool=>return None,
            };
            // Distinguish built-in and workspace documents without revealing
            // file paths; opaque MCP transport selection IDs stay private.
            let description=if e.kind==CapabilityKind::Mcp{if e.description.starts_with("MCP resource:"){"MCP resource".into()}else{"MCP tool".into()}}else{format!("{} · {}",if e.name.starts_with("builtin/"){"Built-in"}else{"Workspace"},e.description)};
            composer_row(kind,&title,&description,self.active.contains(&e.name))
        }).collect())
    }
    /// Validate both the original fingerprint and current host eligibility in the
    /// callback. Do not touch the effective rights; dispatch always rechecks them.
    pub fn load(&mut self,name:&str,mut live:impl FnMut(&Entry)->bool)->Result<&Entry>{
        let e=self.staged.get(name).or_else(||self.frozen.get(name)).filter(|e|live(e)).context("capability unavailable")?;
        self.active.insert(e.name.clone()); self.fresh=false; Ok(e)
    }
    pub fn is_active(&self,name:&str,mut live:impl FnMut(&Entry)->bool)->bool{
        name==LOAD || (self.active.contains(name)&&self.get(name).is_some_and(&mut live))
    }
    pub fn active_names(&self,mut live:impl FnMut(&Entry)->bool)->Vec<String>{
        std::iter::once(LOAD.to_owned()).chain(self.active.iter().filter(|name|
            self.get(*name).is_some_and(&mut live)).cloned()).collect()
    }
    /// Only call when the actual handler returns a confirmed success, not at
    /// schema advertisement, request, approval or queue time.
    pub fn record_success(&mut self,name:&str,mut live:impl FnMut(&Entry)->bool)->bool {
        if name==LOAD || !self.is_active(name,&mut live){return false}
        self.clock=self.clock.saturating_add(1);
        let u=self.uses.entry(name.into()).or_default();
        u.calls=u.calls.saturating_add(1);u.last=self.clock;self.fresh=false;true
    }
    pub fn preload_receipt(&self)->PreloadReceipt {
        let mut freq=self.uses.iter().filter(|(n,u)|u.calls>=MIN_CALLS && n.as_str()!=READER &&
            self.get(n).is_some_and(|e|matches!(e.kind,CapabilityKind::Tool|CapabilityKind::Mcp))).collect::<Vec<_>>();
        freq.sort_by(|(na,a),(nb,b)| b.calls.cmp(&a.calls).then_with(||b.last.cmp(&a.last)).then_with(||na.cmp(nb)));
        PreloadReceipt{scope:self.scope,source:self.session,recipe_source:None,frequent:freq.into_iter().take(MAX_PRELOAD)
            .filter_map(|(n,_)|self.get(n).map(|e|(n.clone(),e.revision.clone()))).collect()}
    }
    /// Call only after the compaction manager confirms a successful fresh
    /// session handoff, while assembling its first (not already sent) context.
    /// Check the exact destination before expensive host-side source
    /// witnesses; the mutating handoff repeats this check under its lock.
    pub(crate) fn accepts_handoff(&self,receipt:&PreloadReceipt)->bool{
        self.fresh&&receipt.source!=self.session&&receipt.scope==self.scope
    }
    pub fn apply_handoff(&mut self,receipt:PreloadReceipt,mut live:impl FnMut(&Entry)->bool)->Result<Vec<String>> {
        ensure!(self.accepts_handoff(&receipt),"wrong or already active compaction destination");
        self.fresh=false;
        let mut restored=vec![];
        for (name,revision) in receipt.frequent{
            if self.get(&name).is_some_and(|e|e.revision==revision&&live(e)){
                self.active.insert(name.clone());restored.push(name);
            }
        }
        Ok(restored)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn e(kind:CapabilityKind,name:&str,digit:char)->Entry{
        Entry::new(kind,name,"查找匹配的条目",&digit.to_string().repeat(64)).unwrap()
    }
    fn mk(ready:bool)->Vec<Entry>{
        vec![e(CapabilityKind::Tool,READER,'a'),e(CapabilityKind::Tool,"find",'b'),
             e(CapabilityKind::Mcp,"mcp_search",'c'),e(CapabilityKind::Skill,"workspace/skills/report",'d'),
             e(CapabilityKind::Workflow,"builtin/workflows/verify",'e'),e(CapabilityKind::Tool,"other",if ready{'f'}else{'0'})]
    }
    #[test]
    fn composer_rows_exact_scope_and_load_observation_not_grant(){
        let workspace=Uuid::new_v4();let task=Uuid::new_v4();
        let mut c=SessionCatalog::new(workspace,Some(task),mk(true),|_|true).unwrap();
        assert!(c.composer_research_rows(workspace,Uuid::new_v4()).is_none());
        assert!(c.composer_research_rows(Uuid::new_v4(),task).is_none());
        let before=c.composer_research_rows(workspace,task).unwrap();
        assert_eq!(before.len(),3);
        assert!(before.iter().all(|r|!r.loaded));
        assert!(before.iter().all(|r|!r.title.contains("mcp_search")&&!r.title.contains("workspace/")));
        c.load("mcp_search",|_|true).unwrap();
        let after=c.composer_research_rows(workspace,task).unwrap();
        assert_eq!(after.iter().filter(|r|r.loaded).count(),1);
        assert!(!c.is_active("mcp_search",|_|false)); // display is not authority
        let helpers=composer_subagents(&[serde_json::json!({"candidate_id":"opaque","alias":"Executor 1","purpose":"Perform research","profile_id":"private"})]);
        assert_eq!(helpers[0].title,"Executor 1");assert_eq!(helpers[0].description,"Perform research");
        assert!(!helpers[0].loaded);
        assert!(composer_subagents(&[serde_json::json!({"label":"Helper","description":"/home/owner/private"})]).is_empty());
    }
    #[test]
    fn defaults_and_real_success_control_preload_and_live_revocation(){
        let w=Uuid::new_v4();let t=Some(Uuid::new_v4());
        let mut a=SessionCatalog::new(w,t,mk(true),|_|true).unwrap();
        assert_eq!(a.active_names(|_|true),[LOAD,READER]);
        assert!(!a.record_success("find",|_|true));
        for (name,n) in [("find",3),("mcp_search",2),("other",4),("workspace/skills/report",3),("builtin/workflows/verify",1)]{
            a.load(name,|_|true).unwrap();
            for _ in 0..n{assert!(a.record_success(name,|_|true))}
        }
        assert!(!a.is_active("find",|_|false));
        let mut target=SessionCatalog::new(w,t,mk(false),|_|false).unwrap();
        assert_eq!(target.active_names(|_|true),[LOAD]);
        assert!(a.apply_handoff(a.preload_receipt(),|_|true).is_err());
        // Changed revision of other and live-revoked mcp_search never return.
        assert_eq!(target.apply_handoff(a.preload_receipt(),|e|e.name()!="mcp_search").unwrap(),["find"]);
        assert!(target.apply_handoff(a.preload_receipt(),|_|true).is_err());
        assert_eq!(target.active_names(|_|true),[LOAD,"find"]);
        let mut unrelated=SessionCatalog::new(w,None,mk(true),|_|true).unwrap();
        assert!(unrelated.apply_handoff(a.preload_receipt(),|_|true).is_err());
        let mut intact=SessionCatalog::new(w,t,mk(true),|_|true).unwrap();
        assert_eq!(intact.apply_handoff(a.preload_receipt(),|_|true).unwrap(),["other","find","mcp_search"]);
    }
    #[test]
    fn independent_chat_and_research_capability_receipts_never_cross_scope(){
        let same_uuid=Uuid::new_v4();let defs=vec![e(CapabilityKind::Tool,"find",'a')];
        let mut chat=SessionCatalog::independent(same_uuid,defs.clone()).unwrap();
        chat.load("find",|_|true).unwrap();
        for _ in 0..2{assert!(chat.record_success("find",|_|true));}
        let mut research=SessionCatalog::new(same_uuid,None,defs.clone(),|_|true).unwrap();
        assert!(research.apply_handoff(chat.preload_receipt(),|_|true).is_err());
        let mut other_chat=SessionCatalog::independent(Uuid::new_v4(),defs.clone()).unwrap();
        assert!(other_chat.apply_handoff(chat.preload_receipt(),|_|true).is_err());
        let mut same_chat=SessionCatalog::independent(same_uuid,defs).unwrap();
        assert_eq!(same_chat.apply_handoff(chat.preload_receipt(),|_|true).unwrap(),["find"]);
    }
    #[test]
    fn public_catalog_has_only_names_descriptions_and_roles_never_host_details(){
        let mut text="界".repeat(341);text.push('界');
        let e=Entry::new(CapabilityKind::Tool,"list",&text,&"a".repeat(64)).unwrap();
        assert_eq!(e.public().description.len(),1023);
        let doc=serde_json::to_value(e.public()).unwrap();
        assert_eq!(doc.as_object().unwrap().len(),2);
        assert_eq!(doc["name"],"list");
        assert!(doc.get("revision").is_none());
        let role=SubagentCapability::new(Role::Executor,["list".into(),"find".into(),"list".into()]).unwrap();
        assert_eq!(serde_json::to_value(role).unwrap(),serde_json::json!({"role":"executor","tools":["find","list"]}));
        assert!(SubagentCapability::new(Role::Reviewer,["/path/to/conf".into()]).is_err());
        assert!(Entry::new(CapabilityKind::Mcp,READER,"x",&"a".repeat(64)).is_err());
        assert!(Entry::new(CapabilityKind::Tool,LOAD,"x",&"a".repeat(64)).is_err());
    }
    #[test]
    fn explicit_staging_pins_revision_without_granting_or_rewriting_frozen_catalog(){
        let w=Uuid::new_v4();
        let mut a=SessionCatalog::new(w,None,mk(true),|_|true).unwrap();
        let entry=e(CapabilityKind::Tool,"ptc_count",'c');
        let sha=entry.revision().to_string();
        assert!(a.stage_reviewed_ptc(entry.clone(),&sha,|_|false).is_err());
        assert!(a.stage_reviewed_ptc(entry.clone(),&"e".repeat(64),|_|true).is_err());
        assert!(a.get("ptc_count").is_none());
        let before=serde_json::to_value(a.descriptors(CapabilityKind::Tool).collect::<Vec<_>>()).unwrap();
        a.stage_reviewed_ptc(entry,&sha,|_|true).unwrap();
        assert!(!a.is_active("ptc_count",|_|true));
        assert!(a.load("ptc_count",|_|false).is_err());
        let next=e(CapabilityKind::Tool,"ptc_count",'d');
        a.stage_reviewed_ptc(next,&"d".repeat(64),|_|true).unwrap();
        assert_eq!(a.load("ptc_count",|e|e.revision()=="d".repeat(64)).unwrap().revision(),"d".repeat(64));
        assert!(!a.is_active("ptc_count",|_|false));
        assert!(a.stage_reviewed_ptc(e(CapabilityKind::Tool,"ptc_count",'e'),&"e".repeat(64),|_|true).is_err());
        assert!(a.stage_reviewed_ptc(e(CapabilityKind::Tool,"find",'a'),&"a".repeat(64),|_|true).is_err());
        assert_eq!(before,serde_json::to_value(a.descriptors(CapabilityKind::Tool).collect::<Vec<_>>()).unwrap());
    }
    #[test]
    fn occasional_calls_and_merely_loading_do_not_restore(){
        let w=Uuid::new_v4();let mut a=SessionCatalog::new(w,None,mk(true),|_|true).unwrap();
        a.load("find",|_|true).unwrap();assert!(a.record_success("find",|_|true));
        a.load("mcp_search",|_|true).unwrap();assert!(!a.record_success("mcp_search",|_|false));
        let mut b=SessionCatalog::new(w,None,mk(true),|_|true).unwrap();
        assert!(b.apply_handoff(a.preload_receipt(),|_|true).unwrap().is_empty());
    }
}
