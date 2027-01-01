//! Native owner read projection only. No generic configuration path, model
//! tool, write permission, startup or active prompt reassembly is introduced.
use crate::{roots::RootBinding,*};
use litshop_plugins::execution_result_guard::ResultGuard;
use anyhow::{ensure,Result};
pub(crate) fn unavailable()->RpcError{RpcError::new(-32172,"Native owner Rules read unavailable")}
pub(crate) fn stale()->RpcError{RpcError::new(-32173,"Owner Rules scope or revision changed; reopen")}
pub(crate) fn invalid()->RpcError{RpcError::new(-32602,"Invalid exact owner Rules scope")}
pub(crate) fn scope_level(s:&NativeOwnerRuleScope)->std::result::Result<NativeOwnerRuleLevel,RpcError>{
    use NativeOwnerRuleLevel as L;
    let id=crate::native_independent_agent::uuid;
    if !id(&s.owner_session){return Err(invalid())}
    let level=L::try_from(s.level).map_err(|_|invalid())?;
    let project=s.project_id.as_deref().is_some_and(id)&&s.project_generation.is_some_and(|v|v>0);
    let none_project=s.project_id.is_none()&&s.project_generation.is_none();
    let task=s.task_id.as_deref().is_some_and(id)&&s.task_revision.is_some_and(|v|v>0);
    let none_task=s.task_id.is_none()&&s.task_revision.is_none();
    if match level{L::Global=>none_project&&none_task,L::Research=>project&&none_task,L::Task=>project&&task,_=>false}{Ok(level)}else{Err(invalid())}
}
pub(crate) fn verify_rules_store(root:&RootBinding)->Result<()>{
    root.verify()?;
    for leaf in ["study-owner-rules.sqlite3","study-owner-rules.sqlite3-journal","study-owner-rules.sqlite3-wal","study-owner-rules.sqlite3-shm"]{
        root.verify_optional_plain_file(leaf)?;
    }
    Ok(())
}
pub(crate) fn checked_view(scope:NativeOwnerRuleScope,revision:u64,rules:&[String],guard:&ResultGuard)->Result<NativeOwnerRulesView>{
    ensure!(rules.len()<=8&&(revision>0||rules.is_empty()),"Invalid rule row bound");
    for rule in rules{
        ensure!(!rule.trim().is_empty()&&rule.len()<=1024&&!rule.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')),"Invalid rule text");
        guard.check_bytes(rule.as_bytes())?;
    }
    Ok(NativeOwnerRulesView{scope:Some(scope),saved_revision:revision,rules:rules.to_vec()})
}
