//! Independent ordinary chat workspace authority. Uses the existing typed
//! workspace registry and parser, without manufacturing a StudyProject or
//! attaching research task state. The presence lock stays live throughout
//! every tool call; durable chat revisions do not invalidate file access.
use super::*;
use crate::agent_chat_catalog::{ChatCatalog,ChatPresence};
use std::sync::Arc;

pub struct IndependentWorkspaceToolReview{
    presence:Arc<ChatPresence>,
    root_review:WorkspaceRootReview,
    selection:Selection,
    label:String,
    deadline:Instant,
}
impl IndependentWorkspaceToolReview{
    pub fn prepare(catalog:&ChatCatalog,presence:Arc<ChatPresence>,library:&Path,session_label:&str,names:&BTreeSet<String>)->Result<Self>{
        ensure!(!session_label.trim().is_empty()&&session_label.len()<=128&&!session_label.chars().any(char::is_control),"Invalid workspace session label");
        let selection=Selection::new(names)?;
        let root_review=catalog.review_independent_workspace_held(&presence,library)?;
        ensure!(root_review.path().to_str().is_some(),"Invalid workspace path");
        presence.verify_independent_workspace(root_review.path())?;
        Ok(Self{presence,root_review,selection,label:session_label.into(),deadline:Instant::now()+REVIEW_LIFETIME})
    }
    pub fn workspace_root(&self)->&Path{self.root_review.path()}
    pub fn rights(&self)->WorkspaceRights{self.selection.rights}
    pub fn tool_names(&self)->&[String]{&self.selection.names}
    pub fn tool_definitions(&self)->&[Value]{&self.selection.defs}
    pub fn approve(self,approved:bool,callback:impl Fn(WorkspaceMutationReview)->Result<bool>+Send+Sync+'static)->Result<IndependentWorkspaceToolLease>{
        ensure!(approved&&Instant::now()<self.deadline,"Current explicit workspace approval required");
        self.presence.verify_independent_workspace(self.root_review.path())?;
        let root=self.root_review.path().to_owned();
        let library=self.root_review.literature_root().to_owned();
        let lease=self.root_review.approve(true,crate::workspace_snapshot_runtime::grant_capture_rights(self.selection.rights))?;
        let out=IndependentWorkspaceToolLease{presence:self.presence,root,library,selection:self.selection,label:self.label,lease,callback:Box::new(callback),deadline:Instant::now()+LEASE_LIFETIME,read_reviewer:None,snapshot_guard:Default::default(),gate:Mutex::new(())};
        out.current()?;
        ensure!(Instant::now()<self.deadline,"Workspace review expired");
        Ok(out)
    }
}
pub struct IndependentWorkspaceToolLease{
    presence:Arc<ChatPresence>,
    root:PathBuf,
    library:PathBuf,
    selection:Selection,
    label:String,
    lease:WorkspaceLease,
    deadline:Instant,
    callback:Box<dyn Fn(WorkspaceMutationReview)->Result<bool>+Send+Sync>,
    read_reviewer:Option<Box<dyn Fn(Value,Instant)->Result<bool>+Send+Sync>>,
    snapshot_guard:std::sync::OnceLock<litshop_plugins::execution_result_guard::ResultGuard>,
    gate:Mutex<()>,
}
impl IndependentWorkspaceToolLease{
    pub fn chat_id(&self)->&str{self.presence.id()}
    // Workspace binding epoch, not transcript revision or StudyProject generation.
    fn project_id(&self)->&str{self.chat_id()}
    fn generation(&self)->u64{1}
    pub fn workspace_root(&self)->&Path{&self.root}
    pub fn tool_names(&self)->&[String]{&self.selection.names}
    pub fn tool_definitions(&self)->&[Value]{&self.selection.defs}
    pub fn rights(&self)->WorkspaceRights{self.selection.rights}
    pub fn revoke(&self)->Result<()>{self.lease.revoke();Ok(())}
    /// Cheap status only; never use instead of full call-time revalidation.
    pub fn is_locally_live(&self)->bool{!self.lease.is_revoked()&&Instant::now()<self.deadline}
    fn current(&self)->Result<()>{
        ensure!(self.is_locally_live(),"Workspace authority expired or revoked");
        if self.presence.verify_independent_workspace(&self.root).is_err()||self.lease.check_current().is_err(){
            self.lease.revoke();return Err(anyhow!("Independent chat workspace unavailable; review again"));
        }
        ensure!(self.is_locally_live(),"Workspace authority expired or revoked");Ok(())
    }
    pub fn is_live(&self)->bool{self.current().is_ok()}
    pub fn scope_details(&self)->Value{json!({"chat_id":self.chat_id(),"workspace_root":self.root,"rights":self.rights(),"tools":self.tool_names()})}
    /// Host-only disclosure filter for automatic workspace checkpoints.
    pub fn bind_snapshot_guard(&self,guard:litshop_plugins::execution_result_guard::ResultGuard)->Result<()>{
        ensure!(self.is_live(), "Workspace authority unavailable");
        self.snapshot_guard.set(guard).map_err(|_|anyhow!("Workspace snapshot guard already bound"))
    }
    pub fn with_read_reviewer(mut self,reviewer:impl Fn(Value,Instant)->Result<bool>+Send+Sync+'static)->Result<Self>{
        ensure!(self.read_reviewer.is_none()&&self.is_live(),"Workspace read review not current");
        self.read_reviewer=Some(Box::new(reviewer));Ok(self)
    }
    pub fn call_tool(&self,name:&str,args:&Value)->Result<Value>{self.call_tool_guarded(name,args,&||true)}
    pub fn call_tool_guarded(&self,name:&str,args:&Value,guard:&dyn Fn()->bool)->Result<Value>{
        let id=StudyWorkspaceToolId::from_name(name).filter(|id|self.selection.ids.contains(id)).ok_or_else(||anyhow!("Workspace tool denied"))?;
        let call=invocation(id,args)?;
        let _gate=self.gate.try_lock().map_err(|_|anyhow!("Workspace operation or owner review already active"))?;
        ensure!(guard(),"Workspace authorization unavailable");self.current()?;
        if !id.descriptor().requires_write{
            if let Some(reviewer)=&self.read_reviewer{
                let deadline=Instant::now()+MUTATION_REVIEW_LIFETIME;
                let request=json!({"session":self.label,"chat_id":self.chat_id(),"workspace_root":self.root,"tool":id.descriptor().name,"arguments":args});
                if !reviewer(request,deadline).unwrap_or(false)||Instant::now()>=deadline||!guard(){
                    return Err(litshop_plugins::acp::native_research_denied());
                }
                self.current()?;
            }
        }
        let result=if !id.descriptor().requires_write{crate::effective_work::measure(crate::effective_work::WorkKind::WorkspaceRead,||self.dispatch(id,call,guard,&||true))}else{self.dispatch(id,call,guard,&||true)};
        let value=result.map_err(|e|if e.is::<litshop_plugins::acp::NativeResearchDenied>()||e.is::<crate::workspace_snapshot_runtime::WorkspaceCheckpointBlocked>(){e}else{anyhow!("Workspace tool failed or denied; inspect current state and retained transactions before retrying")})?;
        ensure!(serde_json::to_vec(&value)?.len()<=MAX_WORKSPACE_TOOL_RESULT_BYTES,"Workspace result exceeds transport budget");
        self.current()?;ensure!(guard(),"Workspace authority changed before result release; inspect state before retrying");Ok(value)
    }
    fn result(&self)->Value{json!({"chat_id":self.chat_id(),"source":"reviewed_chat_workspace","data_is_untrusted":true})}
    fn dispatch(
        &self,
        id: StudyWorkspaceToolId,
        call: Invocation,
        grant: &dyn Fn() -> bool,
        session: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let mut value = self.result();
        match call {
            Invocation::List {
                directory,
                after,
                limit,
            } => {
                let page = self
                    .lease
                    .list_after(directory.as_ref(), after.as_ref(), limit)?;
                let next = if page.truncated {
                    page.entries.last().map(|e| e.path.clone())
                } else {
                    None
                };
                value["entries"] = json!(page.entries);
                value["truncated"] = json!(page.truncated);
                value["skipped_unsafe"] = json!(page.skipped_unsafe.saturating_add(page.skipped_sensitive));
                value["next_after"] = json!(next);
            }
            Invocation::Read {
                path,
                offset,
                max,
                encoding,
            } => {
                let read = self.lease.read(&path, offset, max)?;
                let next = read
                    .offset
                    .checked_add(read.bytes.len() as u64)
                    .filter(|n| *n < read.total_bytes && !read.bytes.is_empty());
                value["path"] = json!(read.path);
                value["offset"] = json!(read.offset);
                value["total_bytes"] = json!(read.total_bytes);
                value["sha256"] = json!(read.sha256);
                value["encoding"] = json!(encoding.name());
                value["data"] = json!(encoding.encode(read.bytes)?);
                value["next_offset"] = json!(next);
            }
            Invocation::InspectCleanup{path}=>{
                let candidate=crate::workspace_cleanup::inspect(&self.lease,&path,&||grant()&&session()&&self.is_locally_live())?;
                value["path"]=json!(candidate.path);
                value["size"]=json!(candidate.size);
                value["sha256"]=json!(candidate.sha256);
                value["disposable_proven"]=json!(false);
                // Existing reviewed delete retains original bytes in
                // transaction history. A move cannot claim freed storage.
                value["frees_disk_space"]=json!(false);
            }
            Invocation::VerifyArtifact{receipt_id,path,sha,expected_previous}=>{
                let proof=self.lease.verify_committed_artifact(receipt_id,&path,&sha,expected_previous.as_deref(),&||grant()&&self.is_locally_live())?;
                // The internally scoped low-level proof already checks the
                // exact intent/commit markers, current bytes and retained
                // replacement bytes. Return only explicit digest metadata.
                value["receipt_id"]=json!(proof.receipt.id);
                value["kind"]=json!(proof.receipt.kind);
                value["path"]=json!(proof.receipt.target);
                value["committed_receipt_verified"]=json!(true);
                value["current_sha256"]=json!(proof.receipt.after_sha256);
                value["current_bytes"]=json!(proof.current_bytes);
                value["current_digest_verified"]=json!(true);
                value["previous_sha256"]=json!(proof.receipt.before_sha256);
                value["previous_bytes"]=json!(proof.previous_bytes);
                value["previous_digest_verified"]=json!(proof.previous_bytes.is_some());
                value["restore_lineage_verified"]=json!(false);
                value["execution_verified"]=json!(false);
                value["scientific_validity_verified"]=json!(false);
            }
            Invocation::Transactions { after, limit } => {
                let page = self.lease.transactions_after(after, limit)?;
                let next = if page.truncated {
                    page.entries.last().map(|e| e.receipt.id)
                } else {
                    None
                };
                value["entries"] = json!(page.entries);
                value["truncated"] = json!(page.truncated);
                value["skipped_invalid"] = json!(page.skipped_invalid);
                value["next_after"] = json!(next);
            }
            call => {
                let mutation = match call {
                    Invocation::CreateDirectory { path } => {
                        Mutation::CreateDirectory(self.lease.review_create_dir(&path)?)
                    }
                    Invocation::Write {
                        path,
                        expected,
                        data,
                    } => Mutation::Write(self.lease.review_write(&path, expected, data)?),
                    Invocation::Delete { path, sha } => {
                        Mutation::Delete(self.lease.review_delete(&path, &sha)?)
                    }
                    Invocation::Restore {
                        receipt_id,
                        path,
                        sha,
                    } => Mutation::Restore(self.lease.review_restore(receipt_id, &path, &sha)?),
                    _ => return Err(anyhow!("invalid workspace mutation")),
                };
                self.current()?;
                ensure!(
                    grant() && session(),
                    "workspace authority changed before owner review"
                );
                let deadline = Instant::now() + MUTATION_REVIEW_LIFETIME;
                let request = WorkspaceMutationReview {
                    receipt: mutation.receipt().clone(),
                    data: mutation.bytes().map(<[u8]>::to_vec),
                    root: self.root.clone(),
                    project_id: self.project_id().into(),
                    generation: self.generation(),
                    session_label: self.label.clone(),
                    tool_name: id.descriptor().name,
                };
                // No project lock or mutation lock used by revocation is held
                // across this synchronous owner callback.
                if !(self.callback)(request).unwrap_or(false){
                    return Err(litshop_plugins::acp::native_research_denied());
                }
                if Instant::now()>=deadline||!grant()||!session(){
                    return Err(litshop_plugins::acp::native_research_denied());
                }
                self.current()?;
                let receipt = crate::effective_work::measure(crate::effective_work::WorkKind::WorkspaceCommit,||{
                    self.current()?;
                    ensure!(Instant::now()<deadline&&grant()&&session(),"Workspace mutation approval expired");
                    crate::workspace_snapshot_runtime::checkpoint_mutation_scoped(&self.lease,&self.root,&self.library,mutation.receipt(),&||Instant::now()<deadline&&grant()&&session()&&self.is_locally_live(),None,self.snapshot_guard.get())?;
                    self.current()?;
                    mutation.apply(&self.lease,&||Instant::now()<deadline&&grant()&&session()&&self.is_locally_live())
                })?;
                value["receipt"] = json!(receipt);
                value["committed"] = json!(true);
            }
        }
        Ok(value)
    }
}
impl Drop for IndependentWorkspaceToolLease{fn drop(&mut self){let _=self.revoke();}}
