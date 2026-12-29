//! Owner-local, immutable artifact snapshot; never a registered Agent tool.
//! All bytes come from the live, explicitly reviewed workspace READ lease.
use crate::study_workspace::{RelativePath, WorkspaceRead, MutationReceipt, MutationKind};
use anyhow::{ensure,Result};
use litshop_plugins::acp::{WorkspaceArtifactKind,WorkspaceArtifactReceipt};
use sha2::{Digest,Sha256};

pub const MAX_ARTIFACT_BYTES:usize=64*1024;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArtifactSnapshot {
    receipt:WorkspaceArtifactReceipt,
    bytes:Vec<u8>,
    previous:Option<Vec<u8>>,
}
impl ArtifactSnapshot {
    pub(crate) fn checked(receipt:WorkspaceArtifactReceipt,read:WorkspaceRead)->Result<Self>{
        let path=RelativePath::new(receipt.path.clone())?;
        ensure!(read.path==path.as_str()&&read.offset==0&&read.total_bytes==read.bytes.len() as u64&&
            read.bytes.len()<=MAX_ARTIFACT_BYTES,"artifact is not a complete bounded workspace snapshot");
        ensure!(read.sha256==receipt.sha256&&format!("{:x}",Sha256::digest(&read.bytes))==receipt.sha256,
            "artifact revision changed; open current verified receipt");
        Ok(Self{receipt,bytes:read.bytes,previous:None})
    }
    pub(crate) fn checked_committed(receipt:WorkspaceArtifactReceipt,durable:MutationReceipt,read:WorkspaceRead,previous:Option<Vec<u8>>)->Result<Self>{
        let kind=match durable.kind{MutationKind::Create=>WorkspaceArtifactKind::Create,MutationKind::Replace=>WorkspaceArtifactKind::Replace,
            MutationKind::Restore=>WorkspaceArtifactKind::Restore,_=>anyhow::bail!("invalid artifact transaction")};
        ensure!(durable.id.to_string()==receipt.receipt_id&&durable.project_id.to_string()==receipt.project_id&&durable.target==receipt.path&&
            durable.after_sha256.as_deref()==Some(receipt.sha256.as_str())&&durable.before_sha256==receipt.before_sha256&&kind==receipt.kind,
            "artifact receipt does not match durable transaction");
        if let Some(bytes)=&previous{
            ensure!(kind==WorkspaceArtifactKind::Replace&&bytes.len()<=MAX_ARTIFACT_BYTES&&durable.before_sha256.as_deref()==Some(format!("{:x}",Sha256::digest(bytes)).as_str()),
                "artifact retained bytes do not match exact prior digest");
        }
        let mut snapshot=Self::checked(receipt,read)?;snapshot.previous=previous;Ok(snapshot)
    }
    pub fn previous_bytes(&self)->Option<&[u8]>{self.previous.as_deref()}
    pub fn receipt(&self)->&WorkspaceArtifactReceipt{&self.receipt}
    pub fn bytes(&self)->&[u8]{&self.bytes}
    pub fn text(&self)->Option<&str>{std::str::from_utf8(&self.bytes).ok()}
    pub fn file_name(&self)->&str{self.receipt.path.rsplit('/').next().unwrap_or(&self.receipt.path)}
    /// An M/U annotation describes an actually committed workspace mutation,
    /// not a claim about Git index state or a guess from the file name.
    pub fn change_mark(&self)->Option<&'static str>{
        match self.receipt.kind {
            WorkspaceArtifactKind::Create=>Some("U"),
            WorkspaceArtifactKind::Replace if self.receipt.before_sha256.as_deref()!=Some(self.receipt.sha256.as_str())=>Some("M"),
            _=>None,
        }
    }
    pub fn previous_matches(&self,previous:&Self)->bool{
        self.receipt.project_id==previous.receipt.project_id&&self.receipt.generation==previous.receipt.generation&&
            self.receipt.path==previous.receipt.path&&self.receipt.before_sha256.as_ref()==Some(&previous.receipt.sha256)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn snapshot(bytes:&[u8],before:Option<String>,kind:WorkspaceArtifactKind)->Result<ArtifactSnapshot>{
        let sha=format!("{:x}",Sha256::digest(bytes));
        ArtifactSnapshot::checked(WorkspaceArtifactReceipt{
            project_id:"project".into(),generation:1,receipt_id:"receipt".into(),path:"src/view.svg".into(),
            sha256:sha.clone(),before_sha256:before,kind,
        },WorkspaceRead{path:"src/view.svg".into(),offset:0,total_bytes:bytes.len() as u64,sha256:sha,bytes:bytes.to_vec()})
    }
    #[test]
    fn artifact_exact_current_and_prior_receipt(){
        let a=snapshot(b"abc",None,WorkspaceArtifactKind::Create).unwrap();
        let b=snapshot(b"def",Some(a.receipt.sha256.clone()),WorkspaceArtifactKind::Replace).unwrap();
        assert_eq!(a.file_name(),"view.svg");assert_eq!(a.change_mark(),Some("U"));
        assert_eq!(b.change_mark(),Some("M"));assert!(b.previous_matches(&a));
        let wrong=snapshot(b"not abc",None,WorkspaceArtifactKind::Create).unwrap();
        assert!(!b.previous_matches(&wrong));
        let mut invalid=b.receipt.clone();invalid.path="../outside".into();
        assert!(ArtifactSnapshot::checked(invalid,WorkspaceRead{path:"../outside".into(),offset:0,total_bytes:3,bytes:b"def".to_vec(),sha256:b.receipt.sha256.clone()}).is_err());
        assert!(ArtifactSnapshot::checked(b.receipt.clone(),WorkspaceRead{path:b.receipt.path.clone(),offset:0,total_bytes:4,bytes:b"def".to_vec(),sha256:b.receipt.sha256.clone()}).is_err());
        assert!(ArtifactSnapshot::checked(b.receipt.clone(),WorkspaceRead{path:b.receipt.path.clone(),offset:0,total_bytes:3,bytes:b"bad".to_vec(),sha256:b.receipt.sha256.clone()}).is_err());
    }
}
