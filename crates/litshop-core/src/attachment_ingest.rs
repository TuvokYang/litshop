//! Explicit, bounded immutable attachment ingestion with stable operation ID.
//! Preparation reads authority; no file/journal write before native approval.
use super::*;
pub const MAX_DIRECT_ATTACHMENT_BYTES:usize=1024*1024;
/// Maximum bytes accepted by the native reviewed, streaming staged-upload path.
pub const MAX_STAGED_ATTACHMENT_BYTES:u64=512*1024*1024;
const PLAN_DIR:&str="attachment-ingest";
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct AttachmentIngestPlan {
    pub operation_id:String,pub unit_id:String,pub expected_revision:u64,pub expected_manifest_sha256:String,
    pub attachment_id:String,pub file_name:String,pub size:u64,pub sha256:String,pub target_manifest_sha256:String,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct AttachmentIngestResult{pub operation_id:String,pub unit_id:String,pub attachment_id:String,pub committed_revision:u64,pub already_committed:bool,pub index_ready:bool}
fn dh(b:&[u8])->String{hex::encode(Sha256::digest(b))}
fn validate_op(op:&str)->Result<Uuid>{let u=Uuid::parse_str(op)?;ensure!(u.to_string()==op,"noncanonical attachment operation ID");Ok(u)}
fn aid(op:&str,id:&str)->Result<String>{
    validate_id(id)?;let mut h=Sha256::new();h.update(b"lit-attachment-ingest-v1\0");h.update(validate_op(op)?.as_bytes());h.update(Uuid::parse_str(id)?.as_bytes());
    let mut b=[0u8;16];b.copy_from_slice(&h.finalize()[..16]);b[6]=(b[6]&15)|128;b[8]=(b[8]&63)|128;Ok(Uuid::from_bytes(b).to_string())
}
fn valid_name(s:&str)->Result<()> {
    ensure!(!s.trim().is_empty()&&s.len()<=255&&!s.contains('/')&&!s.contains('\\')&&!s.contains(':')&&s!="."&&s!=".."&&!s.chars().any(char::is_control),"invalid attachment name");Ok(())
}
/// Canonical media type of an immutable original, derived locally from its name.
pub fn original_attachment_media_type(name:&str)->Result<String>{
    valid_name(name)?;
    Ok(mime_guess::from_path(name).first_or_octet_stream().to_string())
}
fn valid_digest(sha:&str)->bool{sha.len()==64&&sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn fresh_history(unit:&Path,id:&str)->Result<u64>{
    checked_dir(unit)?;if unit_pack::is_packed(unit){unit_pack::verify_fresh(unit)?;}else{verify_directory(unit)?;}
    ensure!(read_header(unit)?.id==id,"attachment unit mismatch");Ok(*revisions(unit)?.last().context("missing attachment history")?)
}
fn raw_manifest(unit:&Path,id:&str,rev:u64)->Result<(UnitManifest,String)>{
    let raw=read_unit_bytes(unit,&revision_path(rev),MAX_JSON_BYTES)?;let m:UnitManifest=serde_json::from_slice(&raw)?;
    validate_manifest(&m)?;ensure!(m.id==id&&m.revision==rev,"attachment manifest identity differs");Ok((m,dh(&raw)))
}
fn next_manifest(mut prior:UnitManifest,op:&str,name:&str,size:u64,sha:&str)->Result<(UnitManifest,Attachment)>{
    valid_name(name)?;ensure!(!is_sealed_research_result(&prior),"Archived research result is immutable");ensure!(!prior.deleted&&size>0&&size<=MAX_STAGED_ATTACHMENT_BYTES&&valid_digest(sha),"invalid attachment proposal");
    let id=aid(op,&prior.id)?;ensure!(!prior.attachments.iter().any(|a|a.id==id),"attachment operation conflicts with history");
    let a=Attachment{id:id.clone(),file_name:name.into(),relative_path:format!("attachments/{id}-v1{}",safe_extension(Path::new(name))),sha256:sha.into(),size,version:1,media_type:original_attachment_media_type(name)?,resources:vec![]};
    prior.attachments.push(a.clone());prior.parent_revision=Some(prior.revision);prior.revision=prior.revision.checked_add(1).context("revision overflow")?;validate_manifest(&prior)?;Ok((prior,a))
}
fn verify_original(unit:&Path,a:&Attachment)->Result<()> {
    let path=checked_file(unit,&a.relative_path)?;let md=fs::symlink_metadata(&path)?;reject_reparse(&md)?;ensure!(md.len()==a.size,"attachment size differs");
    let token=index::stat_identity_metadata(&path,&md,false)?;let mut f=File::open(&path)?;ensure!(index::stat_identity_metadata(&path,&f.metadata()?,false)?==token,"attachment replaced");
    verify_expected_stream(&mut f,a.size,&a.sha256,io::sink())?;
    ensure!(index::stat_identity_metadata(&path,&f.metadata()?,false)?==token&&checked_file(unit,&a.relative_path)?==path&&index::stat_identity(&path,false)?==token,"attachment source changed");Ok(())
}
/// Copy and hash a bounded stream, stopping before unreviewed bytes can be published.
fn verify_expected_stream(mut input:impl Read,size:u64,hash:&str,mut output:impl Write)->Result<()>{
    ensure!(size>0&&size<=MAX_STAGED_ATTACHMENT_BYTES&&valid_digest(hash),"invalid reviewed attachment digest or size");
    let mut sha=Sha256::new();let mut remaining=size;let mut buf=vec![0u8;1024*1024];
    while remaining>0{
        let limit=remaining.min(buf.len() as u64) as usize;
        let n=input.read(&mut buf[..limit])?;
        ensure!(n>0,"attachment stream is truncated");
        sha.update(&buf[..n]);output.write_all(&buf[..n])?;
        remaining-=n as u64;
    }
    ensure!(input.read(&mut buf[..1])?==0,"attachment stream exceeds reviewed size");
    ensure!(hex::encode(sha.finalize())==hash,"attachment stream SHA-256 differs");
    Ok(())
}
/// Stage an exact reviewed stream and publish only after hash/size verification;
/// wrong or incomplete input cannot poison the immutable operation's target.
fn attachment_temp_name(a:&Attachment)->String{format!(".staging-attachment-{}",a.id)}
fn remove_approved_temp(parent:&Path,a:&Attachment,prior_receipt:bool)->Result<()>{
    let temp=parent.join(attachment_temp_name(a));
    match fs::symlink_metadata(&temp){
        Ok(m)=>{
            ensure!(prior_receipt,"unproven attachment staging file");
            reject_reparse(&m)?;
            ensure!(m.is_file()&&m.len()<=a.size,"unexpected attachment staging file");
            #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.nlink()==1,"linked attachment staging file");}
            fs::remove_file(&temp)?;sync_dir(parent)?;
        },
        Err(e)if e.kind()==io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
    }
    Ok(())
}
fn store_verified_original(unit:&Path,a:&Attachment,input:impl Read,prior_receipt:bool)->Result<()>{
    let(parent,target)=durable_resource_parent(unit,&a.relative_path)?;
    require_resource_absent(&target)?;
    // Stable operation-specific temporary name avoids leaking another
    // potentially large copy on every interrupted retry. Only an existing
    // *matching* durable native approval receipt permits its removal.
    remove_approved_temp(&parent,a,prior_receipt)?;
    let temp=parent.join(attachment_temp_name(a));
    let mut created=false;
    let result=(||->Result<()>{
        let mut f=create_new(&temp)?;created=true;
        verify_expected_stream(input,a.size,&a.sha256,&mut f)?;
        f.sync_all()?;drop(f);
        durability_checkpoint("attachment_ingest_stream_verified")?;
        checked_dir(&parent)?;require_resource_absent(&target)?;
        fs::rename(&temp,&target)?;created=false;sync_dir(&parent)?;
        durability_checkpoint("resource_file_parent_synced")?;
        Ok(())
    })();
    if result.is_err()&&created{let _=fs::remove_file(&temp);}
    result
}
fn present(path:&Path)->Result<bool>{match fs::symlink_metadata(path){Ok(_)=>Ok(true),Err(e)if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())}}
fn plan_file(root:&Path,p:&AttachmentIngestPlan,create:bool)->Result<Option<PathBuf>>{
    validate_op(&p.operation_id)?;
    let dir=root.join(PLAN_DIR);if !present(&dir)?{if !create{return Ok(None)}fs::create_dir(&dir)?;sync_dir(root)?;}
    checked_dir(&dir)?;
    let name=format!("{}.json",p.operation_id);let path=dir.join(&name);
    if present(&path)?{
        let f=File::open(checked_file(&dir,&name)?)?;let mut data=Vec::new();f.take(16*1024+1).read_to_end(&mut data)?;
        ensure!(data.len()<=16*1024,"attachment plan exceeds bound");
        ensure!(serde_json::from_slice::<AttachmentIngestPlan>(&data)?==*p,"attachment operation ID conflicts with approved plan");
        return Ok(Some(path))
    }
    if !create{return Ok(None)}
    let temp=dir.join(format!(".plan-{}.tmp",Uuid::new_v4()));
    let result=(||->Result<()>{write_json_new(&temp,p)?;ensure!(!present(&path)?,"attachment plan appeared");fs::rename(&temp,&path)?;sync_dir(&dir)})();
    if result.is_err(){let _=fs::remove_file(&temp);}result?;Ok(Some(path))
}
fn prepare_digest(root:&Path,unit:&Path,op:&str,id:&str,expected_revision:u64,expected_manifest_sha:Option<&str>,file_name:&str,size:u64,full:&str)->Result<AttachmentIngestPlan>{
    validate_id(id)?;validate_op(op)?;
    let head=fresh_history(unit,id)?;ensure!(head>=expected_revision,"attachment revision missing");
    let(prior,sha)=raw_manifest(unit,id,expected_revision)?;
    if let Some(expected)=expected_manifest_sha{ensure!(sha==expected,"attachment manifest stale");}
    let(next,a)=next_manifest(prior,op,file_name,size,full)?;
    let p=AttachmentIngestPlan{operation_id:op.into(),unit_id:id.into(),expected_revision,expected_manifest_sha256:sha,attachment_id:a.id.clone(),file_name:file_name.into(),size:a.size,sha256:full.into(),target_manifest_sha256:dh(&unit_pack::serialize_manifest(&next)?)};
    let previous=plan_file(root,&p,false)?;
    if head>expected_revision{
        // Replay is only available for the same previously approved operation
        // and its exact historic target; no inference from matching content alone.
        ensure!(previous.is_some(),"no approved operation receipt for historical replay");
        ensure!(raw_manifest(unit,id,next.revision)?.1==p.target_manifest_sha256,"attachment historical target differs");verify_original(unit,&a)?;
    }
    Ok(p)
}
fn prepare(root:&Path,unit:&Path,op:&str,id:&str,expected_revision:u64,expected_manifest_sha:Option<&str>,file_name:&str,bytes:&[u8])->Result<AttachmentIngestPlan>{
    ensure!(!bytes.is_empty()&&bytes.len()<=MAX_DIRECT_ATTACHMENT_BYTES,"attachment byte cap");
    prepare_digest(root,unit,op,id,expected_revision,expected_manifest_sha,file_name,bytes.len() as u64,&dh(bytes))
}
impl LibraryReader{
    /// Trusted StagedUpload service preview, taking verified expected size/digest
    /// instead of allocating the entire upload. Native approval remains necessary.
    pub fn prepare_staged_attachment_ingest_exact(&self,op:&str,id:&str,expected_revision:u64,file_name:&str,size:u64,sha:&str,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<AttachmentIngestPlan>{
        validate_id(id)?;ensure!(approved.is_none_or(|ids|ids.contains(id)),"attachment item not approved");
        let latest=self.load(id)?;self.load_many_exact(&[(id.to_owned(),latest.revision)],approved,keys)?;
        ensure!(!latest.deleted,"attachment item not live");
        prepare_digest(&self.root,&self.root.join("units").join(id),op,id,expected_revision,None,file_name,size,sha)
    }
    /// Trusted service preview. The client must not supply a local path or
    /// raw manifest hash. Check current live authorized membership first,
    /// then the exact historical plan only for a proved idempotent retry.
    pub fn prepare_attachment_ingest_exact(&self,op:&str,id:&str,expected_revision:u64,file_name:&str,bytes:&[u8],approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<AttachmentIngestPlan>{
        validate_id(id)?;ensure!(approved.is_none_or(|ids|ids.contains(id)),"attachment item not approved");
        let latest=self.load(id)?;self.load_many_exact(&[(id.to_owned(),latest.revision)],approved,keys)?;
        ensure!(!latest.deleted,"attachment item not live");
        prepare(&self.root,&self.root.join("units").join(id),op,id,expected_revision,None,file_name,bytes)
    }
}
impl Library{
    pub fn prepare_attachment_ingest(&self,op:&str,id:&str,expected_revision:u64,expected_manifest_sha:&str,file_name:&str,bytes:&[u8])->Result<AttachmentIngestPlan>{
        prepare(&self.root,&self.unit_path(id)?,op,id,expected_revision,Some(expected_manifest_sha),file_name,bytes)
    }
    /// Native-only after explicit approval. The first durable record binds
    /// this operation ID to exact semantics before publishing resource bytes.
    /// Replaying identical approved input after a crash never appends twice.
    pub fn commit_attachment_ingest(&mut self,p:&AttachmentIngestPlan,bytes:&[u8])->Result<AttachmentIngestResult>{
        ensure!(bytes.len()<=MAX_DIRECT_ATTACHMENT_BYTES&&bytes.len() as u64==p.size&&dh(bytes)==p.sha256,"attachment bytes differ from approved plan");
        self.commit_staged_attachment_ingest(p,bytes)
    }
    /// Native-only staged original. Stream is bounded and verified against the
    /// approved SHA before its immutable target is renamed. Never adopt a
    /// different orphan or publish an incomplete/poisoned resource.
    pub fn commit_staged_attachment_ingest(&mut self,p:&AttachmentIngestPlan,input:impl Read)->Result<AttachmentIngestResult>{
        validate_id(&p.unit_id)?;
        ensure!(p.size>0&&p.size<=MAX_STAGED_ATTACHMENT_BYTES&&valid_digest(&p.sha256),"attachment stream cap/digest");
        let unit=self.unit_path(&p.unit_id)?;
        let head=fresh_history(&unit,&p.unit_id)?;ensure!(head>=p.expected_revision,"attachment history missing");
        let(prior,sha)=raw_manifest(&unit,&p.unit_id,p.expected_revision)?;ensure!(sha==p.expected_manifest_sha256,"attachment ancestor differs");
        let(next,a)=next_manifest(prior,&p.operation_id,&p.file_name,p.size,&p.sha256)?;
        ensure!(a.id==p.attachment_id&&dh(&unit_pack::serialize_manifest(&next)?)==p.target_manifest_sha256,"attachment plan differs");
        let already_committed;let index_ready;
        if head>=next.revision{
            ensure!(plan_file(&self.root,p,false)?.is_some(),"missing approved operation receipt");
            ensure!(raw_manifest(&unit,&p.unit_id,next.revision)?.1==p.target_manifest_sha256,"attachment commit conflicts with current history");
            verify_original(&unit,&a)?;
            verify_expected_stream(input,p.size,&p.sha256,io::sink())?;
            already_committed=true;
            index_ready=self.refresh_index().is_ok()&&index::verify_retried_metadata_projection(&self.db,&self.root,&p.unit_id).is_ok();
        }else{
            ensure!(head==p.expected_revision,"attachment revision stale");
            let prior_receipt=plan_file(&self.root,p,false)?.is_some();
            ensure!(prior_receipt||!present(&unit.join("attachments").join(attachment_temp_name(&a)))?,"unproven attachment staging file");
            plan_file(&self.root,p,true)?;
            self.begin_mutation()?;durability_checkpoint("attachment_ingest_intent")?;
            let path=unit.join(&a.relative_path);
            match fs::symlink_metadata(&path){
                Ok(_)=>{verify_original(&unit,&a)?;verify_expected_stream(input,p.size,&p.sha256,io::sink())?;let(parent,_)=durable_resource_parent(&unit,&a.relative_path)?;remove_approved_temp(&parent,&a,prior_receipt)?;sync_dir(&parent)?;},
                Err(e)if e.kind()==io::ErrorKind::NotFound=>store_verified_original(&unit,&a,input,prior_receipt)?,
                Err(e)=>return Err(e.into()),
            }
            durability_checkpoint("attachment_ingest_original")?;
            ensure!(fresh_history(&unit,&p.unit_id)?==p.expected_revision&&raw_manifest(&unit,&p.unit_id,p.expected_revision)?.1==p.expected_manifest_sha256,"attachment head changed under writer");
            publish_revision(&unit,&next)?;durability_checkpoint("attachment_ingest_manifest")?;
            already_committed=false;
            index_ready=self.project(&next).is_ok()&&index::verify_retried_metadata_projection(&self.db,&self.root,&p.unit_id).is_ok();
        }
        Ok(AttachmentIngestResult{operation_id:p.operation_id.clone(),unit_id:p.unit_id.clone(),attachment_id:p.attachment_id.clone(),committed_revision:next.revision,already_committed,index_ready})
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test]
    fn approved_bytes_exact_replay_and_stale_refusal()->Result<()> {
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let mut lib=Library::open(&root)?;let id=lib.create("attachment ingest")?;
        let op=Uuid::new_v4().to_string();let unit=lib.unit_path(&id)?;let(_,sha)=raw_manifest(&unit,&id,1)?;let bytes=b"actual immutable source text";
        let p=lib.prepare_attachment_ingest(&op,&id,1,&sha,"paper.txt",bytes)?;
        assert_eq!(lib.load(&id)?.revision,1);assert!(lib.load(&id)?.attachments.is_empty());assert!(!root.join(PLAN_DIR).exists());
        assert!(lib.commit_attachment_ingest(&p,b"other").is_err());assert!(lib.load(&id)?.attachments.is_empty());
        let first=lib.commit_attachment_ingest(&p,bytes)?;assert!(!first.already_committed);assert!(first.index_ready);assert_eq!(first.committed_revision,2);
        let m=lib.load(&id)?;assert_eq!(m.attachments.len(),1);assert_eq!(fs::read(unit.join(&m.attachments[0].relative_path))?,bytes);
        let repeat=lib.commit_attachment_ingest(&p,bytes)?;assert!(repeat.already_committed);assert_eq!(lib.load(&id)?.revision,2);
        let reader=LibraryReader::open(&root)?;assert_eq!(reader.prepare_attachment_ingest_exact(&op,&id,1,"paper.txt",bytes,None,None)?,p);
        assert!(reader.prepare_attachment_ingest_exact(&op,&id,1,"different.txt",bytes,None,None).is_err());
        lib.add_note(&id,"later note retained")?;assert!(lib.commit_attachment_ingest(&p,bytes)?.already_committed);assert_eq!(lib.load(&id)?.revision,3);
        let(_,sha3)=raw_manifest(&unit,&id,3)?;let stale=lib.prepare_attachment_ingest(&Uuid::new_v4().to_string(),&id,3,&sha3,"stale.txt",bytes)?;
        lib.delete(&id)?;assert!(lib.commit_attachment_ingest(&stale,bytes).is_err());assert_eq!(lib.load(&id)?.revision,4);
        assert!(reader.prepare_attachment_ingest_exact(&op,&id,1,"paper.txt",bytes,None,None).is_err());
        assert!(lib.commit_attachment_ingest(&p,bytes)?.already_committed);lib.verify_unit(&id)?;lib.verify_index()?;Ok(())
    }
    #[test]
    fn staged_stream_exact_digest_before_publish_and_retry()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let mut lib=Library::open(&root)?;
        let id=lib.create("large staged original")?;let unit=lib.unit_path(&id)?;
        let bytes:Vec<u8>=(0..(MAX_DIRECT_ATTACHMENT_BYTES+137)).map(|i|(i%251) as u8).collect();
        let op=Uuid::new_v4().to_string();let reader=LibraryReader::open(&root)?;
        let sha=dh(&bytes);
        let p=reader.prepare_staged_attachment_ingest_exact(&op,&id,1,"large.bin",bytes.len() as u64,&sha,None,None)?;
        assert!(lib.load(&id)?.attachments.is_empty());assert!(!root.join(PLAN_DIR).exists());
        assert!(reader.prepare_staged_attachment_ingest_exact(&op,&id,1,"large.bin",MAX_STAGED_ATTACHMENT_BYTES+1,&sha,None,None).is_err());
        assert!(reader.prepare_staged_attachment_ingest_exact(&op,&id,1,"large.bin",bytes.len() as u64,&sha,Some(&BTreeSet::new()),None).is_err());
        assert!(lib.commit_attachment_ingest(&p,&bytes).is_err());
        let relative=format!("attachments/{}-v1.bin",p.attachment_id);
        assert!(lib.commit_staged_attachment_ingest(&p,&bytes[..bytes.len()-1]).is_err());
        assert!(!unit.join(&relative).exists());assert_eq!(lib.load(&id)?.revision,1);
        let mut bad=bytes.clone();bad[0]^=1;
        assert!(lib.commit_staged_attachment_ingest(&p,bad.as_slice()).is_err());
        assert!(!unit.join(&relative).exists());assert_eq!(lib.load(&id)?.revision,1);
        let mut over=bytes.clone();over.push(0);
        assert!(lib.commit_staged_attachment_ingest(&p,over.as_slice()).is_err());
        assert!(!unit.join(&relative).exists());
        let result=lib.commit_staged_attachment_ingest(&p,bytes.as_slice())?;
        assert!(result.index_ready&&!result.already_committed);
        assert_eq!(fs::read(unit.join(&relative))?,bytes);
        assert!(lib.commit_staged_attachment_ingest(&p,bad.as_slice()).is_err());
        assert!(lib.commit_staged_attachment_ingest(&p,bytes.as_slice())?.already_committed);
        assert_eq!(lib.load(&id)?.revision,2);
        let m=lib.load(&id)?;lib.verify_unit(&id)?;lib.verify_index()?;
        let output=td.path().join("large.lit");lib.export_lit(&id,&output)?;
        let mut copy=Library::open(td.path().join("copy"))?;
        assert_eq!(copy.import_lit(&output)?,id);assert_eq!(copy.load(&id)?,m);
        assert_eq!(fs::read(copy.unit_path(&id)?.join(relative))?,bytes);
        copy.verify_unit(&id)?;copy.verify_index()?;Ok(())
    }
    #[test]
    fn attachment_ingest_crash_child()->Result<()> {
        let Ok(root)=std::env::var("LIT_TEST_ATTACHMENT_INGEST_ROOT")else{return Ok(())};
        let p:AttachmentIngestPlan=serde_json::from_str(&std::env::var("LIT_TEST_ATTACHMENT_INGEST_PLAN")?)?;
        let mut lib=Library::open(root)?;lib.commit_attachment_ingest(&p,b"durable bytes")?;bail!("checkpoint not reached")
    }
    #[test]
    fn real_process_kill_attachment_ingest_replay()->Result<()> {
        use std::{process::{Command,Stdio},time::{Instant,Duration}};
        let td=tempfile::tempdir()?;
        for(phase,published)in[("attachment_ingest_intent",false),("attachment_ingest_stream_verified",false),("resource_file_parent_synced",false),("attachment_ingest_original",false),("pack_meta_synced",false),("pack_head_synced",true),("attachment_ingest_manifest",true)]{
            let root=td.path().join(phase);let mut lib=Library::open(&root)?;let id=lib.create("fault fixture")?;let unit=lib.unit_path(&id)?;
            let(_,sha)=raw_manifest(&unit,&id,1)?;let p=lib.prepare_attachment_ingest(&Uuid::new_v4().to_string(),&id,1,&sha,"fixture.txt",b"durable bytes")?;drop(lib);
            let ready=td.path().join(format!("ready-{phase}"));let mut child=Command::new(std::env::current_exe()?).args(["--exact","attachment_ingest::tests::attachment_ingest_crash_child","--nocapture"])
                .env("LIT_TEST_ATTACHMENT_INGEST_ROOT",&root).env("LIT_TEST_ATTACHMENT_INGEST_PLAN",serde_json::to_string(&p)?)
                .env("LIT_TEST_RESOURCE_DURABILITY_POINT",phase).env("LIT_TEST_RESOURCE_DURABILITY_READY",&ready).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let begin=Instant::now();while !ready.exists(){if let Some(s)=child.try_wait()?{bail!("child exited before checkpoint {phase}: {s}");}if begin.elapsed()>Duration::from_secs(30){let _=child.kill();let _=child.wait();bail!("checkpoint timeout {phase}");}std::thread::sleep(Duration::from_millis(10));}
            child.kill()?;child.wait()?;
            let mut lib=Library::open(&root)?;assert_eq!(lib.load(&id)?.revision,if published{2}else{1});
            let temp=unit.join("attachments").join(format!(".staging-attachment-{}",p.attachment_id));
            if phase=="attachment_ingest_stream_verified"{assert_eq!(fs::read(&temp)?,b"durable bytes");}
            let result=lib.commit_attachment_ingest(&p,b"durable bytes")?;assert_eq!(result.already_committed,published);
            assert!(!temp.exists());
            let m=lib.load(&id)?;assert_eq!(m.revision,2);assert_eq!(m.attachments.len(),1);assert_eq!(m.attachments[0].id,p.attachment_id);
            assert_eq!(fs::read(unit.join(&m.attachments[0].relative_path))?,b"durable bytes");lib.verify_unit(&id)?;lib.verify_index()?;
            let out=td.path().join(format!("{phase}.lit"));lib.export_lit(&id,&out)?;
            let mut copy=Library::open(td.path().join(format!("copy-{phase}")))?;assert_eq!(copy.import_lit(&out)?,id);assert_eq!(copy.load(&id)?,m);copy.verify_unit(&id)?;copy.verify_index()?;
        }Ok(())
    }
    #[test]
    fn conflicts_and_unapproved_original_never_overwritten()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let mut lib=Library::open(&root)?;
        let id=lib.create("owned attachment")?;let unit=lib.unit_path(&id)?;let(_,sha)=raw_manifest(&unit,&id,1)?;
        let op=Uuid::new_v4().to_string();let data=b"approved source";
        assert!(lib.prepare_attachment_ingest(&op,&id,1,&sha,"../outside",data).is_err());
        assert!(lib.prepare_attachment_ingest(&op,&id,1,&sha,"large.pdf",&vec![0;MAX_DIRECT_ATTACHMENT_BYTES+1]).is_err());
        let p=lib.prepare_attachment_ingest(&op,&id,1,&sha,"source.pdf",data)?;
        let rel=format!("attachments/{}-v1.pdf",p.attachment_id);
        let reserved=format!("attachments/.staging-attachment-{}",p.attachment_id);
        store_bytes(&unit,&reserved,b"unproved temporary")?;
        assert!(lib.commit_attachment_ingest(&p,data).is_err());
        assert!(!root.join(PLAN_DIR).exists());
        assert_eq!(fs::read(unit.join(&reserved))?,b"unproved temporary");
        fs::remove_file(unit.join(&reserved))?;
        store_bytes(&unit,&rel,b"conflicting owned bytes")?;
        assert!(lib.commit_attachment_ingest(&p,data).is_err());
        assert_eq!(fs::read(unit.join(&rel))?,b"conflicting owned bytes");assert_eq!(lib.load(&id)?.revision,1);
        assert!(lib.prepare_attachment_ingest(&op,&id,1,&sha,"changed.pdf",data).is_err());
        Ok(())
    }
}
