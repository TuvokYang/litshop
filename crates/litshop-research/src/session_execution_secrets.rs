//! Nonpersistent execution credential authority owned by one exact
//! LifecycleLease. The application-wide disclosure registry is weak and
//! redaction-only: no alias, value lookup, persistence or grant crosses it.
use super::*;
use crate::lifecycle_tools::LifecycleBinding;
use litshop_plugins::execution_secret_wire::{Receipt,Request};
use std::sync::{Arc,Mutex,Weak,atomic::{AtomicBool,Ordering}};

// Typical projects may use several providers and service credentials.
// Bound memory by both entry count and original bytes; file values still
// retain their existing per-file limit.
pub(crate) const MAX_SESSION_SECRET_REQUESTS:u8=64;
const LIMIT:usize=32;
const TOTAL_SECRET_BYTES:usize=128*1024;
struct SessionEntry{review_id:String,receipt:Receipt,_value:SecretValue,matcher:SecretMatcher}
struct ScopeState{binding:Option<LifecycleBinding>,entries:Vec<SessionEntry>}
pub(crate) struct SessionSecretScope(Mutex<ScopeState>);
impl SessionSecretScope{
    pub(crate) fn new(binding:LifecycleBinding)->Arc<Self>{
        Arc::new(Self(Mutex::new(ScopeState{binding:Some(binding),entries:Vec::new()})))
    }
    pub(crate) fn clear(&self){
        let mut s=self.0.lock().unwrap_or_else(|p|p.into_inner());s.binding=None;s.entries.clear();
    }
    pub(crate) fn reset(&self,binding:LifecycleBinding)->Result<()>{
        let mut s=self.0.lock().map_err(|_|invalid())?;
        s.entries.clear();s.binding=Some(binding);Ok(())
    }
    pub(crate) fn ticket(self:&Arc<Self>,binding:LifecycleBinding,review_id:String,request:Request,deadline:Instant)->Result<SessionSecretTicket>{
        let id=Uuid::new_v4();
        // Match the same non-secret metadata/loader-variable rules used by
        // the protected owner vault, without opening or modifying that vault.
        let project=Uuid::parse_str(binding.project.as_deref().ok_or_else(invalid)?)?;
        let e=Entry{id,revision:1,name:request.name.clone(),purpose:request.purpose.clone(),variable:request.variable.clone(),projects:vec![project],enabled:true,storage:StorageMode::SessionOnly,locator_hash:None,literature_service:None};
        e.validate()?;
        let s=self.0.lock().map_err(|_|invalid())?;
        ensure!(binding.valid()&&s.binding.as_ref()==Some(&binding)&&s.entries.len()<LIMIT&&Instant::now()<deadline&&
            !s.entries.iter().any(|x|x.receipt.variable==request.variable||x.receipt.name.eq_ignore_ascii_case(&request.name))&&
            !s.entries.iter().any(|x|e.text().iter().any(|t|x.matcher.contains_bytes(t.as_bytes()))),"Session credential request unavailable");
        Ok(SessionSecretTicket(Arc::new(Ticket{scope:Arc::downgrade(self),binding,review_id,request,deadline,id,active:AtomicBool::new(true)})))
    }
    /// Stage recognized values from an explicit immediate owner Send.
    /// No supplemental source, queued draft, provider output or unbound
    /// project text uses this function. Reuse only a value already held
    /// by this exact scope; otherwise create a new local opaque alias.
    pub(crate) fn stage_owner_input(self:&Arc<Self>,binding:&LifecycleBinding,text:&str)->Result<Option<OwnerSecretInput>>{
        let ranges=litshop_plugins::execution_result_guard::potential_credential_spans(text);
        if ranges.is_empty(){return Ok(None)}
        let mut s=self.0.lock().map_err(|_|invalid())?;
        ensure!(s.binding.as_ref()==Some(binding)&&binding.task.is_none(),"Owner input scope changed");
        ensure!(ranges.iter().all(|r|text.get(r.clone()).is_some()),"Invalid owner input token range");
        let mut projected=Zeroizing::new(String::with_capacity(text.len()));let mut pos=0;let mut aliases=0usize;
        let mut total=s.entries.iter().map(|e|e._value.bytes().len()).sum::<usize>();
        let mut new_ids=Vec::new();
        for range in ranges{
            let raw=&text[range.clone()];
            // Ranges are validated UTF-8 boundaries by the host detector.
            let alias=if let Some(existing)=s.entries.iter().find(|e|e._value.bytes()==raw.as_bytes()){
                Some(existing.receipt.alias.clone())
            }else if s.entries.len()<LIMIT&&total.saturating_add(raw.len())<=TOTAL_SECRET_BYTES{
                if let Ok(value)=SecretValue::from_owned(raw.to_owned()){
                    let id=Uuid::new_v4();let compact=id.simple().to_string();
                    let receipt=Receipt{alias:format!("secret:{id}"),name:format!("Owner API input {}",&compact[..8]),purpose:"Owner-supplied API credential".into(),
                        variable:format!("API_INPUT_{}",compact.to_ascii_uppercase()),status:"available".into(),available:true};
                    let matcher=SecretMatcher::new(vec![value.duplicate()]);
                    let entry_id=format!("owner:{id}");
                    new_ids.push(entry_id.clone());
                    let alias=receipt.alias.clone();
                    total+=raw.len();
                    s.entries.push(SessionEntry{review_id:entry_id,receipt,_value:value,matcher});
                    Some(alias)
                }else{None}
            }else{None};
            projected.push_str(&text[pos..range.start]);
            if let Some(alias)=alias{projected.push_str(&alias);aliases+=1;}
            else{projected.push_str("[credential withheld]");}
            pos=range.end;
        }
        if aliases==0{return Ok(None)}
        projected.push_str(&text[pos..]);
        Ok(Some(OwnerSecretInput{scope:Arc::downgrade(self),binding:binding.clone(),new_ids,projected,committed:false}))
    }
}
/// Host-only provisional owner Send projection. Drop after a refused send
/// removes newly staged values; committed values remain bound to this lease.
/// This object has no public credential getter or serializable raw value.
pub struct OwnerSecretInput{scope:Weak<SessionSecretScope>,binding:LifecycleBinding,new_ids:Vec<String>,projected:Zeroizing<String>,committed:bool}
impl OwnerSecretInput{
    pub fn projected(&self)->&str{&self.projected}
    pub fn commit(mut self){self.committed=true;}
}
impl Drop for OwnerSecretInput{
    fn drop(&mut self){
        if self.committed||self.new_ids.is_empty(){return}
        if let Some(scope)=self.scope.upgrade(){
            let mut s=scope.0.lock().unwrap_or_else(|p|p.into_inner());
            if s.binding.as_ref()==Some(&self.binding){
                s.entries.retain(|e|!self.new_ids.contains(&e.review_id));
            }
        }
    }
}
#[derive(Clone,Default)]
pub struct SessionSecretRegistry(Arc<Mutex<Vec<Weak<SessionSecretScope>>>>);
impl SessionSecretRegistry{
    pub fn available(&self)->bool{self.0.try_lock().is_ok_and(|all|all.iter().filter(|w|w.strong_count()>0).count()<128)}
    pub(crate) fn attach(&self,scope:&Arc<SessionSecretScope>)->Result<()>{
        let mut all=self.0.lock().map_err(|_|invalid())?;
        all.retain(|w|w.strong_count()>0);
        ensure!(all.len()<128,"Session credential scope capacity exceeded");
        if !all.iter().any(|w|w.ptr_eq(&Arc::downgrade(scope))){all.push(Arc::downgrade(scope));}
        Ok(())
    }
    fn scopes(&self)->Option<Vec<Arc<SessionSecretScope>>>{
        Some(self.0.lock().ok()?.iter().filter_map(Weak::upgrade).collect())
    }
    /// No stored values or aliases leave this object, even for a same-project
    /// request. Its only global role is denying accidental known-value output.
    pub fn contains_bytes(&self,bytes:&[u8])->bool{
        let Some(scopes)=self.scopes()else{return true};
        scopes.iter().any(|x|x.0.lock().map(|s|s.entries.iter().any(|e|e.matcher.contains_bytes(bytes))).unwrap_or(true))
    }
    pub fn project_text(&self,text:&str)->Option<String>{
        let mut output=text.to_owned();
        for scope in self.scopes()?{
            for item in &scope.0.lock().ok()?.entries{
                output=item.matcher.project_text_for_scope(&output,None)?;
            }
        }
        Some(output)
    }
    pub fn max_pattern_bytes(&self)->usize{
        self.scopes().and_then(|scopes|{
            let mut max=0;
            for scope in scopes{
                let s=scope.0.lock().ok()?;
                max=max.max(s.entries.iter().map(|e|e.matcher.max_pattern_bytes()).max().unwrap_or(0));
            }
            Some(max)
        }).unwrap_or(MAX_SECRET_FILE_BYTES*6)
    }
}
struct Ticket{scope:Weak<SessionSecretScope>,binding:LifecycleBinding,review_id:String,request:Request,deadline:Instant,id:Uuid,active:AtomicBool}
#[derive(Clone)]
pub(crate) struct SessionSecretTicket(Arc<Ticket>);
impl std::fmt::Debug for SessionSecretTicket{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("SessionSecretTicket([private])")}
}
pub struct SessionSecretFile{
    ticket:Weak<Ticket>,
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    file:reviewed_file::BoundFile,
}
impl SessionSecretTicket{
    pub(crate) fn prepare_file(&self,path:&Path)->Result<SessionSecretFile>{
        ensure!(self.0.active.load(Ordering::Acquire)&&Instant::now()<self.0.deadline&&self.0.scope.upgrade().is_some(),"Secret request unavailable");
        #[cfg(any(target_os="linux",target_os="macos",windows))]
        {Ok(SessionSecretFile{ticket:Arc::downgrade(&self.0),file:reviewed_file::BoundFile::prepare(path)?})}
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]
        {let _=path;Err(invalid())}
    }
    pub(crate) fn accept_file(&self,mut review:SessionSecretFile,approved:bool,current:&dyn Fn()->bool)->Result<Receipt>{
        ensure!(approved&&current()&&review.ticket.ptr_eq(&Arc::downgrade(&self.0))&&self.0.active.load(Ordering::Acquire)&&Instant::now()<self.0.deadline,"Secret file review unavailable");
        #[cfg(any(target_os="linux",target_os="macos",windows))]
        {let value=review.file.read_checked()?;self.accept(value,approved,current)}
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]
        {let _=review;Err(invalid())}
    }
    pub(crate) fn accept(&self,value:SecretValue,approved:bool,current:&dyn Fn()->bool)->Result<Receipt>{
        let t=&self.0;
        let scope=t.scope.upgrade().ok_or_else(invalid)?;
        let matcher=SecretMatcher::new(vec![value.duplicate()]);
        ensure!(![&t.request.name,&t.request.purpose,&t.request.variable].iter().any(|v|matcher.contains_bytes(v.as_bytes())),"Secret cannot appear in metadata");
        let mut s=scope.0.lock().map_err(|_|invalid())?;
        ensure!(approved&&current()&&t.active.load(Ordering::Acquire)&&Instant::now()<t.deadline&&s.binding.as_ref()==Some(&t.binding)&&s.entries.len()<LIMIT&&
            s.entries.iter().map(|e|e._value.bytes().len()).sum::<usize>().saturating_add(value.bytes().len())<=TOTAL_SECRET_BYTES&&
            !s.entries.iter().any(|x|x.review_id==t.review_id||x.receipt.variable==t.request.variable||x.receipt.name.eq_ignore_ascii_case(&t.request.name)),"Session credential request unavailable");
        let receipt=Receipt{alias:format!("secret:{}",t.id),name:t.request.name.clone(),purpose:t.request.purpose.clone(),variable:t.request.variable.clone(),status:"available".into(),available:true};
        s.entries.push(SessionEntry{review_id:t.review_id.clone(),receipt:receipt.clone(),_value:value,matcher});
        Ok(receipt)
    }
    /// Seal only an actual stored value belonging to this one live ticket.
    /// Cancellation, stale callback or fake receipt removes a tentative value.
    pub(crate) fn finish(&self,receipt:Option<&Receipt>,current:bool)->bool{
        let t=&self.0;t.active.store(false,Ordering::Release);
        let Some(scope)=t.scope.upgrade()else{return false};
        let mut s=match scope.0.lock(){Ok(s)=>s,Err(p)=>{let mut s=p.into_inner();s.binding=None;s.entries.clear();return false}};
        let accepted=current&&Instant::now()<t.deadline&&s.binding.as_ref()==Some(&t.binding)&&receipt.is_some_and(|r|
            r.validate(&t.request).is_ok()&&s.entries.iter().any(|e|e.review_id==t.review_id&&e.receipt.alias==r.alias&&e.receipt.available&&r.available));
        if !accepted{s.entries.retain(|e|e.review_id!=t.review_id);}
        accepted
    }
}
