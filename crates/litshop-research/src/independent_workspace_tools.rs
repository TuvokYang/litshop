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
        let lease=self.root_review.approve(true,self.selection.rights)?;
        let out=IndependentWorkspaceToolLease{presence:self.presence,root,selection:self.selection,label:self.label,lease,callback:Box::new(callback),deadline:Instant::now()+LEASE_LIFETIME,read_reviewer:None,gate:Mutex::new(())};
        out.current()?;
        ensure!(Instant::now()<self.deadline,"Workspace review expired");
        Ok(out)
    }
}
pub struct IndependentWorkspaceToolLease{
    presence:Arc<ChatPresence>,
    root:PathBuf,
    selection:Selection,
    label:String,
    lease:WorkspaceLease,
    deadline:Instant,
    callback:Box<dyn Fn(WorkspaceMutationReview)->Result<bool>+Send+Sync>,
    read_reviewer:Option<Box<dyn Fn(Value,Instant)->Result<bool>+Send+Sync>>,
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
        let value=result.map_err(|e|if e.is::<litshop_plugins::acp::NativeResearchDenied>(){e}else{anyhow!("Workspace tool failed or denied; inspect current state and retained transactions before retrying")})?;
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
        let backend = workspace_operations(&self.lease);
        if let Some(mutation) = dispatch_operation(
            &backend, call, &mut value,
            &||grant() && session() && self.is_locally_live(),
            &||grant() && self.is_locally_live(),
        )? {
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
                self.current()?;
                mutation.apply(&||Instant::now()<deadline&&grant()&&session()&&self.is_locally_live())
            })?;
            value["receipt"] = json!(receipt);
            value["committed"] = json!(true);
        }
        Ok(value)
    }
}
impl Drop for IndependentWorkspaceToolLease{fn drop(&mut self){let _=self.revoke();}}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::agent_chat_catalog::ChatBody;
    use litshop_plugins::acp::NativeResearchDenied;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn digest(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }

    #[test]
    fn independent_workspace_backend_preserves_exact_review_and_commit_fences() -> Result<()> {
        let temp = tempfile::tempdir_in(std::env::current_dir()?)?;
        let library = temp.path().join("library");
        fs::create_dir(&library)?;
        let mut catalog = ChatCatalog::open(&temp.path().join("catalog.db"))?;
        let id = ChatCatalog::new_id();
        catalog.create_independent_at(
            &id, &ChatBody::default(), &temp.path().join("chats"), &library,
        )?;
        let root = catalog.independent_workspace(&id)?;
        let presence = Arc::new(catalog.hold(&id)?);
        fs::write(root.join("source.txt"), b"first")?;
        let args = |path: &str, expected: &str, data: &str| {
            json!({"path":path,"expected_sha256":expected,"encoding":"utf8","data":data})
        };
        // An exact read-only selection does not even run the mutation callback.
        let readonly = BTreeSet::from(["read_workspace_file".to_string()]);
        let read = IndependentWorkspaceToolReview::prepare(
            &catalog, presence.clone(), &library, "Read", &readonly,
        )?.approve(true, |_| panic!("unselected tool reached owner review"))?;
        assert_eq!(
            read.call_tool("read_workspace_file", &json!({"path":"source.txt","encoding":"utf8"}))?["data"],
            "first"
        );
        assert!(read.call_tool(
            "write_workspace_file", &args("source.txt", &digest(b"first"), "not allowed"),
        ).is_err());
        assert_eq!(fs::read(root.join("source.txt"))?, b"first");
        drop(read);

        let names = study_workspace_tool_registry().iter().map(|d| d.name.to_string()).collect();
        let seen = Arc::new(Mutex::new(Vec::<MutationReceipt>::new()));
        let reviewed = seen.clone();
        let live = Arc::new(AtomicBool::new(true));
        let callback_live = live.clone();
        let callback_id = id.clone();
        let callback_root = root.clone();
        let lease = IndependentWorkspaceToolReview::prepare(
            &catalog, presence.clone(), &library, "Chat", &names,
        )?.approve(true, move |request| {
            assert_eq!(request.project_id(), callback_id);
            assert_eq!(request.generation(), 1);
            assert_eq!(request.workspace_root(), callback_root.as_path());
            let receipt = request.receipt();
            reviewed.lock().unwrap().push(receipt.clone());
            match receipt.target.as_str() {
                "deny.txt" => Ok(false),
                "cancel.txt" => {
                    callback_live.store(false, Ordering::SeqCst);
                    Ok(true)
                }
                "source.txt" if request.tool_name() == "write_workspace_file" => {
                    assert_eq!(request.data(), Some(b"second".as_slice()));
                    assert_eq!(receipt.before_sha256.as_deref(), Some(digest(b"first").as_str()));
                    Ok(true)
                }
                _ => Ok(true),
            }
        })?;

        let denied = lease.call_tool("write_workspace_file", &args("deny.txt", "missing", "denied")).unwrap_err();
        assert!(denied.is::<NativeResearchDenied>());
        assert!(!root.join("deny.txt").exists());
        let cancelled = lease.call_tool_guarded(
            "write_workspace_file", &args("cancel.txt", "missing", "cancelled"),
            &||live.load(Ordering::SeqCst),
        ).unwrap_err();
        assert!(cancelled.is::<NativeResearchDenied>());
        assert!(!root.join("cancel.txt").exists());
        live.store(true, Ordering::SeqCst);
        let replaced = lease.call_tool("write_workspace_file", &args("source.txt", &digest(b"first"), "second"))?;
        assert_eq!(replaced["source"], "reviewed_chat_workspace");
        assert_eq!(replaced["chat_id"], id);
        assert!(replaced.get("project_id").is_none());
        assert_eq!(replaced["committed"], true);
        assert_eq!(replaced["receipt"]["after_sha256"], digest(b"second"));
        let proof = lease.call_tool("verify_workspace_artifact", &json!({
            "receipt_id":replaced["receipt"]["id"],"path":"source.txt",
            "expected_sha256":digest(b"second"),"expected_previous_sha256":digest(b"first")
        }))?;
        assert_eq!(proof["current_digest_verified"], true);
        assert_eq!(proof["previous_digest_verified"], true);
        assert_eq!(proof["execution_verified"], false);
        let dir = lease.call_tool("create_workspace_directory", &json!({"path":"data"}))?;
        assert_eq!(dir["committed"], true);
        let deleted = lease.call_tool("delete_workspace_file", &json!({
            "path":"source.txt","expected_sha256":digest(b"second")
        }))?;
        assert!(!root.join("source.txt").exists());
        let restored = lease.call_tool("restore_workspace_file", &json!({
            "receipt_id":deleted["receipt"]["id"],"path":"data/restored.txt",
            "expected_sha256":digest(b"second")
        }))?;
        assert_eq!(restored["receipt"]["restore_of"], deleted["receipt"]["id"]);
        assert_eq!(fs::read(root.join("data/restored.txt"))?, b"second");
        let tx = lease.call_tool("list_workspace_transactions", &json!({}))?;
        assert_eq!(tx["entries"].as_array().unwrap().len(), 4);
        assert_eq!(seen.lock().unwrap().len(), 6);
        lease.revoke()?;
        assert!(lease.call_tool("list_workspace", &json!({})).is_err());
        Ok(())
    }
}
