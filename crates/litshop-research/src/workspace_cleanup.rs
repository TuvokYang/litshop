//! Read-only temporary file advice. No scan, recursive removal, cache purge,
//! external path, size-based disposal inference or background deletion.
use crate::study_workspace::{RelativePath,WorkspaceLease};
use anyhow::{ensure,Result};
use serde::{Serialize,Deserialize};

pub const MAX_CLEANUP_CANDIDATES:usize=8;
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct CleanupCandidate{
    pub path:String,
    pub size:u64,
    pub sha256:String,
}

pub(crate) fn path(value:&str)->Result<RelativePath>{
    litshop_plugins::validate_workspace_cleanup_path(value)?;
    RelativePath::new(value)
}

/// Verify a single explicitly named ordinary tmp file's byte identity and
/// size under the current reviewed scope. Reading one byte asks the existing
/// handle-relative reader to generate its full bounded SHA; no contents
/// are returned. This is not proof the file is unnecessary or deletable.
pub(crate) fn inspect(lease:&WorkspaceLease,path:&RelativePath,guard:&dyn Fn()->bool)
    ->Result<CleanupCandidate>{
    litshop_plugins::validate_workspace_cleanup_path(path.as_str())?;
    ensure!(guard()&&lease.rights().read,"cleanup observation is not authorized");
    let tmp=lease.temporary_directory_proof()?;
    let read=lease.read(path,0,1)?;
    lease.revalidate_temporary_directory(&tmp)?;
    ensure!(guard(),"cleanup observation revoked");
    Ok(CleanupCandidate{path:read.path,size:read.total_bytes,sha256:read.sha256})
}
