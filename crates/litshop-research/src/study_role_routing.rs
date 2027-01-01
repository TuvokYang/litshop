//! Owner-local role routing. This tiny document is independent of the project
//! authority snapshot: changing a preference must not cancel a running ACP
//! lease, mutate an assignment, or silently renew anyone's project grant.
use super::*;
use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};

const FILE: &str="role-routing.json";
const LOCK: &str=".role-routing.lock";
const LIMIT:u64=256*1024;

#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyRoleRouting {
    project:String,
    pub revision:u64,
    // None is an explicit "manual" choice, not a stale-profile fallback.
    choices:Vec<(StudyAgentRole,Option<String>)>,
    // Append-only immutable identities for profiles outside the initial pool.
    issued:Vec<StudyAgentBinding>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked{schema:u8,sha256:String,data:StudyRoleRouting}
fn digest_routes(s:&StudyRoleRouting)->Result<String>{Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(s)?)))}
impl StudyRoleRouting{
    fn empty(id:&str)->Self{Self{project:id.into(),revision:0,choices:vec![],issued:vec![]}}
    fn validate(&self,id:&str)->Result<()>{
        ensure!(self.project==id&&self.choices.len()<=StudyAgentRole::SELECTABLE.len()&&self.issued.len()<=256,"Invalid project role routing");
        let mut ids=BTreeSet::new();let mut roles=BTreeSet::new();
        for b in &self.issued{b.validate()?;ensure!(b.revision==1&&!b.retired&&!b.preferred&&b.role.profile_role().is_some()&&ids.insert(b.id.clone()),"Invalid immutable role binding")}
        for (role,id) in &self.choices{ensure!(role.profile_role().is_some()&&roles.insert(*role as u8),"Duplicate role route");if let Some(id)=id{check_uuid(id)?;}}
        Ok(())
    }
    pub fn bindings(&self,snapshot:&StudySnapshot)->Vec<StudyAgentBinding>{
        snapshot.agent_bindings.iter().chain(&self.issued).cloned().collect()
    }
    pub fn selected<'a>(&'a self,snapshot:&'a StudySnapshot,role:StudyAgentRole)->Option<&'a StudyAgentBinding>{
        match self.choices.iter().find(|(r,_)|*r==role){
            Some((_,id))=>id.as_ref().and_then(|id|self.find(snapshot,id)).filter(|b|b.role==role),
            None=>snapshot.agent_bindings.iter().find(|b|!b.retired&&b.role==role&&b.preferred),
        }
    }
    pub fn find<'a>(&'a self,snapshot:&'a StudySnapshot,id:&str)->Option<&'a StudyAgentBinding>{
        snapshot.agent_bindings.iter().chain(&self.issued).find(|b|b.id==id&&!b.retired)
    }
    fn picked_id<'a>(&'a self,snapshot:&'a StudySnapshot,role:StudyAgentRole)->Option<&'a str>{
        match self.choices.iter().find(|(r,_)|*r==role){
            Some((_,id))=>id.as_deref(),
            None=>self.selected(snapshot,role).map(|b|b.id.as_str())
        }
    }
    pub fn candidates(&self,snapshot:&StudySnapshot,registry:&AgentRegistry)->Vec<RoleCandidate>{
        let mut candidates=candidates_from_bindings(snapshot.agent_bindings.iter().chain(&self.issued),registry);
        // A configured route is exact; a missing/disabled profile never silently substitutes another.
        candidates.retain_mut(|c| {
            match self.choices.iter().find(|(role,_)|*role==c.role) {
                Some((_,Some(id)))=>{c.preferred=&c.binding_id==id;c.preferred}
                Some((_,None))=>{c.preferred=false;snapshot.agent_bindings.iter().any(|b|b.id==c.binding_id)}
                None=>snapshot.agent_bindings.iter().any(|b|b.id==c.binding_id),
            }
        });candidates
    }
    pub fn new_assignment(&self,snapshot:&StudySnapshot,registry:&AgentRegistry,role:StudyAgentRole)->Result<Option<crate::study_scheduler::TaskAgentChoice>>{
        let Some(id)=self.picked_id(snapshot,role)else{return Ok(None)};
        let b=self.find(snapshot,id).filter(|b|b.role==role).context("Configured role binding is no longer available")?;
        let p=registry.profiles.iter().find(|p|p.id==b.profile_id&&role.allows_profile(p)).context("Configured role profile is no longer available")?;
        Ok(Some(crate::study_scheduler::TaskAgentChoice{profile_id:p.id.clone(),profile_revision:p.revision,binding:Some((b.id.clone(),b.revision))}))
    }
}
impl StudyProject{
    pub fn role_routing(&self)->Result<StudyRoleRouting>{
        self.revalidate()?;
        let lock_path=self.root.join(LOCK);
        // Initially a legacy project has neither file. Publishing is always
        // ordered lock first, data second. Once present the lock is never replaced.
        match fs::symlink_metadata(&lock_path){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => match fs::symlink_metadata(self.root.join(FILE)){
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(StudyRoleRouting::empty(self.root.file_name().and_then(|s|s.to_str()).context("Missing project identity")?)),
                Err(e)=>return Err(e.into()),
                Ok(_)=>{} // first publication raced this observation; require its lock
            },
            Err(e)=>return Err(e.into()),
            Ok(_)=>{}
        }
        let (lock,identity)=open_checked_file(&lock_path,false)?;
        take_lock(&lock,true)?;
        ensure!(path_identity(&lock_path,false)?==identity,"Role routing lock changed");
        self.read_role_routing_locked()
    }
    fn read_role_routing_locked(&self)->Result<StudyRoleRouting>{
        self.revalidate()?;let id=self.root.file_name().and_then(|s|s.to_str()).context("Missing project identity")?;
        let path=self.root.join(FILE);
        match fs::symlink_metadata(&path){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(StudyRoleRouting::empty(id)),Err(e)=>return Err(e.into()),Ok(_)=>{}}
        let (f,_)=open_checked_file(&path,false)?;
        let mut bytes=Vec::new();f.take(LIMIT+1).read_to_end(&mut bytes)?;ensure!(bytes.len() as u64<=LIMIT,"Routing state too large");
        let row:Checked=serde_json::from_slice(&bytes)?;
        ensure!(row.schema==1&&row.sha256==digest_routes(&row.data)?,"Damaged role routing");
        row.data.validate(id)?;self.revalidate()?;Ok(row.data)
    }
    pub fn save_role_routing(&self,project:&StudySnapshot,expected:u64,changes:&[(StudyAgentRole,Option<AgentProfile>)],registry_path:&Path)->Result<StudyRoleRouting>{
        ensure!(changes.len()<=StudyAgentRole::SELECTABLE.len(),"Too many role routes");
        let mut profiles=Vec::new();
        for (_,p) in changes{if let Some(p)=p{if !profiles.iter().any(|v:&AgentProfile|v.id==p.id){profiles.push(p.clone());}}}
        let save=||self.with_reviewed_snapshot(project,||{
            let path=self.root.join(LOCK);
            match fs::symlink_metadata(&path){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{if new_lock(&path).is_err(){open_checked_file(&path,true)?;}},Err(e)=>return Err(e.into()),Ok(_)=>{}}
            let (lock,id)=open_checked_file(&path,true)?;take_lock(&lock,false)?;
            ensure!(path_identity(&path,false)?==id,"Routing lock changed");
            let mut state=self.read_role_routing_locked()?;ensure!(state.revision==expected,"Role settings changed; reopen settings");
            let mut changed=BTreeSet::new();
            for (role,profile) in changes{
                ensure!(role.profile_role().is_some()&&changed.insert(*role as u8),"Invalid repeated role route");
                let selected=if let Some(p)=profile{
                    ensure!(role.allows_profile(p),"Profile is disabled or does not support this role");
                    if let Some(b)=project.agent_bindings.iter().chain(&state.issued).find(|b|!b.retired&&b.role==*role&&b.profile_id==p.id){Some(b.id.clone())}
                    else{let id=Uuid::new_v4().to_string();let b=StudyAgentBinding{id:id.clone(),revision:1,role:*role,name:p.name.clone(),profile_id:p.id.clone(),profile_name_hint:p.name.clone(),retired:false,purpose:String::new(),preferred:false};b.validate()?;state.issued.push(b);Some(id)}
                }else{None};
                state.choices.retain(|(r,_)|r!=role);state.choices.push((*role,selected));
            }
            state.revision=state.revision.checked_add(1).context("Routing revision overflow")?;
            state.validate(&project.id)?;let bytes=serde_json::to_vec(&Checked{schema:1,sha256:digest_routes(&state)?,data:state.clone()})?;
            ensure!(bytes.len() as u64<=LIMIT,"Routing state too large");
            let mut temp=tempfile::Builder::new().prefix(".role-pending-").tempfile_in(&self.root)?;
            temp.write_all(&bytes)?;temp.as_file().sync_all()?;let tmp=temp.into_temp_path();
            self.revalidate()?;publish_atomic(&tmp,&self.root.join(FILE),expected!=0)?;sync_directory(&self.root)?;Ok(state)
        });
        let _leases=profiles.iter().map(|profile|litshop_plugins::agent_profiles::ProfileUseLease::shared_at(registry_path,&profile.id)).collect::<Result<Vec<_>>>()?;
        if profiles.is_empty(){save()}else{AgentRegistry::with_reviewed_profiles(registry_path,&profiles,save)}
    }
}
