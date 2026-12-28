//! A recoverable, explicitly non-atomic multi-document metadata operation.
//! Immutable per-document intent and receipt; document authority is the actual
//! history, never the journal or disposable SQLite projection.
use super::*;
pub const METADATA_EDIT_BATCH_MAX: usize = 32;
const MAX_PLAN_BYTES: u64 = 4 * 1024 * 1024;
const DIR: &str = "metadata-edit-batches";
const FORMAT: &str = "lit-native-metadata-edit-batch-v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum MetadataEditState {
    Pending,
    Committed,
    ObservedExactAfter,
    AuthorityCommittedProjectionPending,
    Conflict,
    AbortedPending,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum MetadataEditTerminal { Completed, CompletedWithEquivalent, Aborted }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataEditEntryStatus { pub unit_id:String, pub expected_revision:u64, pub state:MetadataEditState }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataEditBatchStatus { pub operation_id:String, pub plan_sha256:String, pub entries:Vec<MetadataEditEntryStatus>, pub terminal:Option<MetadataEditTerminal> }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Entry { ordinal:usize, change:MetadataChange, before_sha256:String, after_sha256:String }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Plan { format:String, operation_id:String, entries:Vec<Entry> }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Marker { format:String, operation_id:String, plan_sha256:String, ordinal:Option<usize>, kind:String }

fn digest(bytes:&[u8])->String{hex::encode(Sha256::digest(bytes))}
fn plan_sha(p:&Plan)->Result<String>{Ok(digest(&serde_json::to_vec(p)?))}
fn canonical_id(id:&str)->Result<()>{
    ensure!(Uuid::parse_str(id)?.to_string()==id,"invalid edit batch operation ID");Ok(())
}
fn present(p:&Path)->Result<bool>{match fs::symlink_metadata(p){Ok(_)=>Ok(true),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())}}
fn op_dir(root:&Path,id:&str,create:bool)->Result<PathBuf>{
    canonical_id(id)?;
    let base=root.join(DIR);
    if !present(&base)?&&create{fs::create_dir(&base)?;sync_dir(root)?;}
    checked_dir(&base)?;
    let dir=base.join(id);if present(&dir)?{checked_dir(&dir)?;}
    Ok(dir)
}
fn read_bounded<T:serde::de::DeserializeOwned>(dir:&Path,name:&str,limit:u64)->Result<T>{
    let f=File::open(checked_file(dir,name)?)?;
    ensure!(f.metadata()?.len()<=limit,"edit journal exceeds byte limit");
    let mut b=Vec::new();f.take(limit+1).read_to_end(&mut b)?;
    ensure!(b.len() as u64<=limit,"edit journal exceeds byte limit");
    Ok(serde_json::from_slice(&b)?)
}
fn marker(p:&Plan,ordinal:Option<usize>,kind:&str)->Result<Marker>{
    Ok(Marker{format:FORMAT.into(),operation_id:p.operation_id.clone(),plan_sha256:plan_sha(p)?,ordinal,kind:kind.into()})
}
fn read_marker(dir:&Path,name:&str,p:&Plan,ordinal:Option<usize>,allowed:&[&str])->Result<Option<Marker>>{
    if !present(&dir.join(name))?{return Ok(None)}
    let m:Marker=read_bounded(dir,name,8192)?;
    ensure!(allowed.contains(&m.kind.as_str())&&m==marker(p,ordinal,&m.kind)?,"invalid edit batch marker");
    Ok(Some(m))
}
fn publish_marker(dir:&Path,name:&str,m:&Marker)->Result<()>{
    if present(&dir.join(name))?{let old:Marker=read_bounded(dir,name,8192)?;ensure!(&old==m,"conflicting edit batch marker");return Ok(())}
    let temp=dir.join(format!(".receipt-{}.tmp",Uuid::new_v4()));
    let result=(||->Result<()>{write_json_new(&temp,m)?;ensure!(!present(&dir.join(name))?,"edit batch marker appeared");fs::rename(&temp,dir.join(name))?;sync_dir(dir)})();
    if result.is_err(){let _=fs::remove_file(&temp);}result
}
fn intent_name(i:usize)->String{format!("{i:03}-intent.json")}
fn receipt_name(i:usize)->String{format!("{i:03}-receipt.json")}
fn valid_digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn check_plan(p:&Plan,id:&str)->Result<()> {
    ensure!(p.format==FORMAT&&p.operation_id==id&&(1..=METADATA_EDIT_BATCH_MAX).contains(&p.entries.len()),"invalid edit batch plan");
    let mut ids=BTreeSet::new();
    for (i,e) in p.entries.iter().enumerate(){
        validate_id(&e.change.id)?;
        ensure!(e.ordinal==i&&ids.insert(&e.change.id)&&e.change.expected_revision>0&&e.change.expected_revision<u64::MAX&&valid_digest(&e.before_sha256)&&valid_digest(&e.after_sha256),"invalid edit batch entry");
    }
    ensure!(serde_json::to_vec_pretty(p)?.len() as u64+1<=MAX_PLAN_BYTES,"edit plan exceeds size limit");
    Ok(())
}
fn load_plan(dir:&Path,id:&str)->Result<Plan>{let p:Plan=read_bounded(dir,"plan.json",MAX_PLAN_BYTES)?;check_plan(&p,id)?;Ok(p)}
fn reserved(m:&Metadata)->BTreeMap<String,String>{m.extra.iter().filter(|(k,_)|k.starts_with("lit.merge/")).map(|(k,v)|(k.clone(),v.clone())).collect()}
fn historical_digest(root:&Path,id:&str,rev:u64)->Result<String>{
    validate_id(id)?;
    let unit=root.join("units").join(id);checked_dir(&unit)?;
    // These raw bytes, not a projection or re-serialized historic manifest,
    // are the stable proof. Fresh physical verification precedes the read.
    if unit_pack::is_packed(&unit){unit_pack::verify_fresh(&unit)?;}else{verify_directory(&unit)?;}
    let raw=read_unit_bytes(&unit,&revision_path(rev),MAX_JSON_BYTES)?;
    let m:UnitManifest=serde_json::from_slice(&raw)?;
    ensure!(m.id==id&&m.revision==rev,"historical edit witness mismatch");validate_manifest(&m)?;
    Ok(digest(&raw))
}
fn prepare_entry(root:&Path,mut current:UnitManifest,i:usize,change:&MetadataChange)->Result<Entry>{
    ensure!(!current.deleted&&current.revision==change.expected_revision&&current.title==change.before_title&&current.metadata==change.before,"stale edit batch preview");
    ensure!((current.title!=change.after_title||current.metadata!=change.after)&&!change.after_title.trim().is_empty()&&reserved(&change.before)==reserved(&change.after),"invalid/no-op edit batch change");
    let before_sha256=historical_digest(root,&change.id,current.revision)?;
    current.title=change.after_title.clone();current.metadata=change.after.clone();current.parent_revision=Some(current.revision);
    current.revision=current.revision.checked_add(1).context("edit revision overflow")?;validate_manifest(&current)?;
    let after_sha256=digest(&unit_pack::serialize_manifest(&current)?);
    Ok(Entry{ordinal:i,change:change.clone(),before_sha256,after_sha256})
}
fn state(root:&Path,load:&impl Fn(&str)->Result<UnitManifest>,dir:&Path,p:&Plan,e:&Entry)->Result<MetadataEditState>{
    let c=&e.change;let next=c.expected_revision+1;
    let i=read_marker(dir,&intent_name(e.ordinal),p,Some(e.ordinal),&["intent"])?;
    let r=read_marker(dir,&receipt_name(e.ordinal),p,Some(e.ordinal),&["committed","projection_pending"])?;
    if r.is_some()&&i.is_none(){return Ok(MetadataEditState::Conflict)}
    let prior=historical_digest(root,&c.id,c.expected_revision);
    if prior.ok().as_deref()!=Some(&e.before_sha256){return Ok(MetadataEditState::Conflict)}
    let current=match load(&c.id){Ok(m)=>m,Err(_)=>return Ok(MetadataEditState::Conflict)};
    if current.revision<c.expected_revision{return Ok(MetadataEditState::Conflict)}
    if current.revision>=next{
        let after=historical_digest(root,&c.id,next);
        if after.ok().as_deref()!=Some(&e.after_sha256){return Ok(MetadataEditState::Conflict)}
        return Ok(match r.as_ref().map(|m|m.kind.as_str()){
            Some("committed")=>MetadataEditState::Committed,
            Some("projection_pending")=>MetadataEditState::AuthorityCommittedProjectionPending,
            None if i.is_some()=>MetadataEditState::ObservedExactAfter,
            _=>MetadataEditState::Conflict,
        })
    }
    if r.is_some()||current.deleted||current.title!=c.before_title||current.metadata!=c.before{return Ok(MetadataEditState::Conflict)}
    Ok(MetadataEditState::Pending)
}
fn status(root:&Path,load:&impl Fn(&str)->Result<UnitManifest>,dir:&Path,p:&Plan)->Result<MetadataEditBatchStatus>{
    let terminal=read_marker(dir,"terminal.json",p,None,&["completed","completed_with_equivalent","aborted"])?
        .map(|m| match m.kind.as_str(){"completed"=>MetadataEditTerminal::Completed,"completed_with_equivalent"=>MetadataEditTerminal::CompletedWithEquivalent,_=>MetadataEditTerminal::Aborted});
    let mut entries=Vec::new();
    for e in &p.entries{
        let mut s=state(root,load,dir,p,e)?;
        if terminal==Some(MetadataEditTerminal::Aborted)&&s==MetadataEditState::Pending{s=MetadataEditState::AbortedPending;}
        entries.push(MetadataEditEntryStatus{unit_id:e.change.id.clone(),expected_revision:e.change.expected_revision,state:s});
    }
    if matches!(terminal,Some(MetadataEditTerminal::Completed|MetadataEditTerminal::CompletedWithEquivalent)){
        ensure!(entries.iter().all(|e|matches!(e.state,MetadataEditState::Committed|MetadataEditState::ObservedExactAfter|MetadataEditState::AuthorityCommittedProjectionPending)),"completed edit batch authority no longer verifies");
    }
    Ok(MetadataEditBatchStatus{operation_id:p.operation_id.clone(),plan_sha256:plan_sha(p)?,entries,terminal})
}
#[cfg(test)]
pub(crate) fn crash_point(label:&str){
    if std::env::var("LIT_EDIT_BATCH_CRASH_TEST").is_ok_and(|v|v==label){std::process::exit(91);}
}
#[cfg(not(test))]
fn crash_point(_label:&str){}
// Read-only readers can race the sole native writer. Do not turn a
// newly-published intent/receipt/terminal into a spurious conflict by
// interpreting a mixed marker snapshot. Markers are immutable once created.
fn journal_witness(dir:&Path,p:&Plan)->Result<Vec<Option<Marker>>>{
    let mut witness=Vec::with_capacity(p.entries.len()*2+1);
    witness.push(read_marker(dir,"terminal.json",p,None,&["completed","completed_with_equivalent","aborted"])?);
    for entry in &p.entries{
        witness.push(read_marker(dir,&intent_name(entry.ordinal),p,Some(entry.ordinal),&["intent"])?);
        witness.push(read_marker(dir,&receipt_name(entry.ordinal),p,Some(entry.ordinal),&["committed","projection_pending"])?);
    }
    Ok(witness)
}
impl LibraryReader {
    /// The operation namespace is validated even when no journal exists.
    pub fn metadata_edit_batch_exists(&self,operation_id:&str)->Result<bool>{
        canonical_id(operation_id)?;
        let base=self.root.join(DIR);
        if !present(&base)?{return Ok(false)}
        let dir=op_dir(&self.root,operation_id,false)?;
        present(&dir)
    }
    /// Calculate the exact proposed journal digest and pending entries without
    /// creating any files. A native writer must freshly verify this preview.
    pub fn preview_metadata_edit_batch(&self,operation_id:&str,changes:&[MetadataChange])->Result<MetadataEditBatchStatus>{
        ensure!(!self.metadata_edit_batch_exists(operation_id)?,"edit batch operation already exists");
        ensure!((1..=METADATA_EDIT_BATCH_MAX).contains(&changes.len()),"edit batch item limit");
        let mut entries=Vec::new();
        for (i,c) in changes.iter().enumerate(){entries.push(prepare_entry(&self.root,self.load(&c.id)?,i,c)?);}
        let p=Plan{format:FORMAT.into(),operation_id:operation_id.into(),entries};check_plan(&p,operation_id)?;
        Ok(MetadataEditBatchStatus{operation_id:operation_id.into(),plan_sha256:plan_sha(&p)?,entries:changes.iter().map(|c|MetadataEditEntryStatus{unit_id:c.id.clone(),expected_revision:c.expected_revision,state:MetadataEditState::Pending}).collect(),terminal:None})
    }
    /// Trusted read-only exact review of an immutable plan and verified status.
    /// This includes native metadata and must not be sent to untrusted clients.
    pub fn review_metadata_edit_batch(&self,operation_id:&str)->Result<(MetadataEditBatchStatus,Vec<MetadataChange>)>{
        let dir=op_dir(&self.root,operation_id,false)?;let p=load_plan(&dir,operation_id)?;
        for _ in 0..2{
            let before=journal_witness(&dir,&p)?;
            let current=status(&self.root,&|id|self.load(id),&dir,&p);
            if before==journal_witness(&dir,&p)?{
                return Ok((current?,p.entries.into_iter().map(|e|e.change).collect()));
            }
        }
        bail!("edit batch markers changed during review; inspect again")
    }
    /// Read-only receipt; never exposes the raw plan or metadata.
    pub fn inspect_metadata_edit_batch(&self,operation_id:&str)->Result<MetadataEditBatchStatus>{
        let (status,_)=self.review_metadata_edit_batch(operation_id)?;Ok(status)
    }
}
impl Library{
    /// Trusted native caller explicitly prepares the reviewed operation. No
    /// document revision is published here. Retry must have identical input.
    pub fn prepare_metadata_edit_batch(&mut self,operation_id:&str,changes:&[MetadataChange])->Result<MetadataEditBatchStatus>{
        self.prepare_metadata_edit_batch_guarded(operation_id,changes,None,||Ok(()))
    }
    /// Recompute the exact plan without an authorization lock; obtain the
    /// trusted guard immediately before creating the journal. The guard is
    /// held for the journal publication, then dropped before inspecting units.
    /// A supplied digest requires a fresh, nonexistent operation.
    pub fn prepare_metadata_edit_batch_guarded<G>(&mut self,operation_id:&str,changes:&[MetadataChange],expected_digest:Option<&str>,authorize:impl FnOnce()->Result<G>)->Result<MetadataEditBatchStatus>{
        ensure!((1..=METADATA_EDIT_BATCH_MAX).contains(&changes.len()),"edit batch item limit");
        let reader=LibraryReader::open(&self.root)?;
        if reader.metadata_edit_batch_exists(operation_id)?{
            ensure!(expected_digest.is_none(),"edit batch operation already exists");
            let dir=op_dir(&self.root,operation_id,false)?;
            let p=load_plan(&dir,operation_id)?;
            ensure!(p.entries.iter().map(|e|&e.change).eq(changes.iter()),"edit batch operation ID reused with different input");
            return status(&self.root,&|id|self.load(id),&dir,&p)
        }
        let mut ids=BTreeSet::new();let mut entries=Vec::new();
        for (i,c) in changes.iter().enumerate(){ensure!(ids.insert(&c.id),"duplicate edit batch ID");entries.push(prepare_entry(&self.root,self.load(&c.id)?,i,c)?);}
        let p=Plan{format:FORMAT.into(),operation_id:operation_id.into(),entries};check_plan(&p,operation_id)?;
        if let Some(expected)=expected_digest{ensure!(plan_sha(&p)?==expected,"edit batch preview changed");}
        let guard=authorize()?;
        let dir=op_dir(&self.root,operation_id,true)?;
        ensure!(!present(&dir)?,"edit batch target appeared");
        let stage=Stage::new(&self.root)?;write_json_new(&stage.path.join("plan.json"),&p)?;sync_dir(&stage.path)?;
        ensure!(!present(&dir)?,"edit batch target appeared");fs::rename(&stage.path,&dir)?;sync_dir(dir.parent().context("missing edit batch parent")?)?;sync_dir(&self.root.join("staging"))?;
        crash_point("plan_synced");drop(guard);
        status(&self.root,&|id|self.load(id),&dir,&p)
    }
    /// Read-only inspection; an intent without receipt and exact historic
    /// target is equivalent evidence, not proof the batch authored it.
    pub fn inspect_metadata_edit_batch(&self,operation_id:&str)->Result<MetadataEditBatchStatus>{
        let dir=op_dir(&self.root,operation_id,false)?;let p=load_plan(&dir,operation_id)?;status(&self.root,&|id|self.load(id),&dir,&p)
    }
    /// Trusted native caller must obtain fresh approval for the entire current
    /// preview before resume. Callback verifies per-entry scope/revision as
    /// appropriate; it is not itself an authorization implementation.
    /// Never rolls back committed revisions, never replays equivalent history.
    pub fn resume_metadata_edit_batch(&mut self,operation_id:&str,expected_plan_sha256:&str,accept_equivalent:bool,authorize:impl FnMut(&MetadataChange)->Result<()>)->Result<MetadataEditBatchStatus>{
        let mut authorize=authorize;
        self.resume_metadata_edit_batch_guarded(operation_id,expected_plan_sha256,accept_equivalent,|change|match change{Some(c)=>authorize(c),None=>Ok(())})
    }
    /// A trusted authorization guard is held through one unit's durable commit
    /// and receipt publication. It is dropped before examining/committing the
    /// next entry. The caller can serialize revocation against a single write
    /// without preventing cancellation/revocation throughout a whole batch.
    pub fn resume_metadata_edit_batch_guarded<G>(&mut self,operation_id:&str,expected_plan_sha256:&str,accept_equivalent:bool,mut authorize:impl FnMut(Option<&MetadataChange>)->Result<G>)->Result<MetadataEditBatchStatus>{
        let dir=op_dir(&self.root,operation_id,false)?;let p=load_plan(&dir,operation_id)?;
        ensure!(plan_sha(&p)?==expected_plan_sha256,"edit batch plan digest differs");
        let initial=status(&self.root,&|id|self.load(id),&dir,&p)?;if initial.terminal.is_some(){return Ok(initial)}
        ensure!(!initial.entries.iter().any(|e|e.state==MetadataEditState::Conflict),"edit batch conflict; no further writes");
        ensure!(accept_equivalent||!initial.entries.iter().any(|e|e.state==MetadataEditState::ObservedExactAfter),"review observed equivalent history before resuming");
        // Existing committed ones are never replayed, including ones later
        // edited/deleted. Projection-pending receipt stops a run, requiring
        // the caller to repair/review before explicit continuation.
        if initial.entries.iter().any(|e|e.state==MetadataEditState::AuthorityCommittedProjectionPending){ensure!(self.index_status()?.complete,"repair the projection before resuming the batch");}
        for (e,st) in p.entries.iter().zip(&initial.entries){
            if st.state==MetadataEditState::Pending{drop(authorize(Some(&e.change))?);ensure!(prepare_entry(&self.root,self.load(&e.change.id)?,e.ordinal,&e.change)?==*e,"edit batch preflight changed");}
        }
        for e in &p.entries{
            match state(&self.root,&|id|self.load(id),&dir,&p,e)? {
                MetadataEditState::Pending=>{},
                MetadataEditState::Conflict=>bail!("edit batch conflict during commit; no further writes"),
                MetadataEditState::ObservedExactAfter if !accept_equivalent=>bail!("review observed equivalent before further writes"),
                _=>continue,
            }
            let guard=authorize(Some(&e.change))?;
            ensure!(prepare_entry(&self.root,self.load(&e.change.id)?,e.ordinal,&e.change)?==*e,"edit batch changed before commit");
            publish_marker(&dir,&intent_name(e.ordinal),&marker(&p,Some(e.ordinal),"intent")?)?;
            crash_point("intent_synced");
            let result=self.apply_metadata_change(&e.change);
            crash_point("authority_and_projection_returned");
            if state(&self.root,&|id|self.load(id),&dir,&p,e)?!=MetadataEditState::ObservedExactAfter{
                return Err(result.err().unwrap_or_else(||anyhow!("edit commit not verified; inspect before resuming")));
            }
            let kind=if result.is_ok(){"committed"}else{self.verify_unit(&e.change.id)?;"projection_pending"};
            publish_marker(&dir,&receipt_name(e.ordinal),&marker(&p,Some(e.ordinal),kind)?)?;
            crash_point("receipt_synced");
            drop(guard);
            if kind=="projection_pending"{return status(&self.root,&|id|self.load(id),&dir,&p)}
        }
        let final_status=status(&self.root,&|id|self.load(id),&dir,&p)?;
        ensure!(final_status.entries.iter().all(|e|matches!(e.state,MetadataEditState::Committed|MetadataEditState::AuthorityCommittedProjectionPending|MetadataEditState::ObservedExactAfter)),"not all batch entries verified");
        let kind=if final_status.entries.iter().any(|e|e.state==MetadataEditState::ObservedExactAfter){"completed_with_equivalent"}else{"completed"};
        let guard=authorize(None)?;publish_marker(&dir,"terminal.json",&marker(&p,None,kind)?)?;crash_point("completion_synced");drop(guard);status(&self.root,&|id|self.load(id),&dir,&p)
    }
    /// Explicitly abort remaining entries; does not revert any history.
    pub fn abort_metadata_edit_batch(&mut self,operation_id:&str,expected_plan_sha256:&str)->Result<MetadataEditBatchStatus>{
        self.abort_metadata_edit_batch_guarded(operation_id,expected_plan_sha256,||Ok(()))
    }
    /// Hold the trusted guard for the abort marker, not the preceding reads.
    pub fn abort_metadata_edit_batch_guarded<G>(&mut self,operation_id:&str,expected_plan_sha256:&str,authorize:impl FnOnce()->Result<G>)->Result<MetadataEditBatchStatus>{
        let dir=op_dir(&self.root,operation_id,false)?;let p=load_plan(&dir,operation_id)?;
        ensure!(plan_sha(&p)?==expected_plan_sha256,"edit batch plan digest differs");
        let current=status(&self.root,&|id|self.load(id),&dir,&p)?;if current.terminal.is_some(){return Ok(current)}
        let guard=authorize()?;publish_marker(&dir,"terminal.json",&marker(&p,None,"aborted")?)?;drop(guard);status(&self.root,&|id|self.load(id),&dir,&p)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture(root:&Path)->Result<(Vec<String>,Vec<MetadataChange>)>{
        let mut lib=Library::open(root)?;
        let a=lib.create("Original A")?;let b=lib.create("Original B")?;
        let changes=lib.preview_metadata_batch(&[a.clone(),b.clone()],&MetadataPatch{add_tags:vec!["Reviewed batch".into()],..Default::default()})?;
        Ok((vec![a,b],changes))
    }
    #[test]
    fn crash_worker(){
        let Some(root)=std::env::var_os("LIT_EDIT_BATCH_ROOT")else{return};
        let root=PathBuf::from(root);let op=std::env::var("LIT_EDIT_BATCH_ID").unwrap();
        let changes:Vec<MetadataChange>=serde_json::from_slice(&fs::read(root.parent().unwrap().join("changes.json")).unwrap()).unwrap();
        let mut lib=Library::open(&root).unwrap();
        let status=lib.prepare_metadata_edit_batch(&op,&changes).unwrap();
        lib.resume_metadata_edit_batch(&op,&status.plan_sha256,false,|_|Ok(())).unwrap();
        panic!("requested crash boundary was not reached");
    }
    #[test]
    fn abrupt_exit_reconciles_exact_history_and_no_replay() -> Result<()> {
        for point in ["plan_synced","intent_synced","authority_published","authority_and_projection_returned","receipt_synced","completion_synced"] {
            let td=tempfile::tempdir()?;let root=td.path().join("lib");
            let (ids,changes)=fixture(&root)?;
            fs::write(td.path().join("changes.json"),serde_json::to_vec(&changes)?)?;
            let op=Uuid::new_v4().to_string();
            let child=std::process::Command::new(std::env::current_exe()?)
                .args(["--exact","metadata_edit_batch::tests::crash_worker","--nocapture"])
                .env("LIT_EDIT_BATCH_ROOT",&root).env("LIT_EDIT_BATCH_ID",&op)
                .env("LIT_EDIT_BATCH_CRASH_TEST",point)
                .output()?;
            assert_eq!(child.status.code(),Some(91),"{point}: {}",String::from_utf8_lossy(&child.stdout));
            let mut lib=Library::open(&root)?;
            let after=lib.inspect_metadata_edit_batch(&op)?;
            let expected=match point{
                "plan_synced"|"intent_synced"=>MetadataEditState::Pending,
                "authority_published"|"authority_and_projection_returned"=>MetadataEditState::ObservedExactAfter,
                _=>MetadataEditState::Committed,
            };
            assert_eq!(after.entries[0].state,expected,"{point}");
            if matches!(expected,MetadataEditState::ObservedExactAfter){
                assert!(lib.resume_metadata_edit_batch(&op,&after.plan_sha256,false,|_|Ok(())).is_err());
            }
            let mut applied=0usize;
            let done=lib.resume_metadata_edit_batch(&op,&after.plan_sha256,true,|_|{applied+=1;Ok(())})?;
            assert!(matches!(done.terminal,Some(MetadataEditTerminal::Completed|MetadataEditTerminal::CompletedWithEquivalent)));
            for id in &ids{
                let now=lib.load(id)?;assert_eq!(now.revision,2,"{point}");assert_eq!(now.metadata.tags,["Reviewed batch"]);
                assert!(lib.load_revision(id,1)?.metadata.tags.is_empty());
                lib.verify_unit(id)?;
            }
            let before=applied;
            lib.resume_metadata_edit_batch(&op,&after.plan_sha256,true,|_|{applied+=1;Ok(())})?;
            assert_eq!(before,applied);
        }
        Ok(())
    }
    #[test]
    fn batch_conflict_and_abort_never_rollback_or_adopt_unsolicited() -> Result<()> {
        let td=tempfile::tempdir()?;let root=td.path().join("lib");
        let (ids,changes)=fixture(&root)?;let mut lib=Library::open(&root)?;
        let op=Uuid::new_v4().to_string();
        let initial=lib.prepare_metadata_edit_batch(&op,&changes)?;
        assert!(lib.resume_metadata_edit_batch(&op,&"0".repeat(64),false,|_|Ok(())).is_err());
        assert!(lib.prepare_metadata_edit_batch(&op,&changes[0..1]).is_err());
        // Independent native write with exact same expected result does not
        // get attributed to this operation without a durable intent.
        assert!(lib.apply_metadata_change(&changes[1])?);
        let now=lib.inspect_metadata_edit_batch(&op)?;
        assert_eq!(now.entries[1].state,MetadataEditState::Conflict);
        assert!(lib.resume_metadata_edit_batch(&op,&initial.plan_sha256,false,|_|Ok(())).is_err());
        assert_eq!(lib.load(&ids[0])?.revision,1);
        let aborted=lib.abort_metadata_edit_batch(&op,&initial.plan_sha256)?;
        assert_eq!(aborted.terminal,Some(MetadataEditTerminal::Aborted));
        assert_eq!(aborted.entries[0].state,MetadataEditState::AbortedPending);
        assert_eq!(lib.load(&ids[1])?.revision,2);
        drop(lib);let lib=Library::open(&root)?;
        assert_eq!(lib.inspect_metadata_edit_batch(&op)?,aborted);
        Ok(())
    }
    #[test]
    fn after_partial_explicit_abort_preserves_first_revision() -> Result<()> {
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let(ids,changes)=fixture(&root)?;
        fs::write(td.path().join("changes.json"),serde_json::to_vec(&changes)?)?;
        let op=Uuid::new_v4().to_string();
        let child=std::process::Command::new(std::env::current_exe()?)
            .args(["--exact","metadata_edit_batch::tests::crash_worker"])
            .env("LIT_EDIT_BATCH_ROOT",&root).env("LIT_EDIT_BATCH_ID",&op).env("LIT_EDIT_BATCH_CRASH_TEST","receipt_synced").output()?;
        assert_eq!(child.status.code(),Some(91));
        let mut lib=Library::open(&root)?;let st=lib.inspect_metadata_edit_batch(&op)?;
        let aborted=lib.abort_metadata_edit_batch(&op,&st.plan_sha256)?;
        assert_eq!(aborted.entries[0].state,MetadataEditState::Committed);
        assert_eq!(aborted.entries[1].state,MetadataEditState::AbortedPending);
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,1);
        Ok(())
    }
    #[test]
    fn actual_projection_error_records_published_revision_and_stops() -> Result<()> {
        let td=tempfile::tempdir()?;let root=td.path().join("lib");
        let (ids,changes)=fixture(&root)?;let mut lib=Library::open(&root)?;
        let op=Uuid::new_v4().to_string();let prepared=lib.prepare_metadata_edit_batch(&op,&changes)?;
        lib.db.execute_batch(&format!(
            "CREATE TRIGGER batch_projection_fail_insert BEFORE INSERT ON items WHEN NEW.id='{}' BEGIN SELECT RAISE(ABORT,'owned test'); END;
             CREATE TRIGGER batch_projection_fail_update BEFORE UPDATE ON items WHEN NEW.id='{}' BEGIN SELECT RAISE(ABORT,'owned test'); END;",ids[0],ids[0]))?;
        let stopped=lib.resume_metadata_edit_batch(&op,&prepared.plan_sha256,false,|_|Ok(()))?;
        assert_eq!(stopped.entries[0].state,MetadataEditState::AuthorityCommittedProjectionPending);
        assert_eq!(stopped.entries[1].state,MetadataEditState::Pending);
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,1);
        assert!(lib.resume_metadata_edit_batch(&op,&prepared.plan_sha256,false,|_|Ok(())).is_err());
        lib.db.execute_batch("DROP TRIGGER batch_projection_fail_insert; DROP TRIGGER batch_projection_fail_update;")?;
        lib.refresh_index()?;
        let completed=lib.resume_metadata_edit_batch(&op,&prepared.plan_sha256,false,|_|Ok(()))?;
        assert_eq!(completed.terminal,Some(MetadataEditTerminal::Completed));
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,2);
        Ok(())
    }
    #[test]
    fn fresh_authorization_denies_remaining_entries_without_erasing_history() -> Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");
        let(ids,changes)=fixture(&root)?;let mut lib=Library::open(&root)?;
        let op=Uuid::new_v4().to_string();let p=lib.prepare_metadata_edit_batch(&op,&changes)?;
        let mut n=0;
        assert!(lib.resume_metadata_edit_batch(&op,&p.plan_sha256,false,|_|{n+=1;if n==4{bail!("revoked before second unit")}Ok(())}).is_err());
        let st=lib.inspect_metadata_edit_batch(&op)?;assert_eq!(st.entries[0].state,MetadataEditState::Committed);assert_eq!(st.entries[1].state,MetadataEditState::Pending);
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,1);
        let done=lib.resume_metadata_edit_batch(&op,&p.plan_sha256,false,|_|Ok(()))?;
        assert_eq!(done.terminal,Some(MetadataEditTerminal::Completed));
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,2);
        Ok(())
    }

    #[test]
    fn guarded_preview_and_mutation_markers_fail_closed_without_library_writer_reopen()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");
        let (ids,changes)=fixture(&root)?;let mut lib=Library::open(&root)?;
        let reader=LibraryReader::open(&root)?;let op=Uuid::new_v4().to_string();
        let preview=reader.preview_metadata_edit_batch(&op,&changes)?;
        assert!(!reader.metadata_edit_batch_exists(&op)?);
        assert!(!root.join(DIR).exists());
        assert!(lib.prepare_metadata_edit_batch_guarded(&op,&changes,Some(&preview.plan_sha256),||->Result<()>{bail!("revoked")}).is_err());
        assert!(!root.join(DIR).exists());
        assert!(lib.prepare_metadata_edit_batch_guarded(&op,&changes,Some(&"0".repeat(64)),||->Result<()>{panic!("stale plan reached authorization")}).is_err());
        struct Guard{at_drop:Option<PathBuf>}
        impl Drop for Guard{fn drop(&mut self){if let Some(p)=self.at_drop.as_ref(){assert!(p.is_file(),"guard dropped before durable marker");}}}
        let dir=root.join(DIR).join(&op);
        let prepared=lib.prepare_metadata_edit_batch_guarded(&op,&changes,Some(&preview.plan_sha256),||Ok(Guard{at_drop:Some(dir.join("plan.json"))}))?;
        assert_eq!(prepared,preview);assert_eq!(reader.review_metadata_edit_batch(&op)?,(prepared.clone(),changes.clone()));
        assert!(lib.prepare_metadata_edit_batch_guarded(&op,&changes,Some(&preview.plan_sha256),||->Result<()>{panic!("existing journal adopted")}).is_err());
        let mut calls=0;
        assert!(lib.resume_metadata_edit_batch_guarded(&op,&preview.plan_sha256,false,|change|{
            calls+=1;assert!(change.is_some());
            if calls==4{bail!("revoked before second unit")}
            Ok(Guard{at_drop:(calls==3).then(||dir.join(receipt_name(0)))})
        }).is_err());
        let partial=reader.inspect_metadata_edit_batch(&op)?;
        assert_eq!(partial,lib.inspect_metadata_edit_batch(&op)?);
        assert_eq!(partial.entries[0].state,MetadataEditState::Committed);
        assert_eq!(partial.entries[1].state,MetadataEditState::Pending);
        assert_eq!(lib.load(&ids[0])?.revision,2);assert_eq!(lib.load(&ids[1])?.revision,1);
        assert!(lib.abort_metadata_edit_batch_guarded(&op,&preview.plan_sha256,||->Result<()>{bail!("revoked before abort")}).is_err());
        assert!(!dir.join("terminal.json").exists());
        let aborted=lib.abort_metadata_edit_batch_guarded(&op,&preview.plan_sha256,||Ok(Guard{at_drop:Some(dir.join("terminal.json"))}))?;
        assert_eq!(reader.inspect_metadata_edit_batch(&op)?,aborted);
        assert_eq!(aborted.terminal,Some(MetadataEditTerminal::Aborted));
        assert_eq!(aborted.entries[1].state,MetadataEditState::AbortedPending);
        Ok(())
    }

}
