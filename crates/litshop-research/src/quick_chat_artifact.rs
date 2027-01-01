//! Explicit owner-local seal of an actual owner-selected Quick Assistant
//! workspace member. A receipt does not claim a model authored it. No model tool,
//! public RPC, research-task receipt, absolute source path or execution grant.
//! The source is supplied only by the exact reaped private-root host. The
//! durable copy is an immutable bounded BLOB outside the transient workspace,
//! in the existing device-local chat SQLite database.
use super::*;
use crate::{
    quick_assistant_lifecycle::{QuickAssistantHost,QuickAssistantPhase,QuickArtifactCandidate},
    study_workspace::RelativePath,
};
use litshop_plugins::execution_result_guard::ResultGuard;
use rusqlite::OptionalExtension;
use sha2::{Digest,Sha256};

pub const MAX_QUICK_ARTIFACT_BYTES:usize=16*1024*1024;
pub const MAX_QUICK_ARTIFACTS:usize=64;
pub const MAX_QUICK_ARTIFACT_TOTAL_BYTES:u64=64*1024*1024;
const MAX_RELATIVE_BYTES:usize=1024;
const MAX_SOURCE_IDENTITY_BYTES:usize=512;

pub(super) fn ensure_schema(db:&Connection)->Result<()>{
    db.execute_batch("CREATE TABLE IF NOT EXISTS quick_artifact(
        id TEXT PRIMARY KEY NOT NULL,
        chat_id TEXT NOT NULL REFERENCES quick_chat_origin(id),
        archive_revision INTEGER NOT NULL CHECK(archive_revision>0),
        lease_id TEXT NOT NULL,
        epoch TEXT,
        relative_path TEXT NOT NULL CHECK(length(relative_path)>0),
        byte_count INTEGER NOT NULL CHECK(byte_count>=0 AND byte_count<=16777216),
        sha256 TEXT NOT NULL CHECK(length(sha256)=64),
        source_identity TEXT NOT NULL CHECK(length(source_identity)>0),
        payload BLOB NOT NULL CHECK(length(payload)=byte_count),
        UNIQUE(chat_id,relative_path)
    );")?;
    Ok(())
}
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn valid_identity(identity:&str)->bool{
    !identity.is_empty()&&identity.len()<=MAX_SOURCE_IDENTITY_BYTES&&!identity.chars().any(char::is_control)
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct QuickArtifactHeader{
    id:String,chat_id:String,archive_revision:u64,relative_path:String,byte_count:u64,sha256:String,
}
impl QuickArtifactHeader{
    pub fn id(&self)->&str{&self.id}
    pub fn chat_id(&self)->&str{&self.chat_id}
    pub fn archive_revision(&self)->u64{self.archive_revision}
    /// Owner-visible relative path only. Never a provider/absolute locator.
    pub fn relative_path(&self)->&str{&self.relative_path}
    pub fn byte_count(&self)->u64{self.byte_count}
    pub fn sha256(&self)->&str{&self.sha256}
    fn validate(&self)->Result<()>{
        uuid(&self.id)?;uuid(&self.chat_id)?;
        let relative=RelativePath::new(self.relative_path.clone())?;
        ensure!(relative.as_str()==self.relative_path&&self.relative_path.len()<=MAX_RELATIVE_BYTES
            &&self.archive_revision>0&&self.byte_count<=MAX_QUICK_ARTIFACT_BYTES as u64
            &&self.sha256.len()==64&&self.sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),
            "Invalid quick artifact metadata");Ok(())
    }
}
#[derive(Clone,Eq,PartialEq)]
struct Binding{
    header:QuickArtifactHeader,lease_id:Uuid,epoch:Option<String>,identity:String,
}
impl Binding{
    fn exact_candidate(&self,candidate:&QuickArtifactCandidate)->bool{
        candidate.identity==self.identity
            &&candidate.bytes.len() as u64==self.header.byte_count
            &&sha(&candidate.bytes)==self.header.sha256
    }
    fn admit_source(&self,host:&QuickAssistantHost,archive:&QuickChatArchiveWitness)->Result<()>{
        let state=host.state();
        ensure!(matches!(state.phase,QuickAssistantPhase::ArchivePending|QuickAssistantPhase::CleanupPending)
            &&host.owned_worker_count()==0&&host.has_temporary_root()&&!host.cleanup_uncertain()&&host.archive_catalog_matches(archive)
            &&state.lease_id==self.lease_id&&state.chat_id.to_string()==self.header.chat_id
            &&state.epoch==self.epoch&&state.archive_revision.is_none_or(|r|r==self.header.archive_revision)
            &&archive.chat_id()==self.header.chat_id&&archive.session_epoch()==self.epoch.as_deref()
            &&archive.revision()==self.header.archive_revision,"Quick artifact source, archive or actor changed");
        let base=host.temporary_workspace().and_then(|p|p.parent()).and_then(|p|p.parent()).context("Quick temporary root unavailable")?;
        // Real canonical catalog binding must not be under the temporary
        // base even for a host-provided test/config path. Otherwise cleanup
        // could destroy the very copy used to authorize it.
        ensure!(!archive.catalog_path().starts_with(base),"Quick artifact archive must be outside transient storage");
        self.header.validate()?;ensure!(valid_identity(&self.identity),"Quick artifact source identity unavailable");Ok(())
    }
}
/// Private move-only owner review; the native UI may display exact relative
/// path, size and SHA, then consume the review in approve. No bytes or root
/// path are exposed to a model, and no persistence happens at preparation.
pub struct QuickArtifactReview{binding:Binding}
impl QuickArtifactReview{
    pub fn header(&self)->&QuickArtifactHeader{&self.binding.header}
}
/// Durable immutable artifact copy receipt, not authority to unlink. Cleanup
/// must independently recheck the actual held source file (including its
/// physical identity) and the archive receipt at its deletion boundary.
pub struct QuickArtifactSeal{catalog:PathBuf,catalog_binding:QuickCatalogBinding,binding:Binding}
impl QuickArtifactSeal{
    pub fn header(&self)->&QuickArtifactHeader{&self.binding.header}
    pub(crate) fn source_identity(&self)->&str{&self.binding.identity}
    pub(crate) fn matches_source_candidate(&self,candidate:&QuickArtifactCandidate)->bool{
        self.binding.exact_candidate(candidate)
    }
    pub fn verify(&self,db:&ChatCatalog,archive:&QuickChatArchiveWitness)->Result<()>{
        ensure!(db.path==self.catalog&&archive.chat_id()==self.binding.header.chat_id
            &&archive.revision()==self.binding.header.archive_revision&&archive.session_epoch()==self.binding.epoch.as_deref(),
            "Quick artifact receipt belongs to another archive");
        db.verify_quick_binding(&self.catalog_binding)?;
        let tx=db.db.unchecked_transaction()?;
        archive.verify_connection(&tx,&self.catalog_binding)?;
        let (binding,payload)=read_exact(&tx,self.binding.header.id())?.context("Missing durable quick artifact")?;
        ensure!(binding==self.binding&&payload.len() as u64==self.binding.header.byte_count
            &&sha(&payload)==self.binding.header.sha256,"Durable quick artifact copy changed");
        tx.commit()?;db.verify_quick_binding(&self.catalog_binding)
    }
    /// Host-side verified comparison for a cleanup implementation. Separate
    /// fd-relative quarantine/unlink still must recheck identity/content
    /// under its own pinned open handle; this is not an atomic deletion.
    pub fn verify_source(&self,host:&QuickAssistantHost,archive:&QuickChatArchiveWitness,db:&ChatCatalog)->Result<()>{
        self.binding.admit_source(host,archive)?;self.verify(db,archive)?;
        let path=RelativePath::new(self.binding.header.relative_path.clone())?;
        let actual=host.read_artifact_candidate(&path,MAX_QUICK_ARTIFACT_BYTES)?;
        ensure!(self.binding.exact_candidate(&actual),"Quick artifact original changed after seal");Ok(())
    }
}
fn decode_header(row:&rusqlite::Row<'_>)->rusqlite::Result<QuickArtifactHeader>{
    Ok(QuickArtifactHeader{id:row.get(0)?,chat_id:row.get(1)?,archive_revision:row.get(2)?,
        relative_path:row.get(3)?,byte_count:row.get(4)?,sha256:row.get(5)?})
}
fn read_exact(db:&Connection,id:&str)->Result<Option<(Binding,Vec<u8>)>>{
    let raw=db.query_row("SELECT id,chat_id,archive_revision,relative_path,byte_count,sha256,lease_id,epoch,source_identity,payload
        FROM quick_artifact WHERE id=? AND byte_count BETWEEN 0 AND 16777216 AND length(payload)=byte_count",
        [id],|r|Ok((decode_header(r)?,r.get::<_,String>(6)?,r.get::<_,Option<String>>(7)?,r.get::<_,String>(8)?,r.get::<_,Vec<u8>>(9)?))).optional()?;
    raw.map(|(header,lease,epoch,identity,payload)|{
        header.validate()?;
        let lease_id=Uuid::parse_str(&lease)?;ensure!(lease_id.to_string()==lease&&lease_id.get_version_num()==4,"Invalid quick artifact lease");
        if let Some(epoch)=epoch.as_ref(){uuid(epoch)?;}
        ensure!(valid_identity(&identity)&&payload.len() as u64==header.byte_count&&sha(&payload)==header.sha256,
            "Invalid durable quick artifact bytes");
        Ok((Binding{header,lease_id,epoch,identity},payload))
    }).transpose()
}
fn finalized_header(db:&Connection,chat:&str,revision:u64)->Result<ChatHeader>{
    let header=ChatCatalog::read_header(db,chat)?.context("Quick conversation unavailable")?;
    ensure!(header.project.is_none()&&header.readonly&&header.revision==revision,"Quick archive changed");
    let final_:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM quick_chat_origin WHERE id=? AND final_outcome IS NOT NULL)",[chat],|r|r.get(0))?;
    ensure!(final_,"Quick archive is not finalized");Ok(header)
}
impl ChatCatalog{
    /// Host-only read metadata from the actual finalized conversation. The
    /// hard count cap means no pages or unbounded scans are necessary.
    pub fn list_quick_artifacts(&self,chat:&str,expected_revision:u64)->Result<Vec<QuickArtifactHeader>>{
        let catalog_binding=self.quick_catalog_binding()?;
        let tx=self.db.unchecked_transaction()?;
        finalized_header(&tx,chat,expected_revision)?;
        let rows={
            let mut q=tx.prepare("SELECT id,chat_id,archive_revision,relative_path,byte_count,sha256
                FROM quick_artifact WHERE chat_id=? ORDER BY relative_path,id LIMIT 65")?;
            let rows=q.query_map([chat],decode_header)?.collect::<rusqlite::Result<Vec<_>>>()?;rows
        };
        ensure!(rows.len()<=MAX_QUICK_ARTIFACTS&&rows.iter().all(|h|h.archive_revision==expected_revision),"Quick artifact index changed");
        for h in &rows{h.validate()?;}
        tx.commit()?;self.verify_quick_binding(&catalog_binding)?;Ok(rows)
    }
    /// Exact bounded owner read for a selected sealed artifact, independent
    /// of the original temporary directory's lifetime. No model attachment
    /// or export is inferred from this receipt.
    pub fn read_quick_artifact(&self,header:&QuickArtifactHeader)->Result<Vec<u8>>{
        header.validate()?;let catalog_binding=self.quick_catalog_binding()?;let tx=self.db.unchecked_transaction()?;
        finalized_header(&tx,header.chat_id(),header.archive_revision())?;
        let (binding,payload)=read_exact(&tx,header.id())?.context("Selected quick artifact unavailable")?;
        ensure!(&binding.header==header,"Selected quick artifact changed");
        tx.commit()?;self.verify_quick_binding(&catalog_binding)?;Ok(payload)
    }
}
impl QuickAssistantHost{
    /// Native owner chooses one actual relative file after the sole worker
    /// is reaped. The root port opens it via verified held fd/no links, not
    /// a path supplied by ACP or a generic UI token. The archive must
    /// already be finalized and durable; a text-only actor has no source.
    pub fn prepare_artifact_seal(&self,archive:&QuickChatArchiveWitness,path:&RelativePath,guard:&ResultGuard)->Result<QuickArtifactReview>{
        let state=self.state();
        ensure!(matches!(state.phase,QuickAssistantPhase::ArchivePending|QuickAssistantPhase::CleanupPending)
            &&state.chat_id.to_string()==archive.chat_id()&&state.epoch.as_deref()==archive.session_epoch()
            &&state.archive_revision.is_none_or(|r|r==archive.revision())&&self.owned_worker_count()==0
            &&self.has_temporary_root()&&!self.cleanup_uncertain()&&self.archive_catalog_matches(archive)&&path.as_str().len()<=MAX_RELATIVE_BYTES,
            "Quick artifact requires the exact reaped temporary owner");
        let base=self.temporary_workspace().and_then(|p|p.parent()).and_then(|p|p.parent()).context("Quick temporary root unavailable")?;
        ensure!(!archive.catalog_path().starts_with(base),"Quick artifact archive must be outside transient storage");
        archive.verify_persisted()?;
        guard.check_bytes(path.as_str().as_bytes())?;
        let candidate=self.read_artifact_candidate(path,MAX_QUICK_ARTIFACT_BYTES)?;
        ensure!(candidate.bytes.len()<=MAX_QUICK_ARTIFACT_BYTES&&valid_identity(&candidate.identity),"Quick artifact read exceeds bound or lost source proof");
        guard.check_bytes(&candidate.bytes)?;
        let binding=Binding{header:QuickArtifactHeader{id:ChatCatalog::new_id(),chat_id:archive.chat_id().into(),archive_revision:archive.revision(),
            relative_path:path.as_str().into(),byte_count:candidate.bytes.len() as u64,sha256:sha(&candidate.bytes)},
            lease_id:state.lease_id,epoch:state.epoch.clone(),identity:candidate.identity};
        binding.admit_source(self,archive)?;
        Ok(QuickArtifactReview{binding})
    }
    /// One explicitly approved exact review becomes a durable copy, never
    /// an overwrite or cleanup. Bad or changed input leaves the original
    /// untouched. If commit/readback fails, preserve the temporary file and
    /// inspect the persisted index; do not automatically retry.
    pub fn approve_artifact_seal(&self,db:&mut ChatCatalog,archive:&QuickChatArchiveWitness,review:QuickArtifactReview,approved:bool,guard:&ResultGuard)->Result<QuickArtifactSeal>{
        ensure!(approved&&db.writable,"Quick artifact requires explicit owner approval");
        let binding=review.binding;binding.admit_source(self,archive)?;
        let path=RelativePath::new(binding.header.relative_path.clone())?;
        let candidate=self.read_artifact_candidate(&path,MAX_QUICK_ARTIFACT_BYTES)?;
        ensure!(binding.exact_candidate(&candidate),"Quick artifact changed since owner review");
        guard.check_bytes(path.as_str().as_bytes())?;guard.check_bytes(&candidate.bytes)?;
        let catalog_binding=db.quick_catalog_binding()?;
        ensure!(catalog_binding.same(archive.catalog_binding()),"Quick artifact belongs to another physical archive");
        let tx=db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        archive.verify_connection(&tx,&catalog_binding)?;
        let (count,bytes):(usize,u64)=tx.query_row("SELECT count(*),coalesce(sum(byte_count),0) FROM quick_artifact WHERE chat_id=?",
            [binding.header.chat_id()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(count<MAX_QUICK_ARTIFACTS&&bytes.checked_add(binding.header.byte_count).is_some_and(|n|n<=MAX_QUICK_ARTIFACT_TOTAL_BYTES),
            "Quick artifact archive reached its bounded capacity");
        tx.execute("INSERT INTO quick_artifact(id,chat_id,archive_revision,lease_id,epoch,relative_path,byte_count,sha256,source_identity,payload)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![binding.header.id,binding.header.chat_id,binding.header.archive_revision,
            binding.lease_id.to_string(),binding.epoch,binding.header.relative_path,binding.header.byte_count,binding.header.sha256,binding.identity,candidate.bytes])?;
        // Reprove actual source again at publication boundary; even a
        // same-content replacement must fail its retained inode evidence.
        binding.admit_source(self,archive)?;
        let current=self.read_artifact_candidate(&path,MAX_QUICK_ARTIFACT_BYTES)?;
        ensure!(binding.exact_candidate(&current)&&current.bytes==candidate.bytes,"Quick artifact source changed before commit");
        guard.check_bytes(path.as_str().as_bytes())?;guard.check_bytes(&current.bytes)?;
        tx.commit()?;db.verify_quick_binding(&catalog_binding)?;
        let receipt=QuickArtifactSeal{catalog:db.path.clone(),catalog_binding,binding};
        // Verify independently through the current named catalog, not just
        // the original SQLite handle (which could still address a moved file).
        receipt.verify(&ChatCatalog::open_readonly(&db.path)?,archive)?;Ok(receipt)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    /// Explicit acceptance lane: actual native archive writer and physical
    /// sealed artifact, real application daemon and real TypeScript host.
    /// Never falls back to a synthetic peer or silently skips a missing tool.
    #[cfg(target_os="linux")]
    #[test]
    #[ignore = "requires reviewed test daemon, Node and bundled actual host smoke script"]
    fn cross_language_quick_assistant_history_reads_real_sealed_archive()->Result<()>{
        use crate::quick_assistant_lifecycle::QuickAssistantReview;
        use std::{fs,process::Command};
        let daemon=PathBuf::from(std::env::var_os("LITSHOP_QUICK_HISTORY_SMOKE_DAEMON").context("Set exact built litshopd for actual smoke")?).canonicalize()?;
        let node=PathBuf::from(std::env::var_os("LITSHOP_QUICK_HISTORY_SMOKE_NODE").context("Set exact Node executable for actual smoke")?).canonicalize()?;
        let script=PathBuf::from(std::env::var_os("LITSHOP_QUICK_HISTORY_SMOKE_BUNDLE").context("Set exact bundled actual host script")?).canonicalize()?;
        ensure!(daemon.is_file()&&daemon.file_name().and_then(|n|n.to_str())==Some("litshopd")&&node.is_file()&&script.is_file(),"Missing actual smoke tools");
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;
        let library=root.join("library");drop(litshop_core::Library::open(&library)?);
        let config=root.join("config/litshop");let research=root.join("research");fs::create_dir_all(&config)?;fs::create_dir(&research)?;
        let mut db=ChatCatalog::open(&config.join("research-chats.sqlite3"))?;let guard=ResultGuard::default();
        // Real durable text history from the existing reviewed archive writer.
        let chat=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();let mut writer=QuickChatWriter::create(&mut db,&chat,"History fixture",&guard)?;
        writer.bind_actor(&mut db,&epoch)?;writer.append_admitted_user(&mut db,&epoch,1,"Actual stored question",&guard)?;
        writer.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,"Actual stored answer",&guard)?;writer.finish(&mut db,QuickChatOutcome::Closed)?.verify(&db)?;
        let legacy=ChatCatalog::new_id();db.import_legacy(&legacy,&ChatBody{title:"Legacy not quick".into(),..Default::default()})?;
        // Actual reviewed temporary owner produces one known fixture file and
        // seals it after real lifecycle reap; no executed program or provider.
        let chat=Uuid::new_v4();let mut host=QuickAssistantReview::prepare_at(chat,&config.join("quick-assistant-transient"),&library,&research)?.approve(true)?;
        let workspace=host.temporary_workspace().context("Missing private fixture workspace")?.to_owned();let payload=b"actual sealed fixture";
        fs::write(workspace.join("tmp/result.txt"),payload)?;
        let archive=QuickChatWriter::create(&mut db,&chat.to_string(),"Sealed artifact fixture",&guard)?.finish(&mut db,QuickChatOutcome::Closed)?;
        host.bind_archive_catalog(&db)?;host.request_stop()?;ensure!(host.poll_reap()?,"Fixture owner not reaped");host.finalize_archive(&archive)?;
        let path=RelativePath::new("tmp/result.txt")?;let review=host.prepare_artifact_seal(&archive,&path,&guard)?;
        let seal=host.approve_artifact_seal(&mut db,&archive,review,true,&guard)?;seal.verify(&db,&archive)?;
        assert_eq!(db.read_quick_artifact(seal.header())?,payload);
        host.retire_sealed_artifact(&db,&archive,&seal,true)?;assert!(host.cleanup(&archive)?);assert!(!workspace.exists());drop(host);drop(db);
        // The independently built JS imports the actual production client and
        // bridge. All arguments identify only this ephemeral owner fixture.
        let status=Command::new(&node).arg(&script).arg(&daemon).arg(&library).arg(&config).status()?;
        ensure!(status.success(),"Actual cross-language Quick Assistant archive smoke failed");Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    fn actual_reaped_quick_root_seals_selected_bytes_and_preserves_unknown_or_changed_files()->Result<()>{
        use crate::quick_assistant_lifecycle::QuickAssistantReview;
        use std::{fs,os::unix::fs::symlink};
        let temp=tempfile::tempdir()?;
        let device=temp.path().join("device");let library=temp.path().join("library");let research=temp.path().join("research");
        for dir in [&device,&library,&research]{fs::create_dir(dir)?;}
        let base=device.join("quick-assistant-transient");let chat=Uuid::new_v4();
        let mut host=QuickAssistantReview::prepare_at(chat,&base,&library,&research)?.approve(true)?;
        let workspace=host.temporary_workspace().context("Missing actual private workspace")?.to_owned();
        // Explicit owner-controlled fixture producer. No ACP tool, OS
        // execution or model file capability is invented here.
        let original=b"actual selected output";
        let selected=workspace.join("tmp/result.txt");fs::write(&selected,original)?;
        fs::write(library.join("canary"),b"private library")?;
        let outside=workspace.join("tmp/outside-link");symlink(library.join("canary"),&outside)?;
        fs::hard_link(&selected,workspace.join("tmp/hardlink"))?;
        let oversized=workspace.join("tmp/oversized");fs::File::create(&oversized)?.set_len(MAX_QUICK_ARTIFACT_BYTES as u64+1)?;
        let guard=ResultGuard::default();let mut db=ChatCatalog::open(&device.join("quick.sqlite3"))?;
        let writer=QuickChatWriter::create(&mut db,&chat.to_string(),"Quick output fixture",&guard)?;
        let archive=writer.finish(&mut db,QuickChatOutcome::Closed)?;
        let path=RelativePath::new("tmp/result.txt")?;
        assert!(host.prepare_artifact_seal(&archive,&path,&guard).is_err(),"No file seal before actual lifecycle reap");
        host.bind_archive_catalog(&db)?;
        host.request_stop()?;assert!(host.poll_reap()?);host.finalize_archive(&archive)?;
        // Even an otherwise valid archive with exactly the same chat and
        // epoch is not a persistence target inside the transient tree.
        let mut inside=ChatCatalog::open(&workspace.join("tmp/inside.sqlite3"))?;
        let inside_archive=QuickChatWriter::create(&mut inside,&chat.to_string(),"Inside fixture",&guard)?
            .finish(&mut inside,QuickChatOutcome::Closed)?;
        assert!(host.prepare_artifact_seal(&inside_archive,&path,&guard).is_err());drop(inside);
        // Also deny a foreign *persistent* catalog with an otherwise valid
        // finalized same-chat/revision/epoch witness outside the temp root.
        let mut foreign=ChatCatalog::open(&device.join("foreign.sqlite3"))?;
        let foreign_archive=QuickChatWriter::create(&mut foreign,&chat.to_string(),"Foreign fixture",&guard)?
            .finish(&mut foreign,QuickChatOutcome::Closed)?;
        assert!(host.prepare_artifact_seal(&foreign_archive,&path,&guard).is_err());
        assert!(foreign.list_quick_artifacts(foreign_archive.chat_id(),foreign_archive.revision())?.is_empty());
        assert!(host.prepare_artifact_seal(&archive,&RelativePath::new("tmp/outside-link")?,&guard).is_err());
        assert!(host.prepare_artifact_seal(&archive,&RelativePath::new("tmp/hardlink")?,&guard).is_err());
        assert!(host.prepare_artifact_seal(&archive,&RelativePath::new("tmp/oversized")?,&guard).is_err());
        fs::remove_file(workspace.join("tmp/hardlink"))?; // explicit fixture-owner action only
        let review=host.prepare_artifact_seal(&archive,&path,&guard)?;
        assert_eq!(review.header().byte_count(),original.len() as u64);
        assert_eq!(review.header().sha256(),sha(original));
        assert!(host.approve_artifact_seal(&mut db,&archive,review,false,&guard).is_err());
        assert!(db.list_quick_artifacts(archive.chat_id(),archive.revision())?.is_empty());
        let stale=host.prepare_artifact_seal(&archive,&path,&guard)?;
        // Same bytes, different physical inode: exact review must still
        // fail. Create sibling first so inode recycling cannot mask this.
        let replacement=workspace.join("tmp/replacement");fs::write(&replacement,original)?;
        fs::rename(&replacement,&selected)?;
        assert!(host.approve_artifact_seal(&mut db,&archive,stale,true,&guard).is_err());
        assert!(db.list_quick_artifacts(archive.chat_id(),archive.revision())?.is_empty());
        let review=host.prepare_artifact_seal(&archive,&path,&guard)?;
        let seal=host.approve_artifact_seal(&mut db,&archive,review,true,&guard)?;
        seal.verify(&db,&archive)?;seal.verify_source(&host,&archive,&db)?;
        assert_eq!(db.list_quick_artifacts(archive.chat_id(),archive.revision())?,vec![seal.header().clone()]);
        assert_eq!(db.read_quick_artifact(seal.header())?,original);
        let duplicate=host.prepare_artifact_seal(&archive,&path,&guard)?;
        assert!(host.approve_artifact_seal(&mut db,&archive,duplicate,true,&guard).is_err(),"No overwrite/replay");
        assert!(!host.cleanup(&archive)?,"Unknown files never disappear on cleanup");
        assert_eq!(fs::read(&selected)?,original);
        fs::write(&selected,b"changed after sealing")?;
        assert!(seal.verify_source(&host,&archive,&db).is_err());
        assert_eq!(db.read_quick_artifact(seal.header())?,original);
        let db_path=device.join("quick.sqlite3");drop(db);
        let read_only=ChatCatalog::open_readonly(&db_path)?;
        seal.verify(&read_only,&archive)?;
        assert_eq!(read_only.read_quick_artifact(seal.header())?,original);
        assert_eq!(fs::read(library.join("canary"))?,b"private library");
        assert!(outside.exists()&&oversized.exists()&&selected.exists());
        Ok(())
    }
    #[test]fn text_only_quick_actor_has_no_artifact_source()->Result<()>{
        let temp=tempfile::tempdir()?;let mut db=ChatCatalog::open(&temp.path().join("quick.sqlite3"))?;
        let id=Uuid::new_v4();let guard=ResultGuard::default();
        let writer=QuickChatWriter::create(&mut db,&id.to_string(),"Quick conversation",&guard)?;
        let mut host=QuickAssistantHost::text_only(id,true)?;
        host.bind_archive_catalog(&db)?;
        host.request_stop()?;assert!(host.poll_reap()?);
        let archived=writer.finish(&mut db,QuickChatOutcome::Closed)?;
        assert!(host.prepare_artifact_seal(&archived,&RelativePath::new("result.txt")?,&guard).is_err());
        assert!(db.list_quick_artifacts(archived.chat_id(),archived.revision())?.is_empty());
        Ok(())
    }
}
