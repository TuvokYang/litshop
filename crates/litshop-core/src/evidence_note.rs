//! Durable evidence-note provenance. A receipt identifies reviewed source bytes;
//! it does not certify a scientific conclusion or act as an authorization grant.
use super::*;
const MAX_RECEIPTS:usize=16;
const MAX_QUOTE_BYTES:u32=64*1024;
const MAX_UNCERTAINTY_BYTES:usize=4096;

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct VerifiedSourceReceipt {
    pub selection: AgentSourceSelection,
    pub manifest_fingerprint: String,
    pub text_sha256: String,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct EvidenceNoteReceipt {
    pub format_version:u32,
    pub reviewed_note_sha256:String,
    pub uncertainty:String,
    pub sources:Vec<VerifiedSourceReceipt>,
}

fn digest_valid(s:&str)->bool {
    s.len()==64 && s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
}
fn hash(b:&[u8])->String { hex::encode(Sha256::digest(b)) }
fn fingerprint(m:&UnitManifest)->Result<String>{Ok(hash(&unit_pack::serialize_manifest(m)?))}

pub(crate) fn validate_receipt(note:&Note)->Result<()> {
    let Some(r)=&note.evidence else{return Ok(())};
    ensure!(note.document.is_none(),"evidence receipts require plain notes");
    ensure!(matches!(r.format_version,1|2) && r.reviewed_note_sha256==note.sha256 &&
        !r.uncertainty.trim().is_empty() && r.uncertainty.len()<=MAX_UNCERTAINTY_BYTES &&
        !r.sources.is_empty() && r.sources.len()<=MAX_RECEIPTS, "invalid evidence note receipt");
    let mut seen=BTreeSet::new();
    for source in &r.sources {
        let s=&source.selection;
        validate_id(&s.unit_id)?;
        ensure!(s.revision>0 && s.length>0 && s.length<=MAX_QUOTE_BYTES &&
            s.offset.checked_add(u64::from(s.length)).is_some_and(|end|end<=MAX_ATTACHMENT_RESOURCE_SOURCE)
            && digest_valid(&source.manifest_fingerprint) && digest_valid(&source.text_sha256),
            "invalid evidence source receipt");
        match &s.locator {
            AgentSourceLocator::Note{note_id}=>validate_id(note_id)?,
            AgentSourceLocator::Annotation{annotation_id,..}=>validate_id(annotation_id)?,
            AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=>{
                validate_id(attachment_id)?;
                ensure!(*version>0 && digest_valid(sha256),"invalid evidence attachment receipt");
            },
            _=>{},
        }
        ensure!(seen.insert(serde_json::to_string(s)?),"duplicate evidence source");
    }
    Ok(())
}

impl Library {
    /// Native reviewed proposal only. The caller authenticates the current grant
    /// and revalidates it at this call; Core checks its exact ID/membership and
    /// attachment constraints. The exclusive native writer lease covers all
    /// source checks and the target-only commit. Foreign sources remain distinct
    /// units; their contents are never implicitly embedded in a target export.
    /// No raw quoted text is duplicated into the receipt or the read projection.
    pub fn add_reviewed_evidence_note(
        &mut self,id:&str,revision:u64,manifest_fingerprint:&str,text:&str,
        receipts:&[AgentSourceSnapshot],uncertainty:&str,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,
        allow_attachment:bool,
    )->Result<String>{
        self.add_reviewed_evidence_note_guarded(id,revision,manifest_fingerprint,text,receipts,uncertainty,approved,keys,allow_attachment,&||true)
    }

    /// Same immutable receipt publication, with a local owner/session fence.
    /// Once the final native commit begins its outcome may be durable even if
    /// the caller is cancelled; cancellation never rewinds published history.
    pub fn add_reviewed_evidence_note_guarded(
        &mut self,id:&str,revision:u64,manifest_fingerprint:&str,text:&str,
        receipts:&[AgentSourceSnapshot],uncertainty:&str,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,
        allow_attachment:bool,guard:&dyn Fn()->bool,
    )->Result<String>{
        ensure!(guard(),"evidence note review revoked");
        ensure!(!text.trim().is_empty() && text.len()<=2*1024*1024,"evidence note text limit");
        ensure!(!receipts.is_empty() && receipts.len()<=MAX_RECEIPTS &&
            !uncertainty.trim().is_empty() && uncertainty.len()<=MAX_UNCERTAINTY_BYTES,
            "evidence note source or uncertainty limit");
        let reader=LibraryReader::open(self.root())?;
        let mut allowed=reader.evidence_scoped_load(&[(id.to_owned(),revision)],approved,keys)?;
        let target=allowed.pop().context("evidence note target unavailable")?;
        ensure!(fingerprint(&target)?==manifest_fingerprint,"evidence note target changed");
        let mut sources=Vec::new();
        let mut expected=BTreeMap::from([(id.to_owned(),revision)]);
        let mut total=0u32;let mut attachments=0usize;
        for snapshot in receipts {
            let s=&snapshot.selection;
            ensure!((s.unit_id!=id || s.revision==revision) &&
                s.length>0 && s.length<=MAX_QUOTE_BYTES && snapshot.text.len()==s.length as usize
                && s.offset.checked_add(u64::from(s.length)).is_some_and(|end|end<=MAX_ATTACHMENT_RESOURCE_SOURCE),
                "invalid reviewed source revision or range");
            ensure!(allow_attachment || !matches!(s.locator,AgentSourceLocator::AttachmentUtf8{..}),
                "evidence source requires attachment permission");
            total=total.checked_add(s.length).context("source range overflow")?;
            ensure!(total<=MAX_QUOTE_BYTES,"aggregate source range exceeds budget");
            if matches!(s.locator,AgentSourceLocator::AttachmentUtf8{..}) {attachments+=1;ensure!(attachments<=2,"attachment source count exceeds budget");}
            if let Some(old)=expected.insert(s.unit_id.clone(),s.revision){ensure!(old==s.revision,"inconsistent source revisions");}
            ensure!(guard(),"evidence note review revoked");
            ensure!(reader.capture_evidence_note_source_exact(s,approved,keys)?==*snapshot,"evidence source changed since review");
            ensure!(guard(),"evidence note review revoked");
            sources.push(VerifiedSourceReceipt { selection:s.clone(),
                manifest_fingerprint:snapshot.manifest_fingerprint.clone(),text_sha256:snapshot.text_sha256.clone() });
        }
        // Validate the complete current source/target set in one exact snapshot
        // before creating any target resource. No native writer can interleave.
        let current=reader.evidence_scoped_load(&expected.into_iter().collect::<Vec<_>>(),approved,keys)?;
        for snapshot in receipts{
            let source=current.iter().find(|m|m.id==snapshot.selection.unit_id).context("source unavailable")?;
            ensure!(fingerprint(source)?==snapshot.manifest_fingerprint,"evidence source changed");
        }
        let mut m=self.load_live_for_edit(id)?;
        ensure!(m.revision==revision && fingerprint(&m)?==manifest_fingerprint,"evidence note target changed; review again");
        let note_id=Uuid::new_v4().to_string();
        let rel=format!("notes/{note_id}.md");
        let mut note=Note{id:note_id.clone(),text:text.to_owned(),relative_path:rel.clone(),
            sha256:hash(text.as_bytes()),size:text.len() as u64,document:None,resources:vec![],reader_assistant:None,
            evidence:Some(EvidenceNoteReceipt{format_version:if sources.iter().any(|src|src.selection.unit_id!=id){2}else{1},reviewed_note_sha256:hash(text.as_bytes()),
                uncertainty:uncertainty.to_owned(),sources})};
        validate_receipt(&note)?;
        ensure!(guard(),"evidence note review revoked");
        let unit=self.unit_path(id)?;
        let stored_rel=if unit_pack::is_packed(&unit){unit_pack::staging_rel(&rel)}else{rel.clone()};
        let file=store_stream_checked(&unit,&rel,text.as_bytes(),&||{
            ensure!(guard(),"evidence note review revoked");Ok(())
        })?;
        note.relative_path=file.relative_path;
        m.notes.push(note);
        // Resource fsync can take time. Reprove the target and all original
        // source receipts after that staging boundary, while no other
        // native writer can interleave and before authoritative publication.
        let final_check=(||->Result<()>{
            ensure!(guard(),"evidence note review revoked");
            ensure!(reader.evidence_target_fingerprint_exact(id,revision,approved,keys)?==manifest_fingerprint,"evidence note target changed after staging");
            for snapshot in receipts{
                ensure!(guard(),"evidence note review revoked");
                ensure!(reader.capture_evidence_note_source_exact(&snapshot.selection,approved,keys)?==*snapshot,"evidence source changed after staging");
            }
            ensure!(guard(),"evidence note review revoked");
            Ok(())
        })();
        if let Err(error)=final_check{
            // No authoritative commit has been attempted. Remove only this
            // generated, unreferenced staged resource IF its bytes still
            // match; do not delete an externally replaced/different file.
            let _=(||->Result<()>{
                let path=checked_file(&unit,&stored_rel)?;
                let md=fs::symlink_metadata(&path)?;reject_reparse(&md)?;
                let identity=index::stat_identity_metadata(&path,&md,false)?;
                let mut opened=File::open(&path)?;let md=opened.metadata()?;reject_reparse(&md)?;
                ensure!(md.len()==text.len() as u64&&index::stat_identity_metadata(&path,&md,false)?==identity,"staged evidence was replaced");
                let mut bytes=Vec::with_capacity(text.len());
                (&mut opened).take(text.len() as u64+1).read_to_end(&mut bytes)?;
                ensure!(bytes==text.as_bytes()&&checked_file(&unit,&stored_rel)?==path
                    &&index::stat_identity_metadata(&path,&fs::symlink_metadata(&path)?,false)?==identity
                    &&index::stat_identity_metadata(&path,&opened.metadata()?,false)?==identity,"staged evidence was replaced");
                drop(opened);
                fs::remove_file(&path)?;
                if let Some(parent)=path.parent(){sync_dir(parent)?;}
                Ok(())
            })();
            return Err(error);
        }
        self.commit(m)?;
        Ok(note_id)
    }
}

/// Read report for one exact current note. Historical source contents are
/// never returned; the stored receipt is the only accepted history selector.
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct EvidenceSourceCheck {
    #[serde(skip_serializing_if="Option::is_none")]
    pub receipt:Option<VerifiedSourceReceipt>,
    pub status:String,
    /// The verified stored annotation's recorded coordinates, not a claim
    /// that the original document contains this quote at these coordinates.
    #[serde(skip_serializing_if="Option::is_none")]
    pub recorded_annotation_location:Option<RecordedAnnotationLocation>,
}
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct RecordedAnnotationLocation{
    pub attachment_id:String,
    pub attachment_version:u64,
    pub attachment_sha256:String,
    pub page:Option<u32>,
    pub timestamp_ms:Option<u64>,
}
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct EvidenceVerificationReport{
    pub unit_id:String,
    pub unit_revision:u64,
    pub note_id:String,
    pub reviewed_note_sha256:String,
    pub uncertainty:String,
    pub sources:Vec<EvidenceSourceCheck>,
}

const VERIFY_ORIGINAL_BUDGET:u64=64*1024*1024;
fn historical_text_digest(unit:&Path,m:&UnitManifest,s:&AgentSourceSelection)->Result<String>{
    if let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=&s.locator{
        let a=m.attachments.iter().find(|a|a.id==*attachment_id).context("source unavailable")?;
        let end=s.offset.checked_add(u64::from(s.length)).context("range overflow")?;
        ensure!(a.version==*version&&a.sha256==*sha256&&a.media_type=="text/plain"&&a.size<=VERIFY_ORIGINAL_BUDGET&&end<=a.size,"original not verified or exceeds budget");
        validate_stored(&a.stored_file(),"attachments/")?;
        let path=checked_file(unit,&a.relative_path)?;
        let before=index::stat_identity_metadata(&path,&fs::symlink_metadata(&path)?,false)?;
        let mut handle=File::open(&path)?;
        let md=handle.metadata()?;
        ensure!(md.len()==a.size&&index::stat_identity_metadata(&path,&md,false)?==before,"original changed");
        let mut full=Sha256::new();let mut excerpt=Vec::with_capacity(s.length as usize);
        let mut offset=0u64;let mut buffer=[0u8;64*1024];
        while offset<a.size{
            let n=(a.size-offset).min(buffer.len() as u64) as usize;
            handle.read_exact(&mut buffer[..n])?;full.update(&buffer[..n]);
            let next=offset+n as u64;let lo=offset.max(s.offset);let hi=next.min(end);
            if lo<hi{excerpt.extend_from_slice(&buffer[(lo-offset) as usize..(hi-offset) as usize]);}offset=next;
        }
        ensure!(handle.read(&mut buffer[..1])?==0&&hex::encode(full.finalize())==a.sha256&&excerpt.len()==s.length as usize,"original digest differs");
        ensure!(checked_file(unit,&a.relative_path)?==path&&index::stat_identity_metadata(&path,&fs::symlink_metadata(&path)?,false)?==before&&index::stat_identity_metadata(&path,&handle.metadata()?,false)?==before,"original changed during verification");
        std::str::from_utf8(&excerpt)?;
        return Ok(hash(&excerpt));
    }
    Ok(hash(historical_stored_excerpt(unit,m,s)?.as_bytes()))
}
fn historical_stored_excerpt(unit:&Path,m:&UnitManifest,s:&AgentSourceSelection)->Result<String>{
    ensure!(s.length>0&&s.length<=MAX_QUOTE_BYTES,"historical quote budget");
    let body=match &s.locator{
        AgentSourceLocator::Title=>m.title.as_str(),
        AgentSourceLocator::Abstract=>m.metadata.abstract_text.as_deref().context("source unavailable")?,
        AgentSourceLocator::Note{note_id}=>{
            let n=m.notes.iter().find(|n|n.id==*note_id).context("source unavailable")?;
            let bytes=read_unit_bytes(unit,&n.relative_path,2*1024*1024)?;
            ensure!(bytes==n.text.as_bytes()&&hash(&bytes)==n.sha256,"source note differs");
            n.text.as_str()
        },
        AgentSourceLocator::Annotation{annotation_id,comment}=>{
            let a=m.annotations.iter().find(|a|a.id==*annotation_id).context("source unavailable")?;
            // A manifest quote is not enough: independently verify the
            // historical immutable annotation record and projection. This
            // still does not establish the underlying PDF quote or geometry.
            ensure!(a.size<=512*1024,"historical annotation exceeds verification budget");
            let bytes=read_unit_bytes(unit,&a.relative_path,512*1024)?;
            ensure!(bytes.len() as u64==a.size&&hash(&bytes)==a.sha256,"historical annotation digest differs");
            let input:AnnotationInput=serde_json::from_slice(&bytes)?;
            verify_annotation_projection(&input,a)?;
            if *comment{a.comment.as_str()}else{a.text.as_str()}
        },
        _=>bail!("unsupported historical source"),
    };
    let start=usize::try_from(s.offset)?;let end=start.checked_add(s.length as usize).context("range overflow")?;
    Ok(body.get(start..end).context("invalid historical UTF8 boundary")?.to_owned())
}
fn receipt_history_valid(id:&str,revision:u64,receipt:&EvidenceNoteReceipt)->Result<()>{
    let rev=receipt.sources.first().context("receipt empty")?.selection.revision;
    if receipt.format_version==1{
        ensure!(rev<revision&&receipt.sources.iter().all(|src|src.selection.unit_id==id&&src.selection.revision==rev),"invalid historical evidence selection");
    }else{
        ensure!(receipt.format_version==2&&receipt.sources.iter().any(|src|src.selection.unit_id!=id) &&
            receipt.sources.iter().all(|src|src.selection.unit_id!=id||src.selection.revision<revision),"invalid historical evidence selection");
    }
    let total=receipt.sources.iter().try_fold(0u32,|n,r|n.checked_add(r.selection.length).context("range budget overflow"))?;
    ensure!(total<=MAX_QUOTE_BYTES,"receipt aggregate range exceeds verification budget");
    Ok(())
}
fn recorded_annotation_location(m:&UnitManifest,s:&AgentSourceSelection)->Result<Option<RecordedAnnotationLocation>>{
    let AgentSourceLocator::Annotation{annotation_id,..}=&s.locator else{return Ok(None)};
    let a=m.annotations.iter().find(|a|a.id==*annotation_id).context("annotation locator unavailable")?;
    let attachment=m.attachments.iter().find(|original|original.id==a.attachment_id&&original.version==a.attachment_version).context("annotation attachment identity unavailable")?;
    Ok(Some(RecordedAnnotationLocation{attachment_id:attachment.id.clone(),attachment_version:attachment.version,
        attachment_sha256:attachment.sha256.clone(),page:a.page,timestamp_ms:a.timestamp_ms}))
}
impl LibraryReader{
    /// Receipt verification discovers source IDs from the target receipt, so
    /// every exact read must enforce the immutable selected-item ceiling,
    /// even when it has no collection predicates. The generic loader accepts
    /// paired IDs/collection keys or neither; adapt selected-only here by
    /// validating every requested ID *before* opening its index or unit.
    fn evidence_scoped_load(&self,expected:&[(String,u64)],approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<Vec<UnitManifest>>{
        if let (Some(ids),None)=(approved,keys){
            ensure!(expected.iter().all(|(id,_)|ids.contains(id)),"evidence source unavailable");
            let manifests=self.load_many_exact(expected,None,None)?;
            ensure!(manifests.len()==expected.len()&&manifests.iter().zip(expected).all(|(m,(id,rev))|&m.id==id&&m.revision==*rev&&ids.contains(&m.id)&&!m.deleted),"evidence scope changed");
            return Ok(manifests);
        }
        self.load_many_exact(expected,approved,keys)
    }

    /// Seal exact current target independently of source receipts.
    pub fn evidence_target_fingerprint_exact(&self,id:&str,revision:u64,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<String>{
        fingerprint(&self.evidence_scoped_load(&[(id.to_owned(),revision)],approved,keys)?
            .pop().context("target unavailable")?)
    }

    /// Establish actual receipt-ready current excerpts, including immutable
    /// note/annotation record verification before owner review, rather than
    /// treating manifest-projected text as a verified child resource.
    pub fn capture_evidence_note_source_exact(&self,s:&AgentSourceSelection,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<AgentSourceSnapshot>{
        ensure!(s.length>0&&s.length<=MAX_QUOTE_BYTES,"evidence quote budget");
        let expected=[(s.unit_id.clone(),s.revision)];
        let manifest=self.evidence_scoped_load(&expected,approved,keys)?.pop().context("source unavailable")?;
        let snapshot=self.capture_agent_source_exact(s,if keys.is_some(){approved}else{None},keys)?;
        ensure!(snapshot.manifest_fingerprint==fingerprint(&manifest)?,"source changed");
        if matches!(s.locator,AgentSourceLocator::Note{..}|AgentSourceLocator::Annotation{..}){
            checked_dir(&self.root)?;checked_dir(&self.root.join("units"))?;
            let unit=self.root.join("units").join(&s.unit_id);checked_dir(&unit)?;
            ensure!(historical_text_digest(&unit,&manifest,s)?==snapshot.text_sha256,"source record differs");
        }
        ensure!(self.evidence_scoped_load(&expected,approved,keys)?.pop().as_ref()==Some(&manifest),"source changed");
        Ok(snapshot)
    }

    fn evidence_current_source(&self,id:&str,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<UnitManifest>{
        validate_id(id)?;
        ensure!(approved.is_none_or(|ids|ids.contains(id)),"source unavailable");
        // Get only the revision hint from SQLite. Exact scoped loader checks
        // projection membership BEFORE opening authoritative source files.
        let db=index::reader_db(self.root()).context("source unavailable")?;
        let revision:u64=db.query_row("SELECT revision FROM items WHERE id=?1",[id],|r|r.get(0))?;
        self.evidence_scoped_load(&[(id.to_owned(),revision)],approved,keys)?.pop().context("source unavailable")
    }
    /// Read precisely one stored-text quote addressed by a *current* evidence
    /// note receipt, never by a caller supplied historical unit/revision.
    /// Returns the verified excerpt, the currently live source revision and
    /// fingerprint (late release witness), and recorded annotation location
    /// if applicable. The owner must grant this separate content capability.
    /// No attachment contents, unrelated history, uncertainty or paths.
    pub fn read_evidence_receipt_quote_exact(
        &self,id:&str,revision:u64,note_id:&str,note_sha:&str,source_index:usize,
        expected_source_manifest:&str,expected_text_sha:&str,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,
        guard:&dyn Fn()->bool,
    )->Result<(AgentSourceSnapshot,u64,String,Option<RecordedAnnotationLocation>)>{
        ensure!(guard(),"evidence quote authority unavailable");
        validate_id(note_id)?;
        ensure!(digest_valid(note_sha)&&digest_valid(expected_source_manifest)&&digest_valid(expected_text_sha)&&source_index<MAX_RECEIPTS,"invalid evidence quote identity");
        let current=self.evidence_scoped_load(&[(id.to_owned(),revision)],approved,keys)?.pop().context("evidence note unavailable")?;
        let unit=self.root().join("units").join(id);checked_dir(self.root())?;checked_dir(&self.root().join("units"))?;checked_dir(&unit)?;
        let note=current.notes.iter().find(|n|n.id==note_id).context("evidence note unavailable")?;
        validate_receipt(note)?;
        let receipt=note.evidence.as_ref().context("no current reviewed evidence receipt")?;
        ensure!(note.sha256==note_sha&&receipt.reviewed_note_sha256==note_sha,"evidence note identity differs");
        receipt_history_valid(id,revision,receipt)?;
        let current_bytes=read_unit_bytes(&unit,&note.relative_path,2*1024*1024)?;
        ensure!(current_bytes==note.text.as_bytes()&&hash(&current_bytes)==note.sha256,"current reviewed note digest differs");
        let src=receipt.sources.get(source_index).context("evidence quote unavailable")?;
        let selection=&src.selection;
        // Scope is checked before a foreign historical manifest is opened.
        // The same note receipt can point to a now-missing/deleted source;
        // missing, denied and unverified never return a quote.
        ensure!(guard(),"evidence quote authority unavailable");
        let source_current=if selection.unit_id==id{current.clone()}else{self.evidence_current_source(&selection.unit_id,approved,keys)?};
        ensure!(source_current.revision>=selection.revision,"evidence source unavailable");
        ensure!(src.manifest_fingerprint==expected_source_manifest&&src.text_sha256==expected_text_sha,"evidence quote identity differs");
        ensure!(!matches!(selection.locator,AgentSourceLocator::AttachmentUtf8{..}),"attachment quote not supported by this permission");
        let mut witnesses=BTreeMap::from([(id.to_owned(),current.clone())]);
        witnesses.insert(selection.unit_id.clone(),source_current.clone());
        let expected=witnesses.iter().map(|(k,m)|(k.clone(),m.revision)).collect::<Vec<_>>();
        let source_unit=self.root().join("units").join(&selection.unit_id);checked_dir(&source_unit)?;
        let historical=||->Result<(UnitManifest,String)>{
            ensure!(guard(),"evidence quote authority unavailable");
            let m:UnitManifest=read_unit_json(&source_unit,&revision_path(selection.revision))?;
            ensure!(m.id==selection.unit_id&&m.revision==selection.revision&&!m.deleted,"historical identity differs");
            validate_manifest(&m)?;
            ensure!(fingerprint(&m)?==src.manifest_fingerprint,"historical manifest differs");
            let text=historical_stored_excerpt(&source_unit,&m,selection)?;
            ensure!(hash(text.as_bytes())==src.text_sha256,"historical quote digest differs");
            Ok((m,text))
        };
        let (historical_manifest,text)=historical()?;
        // Re-prove the exact physical quote and both current manifests
        // before disclosure; no extra unrelated receipt source is opened.
        ensure!(historical()?==(historical_manifest.clone(),text.clone()),"historical quote changed");
        let late=self.evidence_scoped_load(&expected,approved,keys)?;
        ensure!(late.len()==witnesses.len()&&late.iter().all(|m|witnesses.get(&m.id)==Some(m)),"evidence note or current source changed");
        ensure!(read_unit_bytes(&unit,&note.relative_path,2*1024*1024)?==current_bytes,"current note changed");
        ensure!(guard(),"evidence quote authority unavailable");
        let current_fingerprint=fingerprint(&source_current)?;
        let location=recorded_annotation_location(&historical_manifest,selection)?;
        Ok((AgentSourceSnapshot{selection:selection.clone(),manifest_fingerprint:src.manifest_fingerprint.clone(),text_sha256:src.text_sha256.clone(),text},source_current.revision,current_fingerprint,location))
    }

    /// Verify only receipts of one exact currently authorized note, not
    /// arbitrary historical selections. No historical text or path leaves
    /// Core. The caller must separately recheck live authorization at release.
    pub fn verify_evidence_note_exact(&self,id:&str,revision:u64,note_id:&str,
        approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,
        include_attachments:bool,allow_attachment:bool)->Result<EvidenceVerificationReport>{
        validate_id(note_id)?;
        ensure!(!include_attachments||allow_attachment,"attachment permission required");
        let expected=[(id.to_owned(),revision)];
        let current=self.evidence_scoped_load(&expected,approved,keys)?.pop().context("note unavailable")?;
        let unit=self.root().join("units").join(id);
        let note=current.notes.iter().find(|n|n.id==note_id).context("note unavailable")?;
        validate_receipt(note)?;
        let receipt=note.evidence.as_ref().context("no current reviewed evidence receipt")?;
        let bytes=read_unit_bytes(&unit,&note.relative_path,2*1024*1024)?;
        ensure!(bytes==note.text.as_bytes()&&hash(&bytes)==note.sha256,"current reviewed note digest differs");
        let mut sources=Vec::new();let mut attachment_checks=0usize;
        // v1 receipts retain the original single-unit semantics. v2 external
        // references are claims about separate units; no source bytes are embedded.
        receipt_history_valid(id,revision,receipt)?;
        let mut current_sources=BTreeMap::<String,UnitManifest>::new();
        for src in &receipt.sources{
            let selection=&src.selection;
            let attachment=matches!(selection.locator,AgentSourceLocator::AttachmentUtf8{..});
            if selection.unit_id!=id{
                let allowed=self.evidence_current_source(&selection.unit_id,approved,keys);
                let Ok(allowed)=allowed else{
                    // Missing and denied are deliberately indistinguishable:
                    // no descriptor, historical access or membership oracle.
                    sources.push(EvidenceSourceCheck{receipt:None,status:"source_unavailable".into(),recorded_annotation_location:None});continue;
                };
                if allowed.revision<selection.revision{
                    sources.push(EvidenceSourceCheck{receipt:None,status:"source_unavailable".into(),recorded_annotation_location:None});continue;
                }
                if let Some(previous)=current_sources.insert(selection.unit_id.clone(),allowed.clone()){
                    ensure!(previous==allowed,"source changed during verification");
                }
            }
            if attachment&&!include_attachments{
                sources.push(EvidenceSourceCheck{receipt:None,status:"attachment_not_requested".into(),recorded_annotation_location:None});continue;
            }
            if attachment{
                attachment_checks+=1;
                if attachment_checks>2{sources.push(EvidenceSourceCheck{receipt:Some(src.clone()),status:"verification_budget_exceeded".into(),recorded_annotation_location:None});continue;}
            }
            let source_unit=self.root().join("units").join(&selection.unit_id);
            let verified=(||->Result<Option<RecordedAnnotationLocation>>{
                let m:UnitManifest=read_unit_json(&source_unit,&revision_path(selection.revision))?;
                ensure!(m.id==selection.unit_id&&m.revision==selection.revision&&!m.deleted,"historical identity differs");
                validate_manifest(&m)?;
                ensure!(fingerprint(&m)?==src.manifest_fingerprint,"historical manifest differs");
                ensure!(historical_text_digest(&source_unit,&m,selection)?==src.text_sha256,"historical source digest differs");
                let late:UnitManifest=read_unit_json(&source_unit,&revision_path(selection.revision))?;
                ensure!(fingerprint(&late)?==src.manifest_fingerprint,"historical manifest changed");
                recorded_annotation_location(&m,selection)
            })();
            let status=if verified.is_ok(){"verified"}else{"unverified"};
            sources.push(EvidenceSourceCheck{receipt:Some(src.clone()),status:status.into(),recorded_annotation_location:verified.ok().flatten()});
        }
        current_sources.insert(id.to_owned(),current.clone());
        let expected=current_sources.iter().map(|(id,m)|(id.clone(),m.revision)).collect::<Vec<_>>();
        let late=self.evidence_scoped_load(&expected,approved,keys)?;
        ensure!(late.len()==current_sources.len()&&late.iter().all(|m|current_sources.get(&m.id)==Some(m)),
            "note or source changed during evidence verification");
        // Current note resource may have changed without a manifest edit.
        ensure!(read_unit_bytes(&unit,&note.relative_path,2*1024*1024)?==bytes,"note changed during verification");
        Ok(EvidenceVerificationReport{unit_id:id.into(),unit_revision:revision,note_id:note_id.into(),reviewed_note_sha256:receipt.reviewed_note_sha256.clone(),uncertainty:receipt.uncertainty.clone(),sources})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_evidence_verification_current_scope_and_standalone_receipt_restore()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("library");let mut lib=Library::open(&root)?;
        let id=lib.create_with_metadata("Evidence study",Metadata{abstract_text:Some("甲乙 historical text".into()),collections:vec!["Allowed".into()],..Default::default()})?;
        let reader=LibraryReader::open(&root)?;
        let selection=AgentSourceSelection{unit_id:id.clone(),revision:1,locator:AgentSourceLocator::Abstract,offset:0,length:6};
        let snapshot=reader.capture_agent_source_exact(&selection,None,None)?;
        let note=lib.add_reviewed_evidence_note(&id,1,&snapshot.manifest_fingerprint,"Reviewed note",std::slice::from_ref(&snapshot),"Uncertain estimate",None,None,false)?;
        let ids=BTreeSet::from([id.clone()]);let keys=BTreeSet::from(["Allowed".to_owned()]);let deny=BTreeSet::from(["Denied".to_owned()]);
        let report=reader.verify_evidence_note_exact(&id,2,&note,Some(&ids),Some(&keys),false,false)?;
        assert_eq!(report.sources[0].status,"verified");assert_eq!(report.sources[0].receipt.as_ref().unwrap().selection,selection);
        let raw=serde_json::to_string(&report)?;assert!(!raw.contains("甲乙")&&!raw.contains("Reviewed note")&&!raw.contains("relative_path"));
        assert!(reader.verify_evidence_note_exact(&id,1,&note,None,None,false,false).is_err());
        assert!(reader.verify_evidence_note_exact(&id,2,&note,Some(&ids),Some(&deny),false,false).is_err());
        assert!(reader.verify_evidence_note_exact(&id,2,&note,None,None,true,false).is_err());
        let package=td.path().join("evidence.lit");lib.export_lit(&id,&package)?;
        let recovered_root=td.path().join("recovered");let mut recovered=Library::open(&recovered_root)?;
        assert_eq!(recovered.import_lit(&package)?,id);recovered.rebuild_index()?;
        let recovered_reader=LibraryReader::open(&recovered_root)?;
        assert_eq!(report,recovered_reader.verify_evidence_note_exact(&id,2,&note,None,None,false,false)?);
        recovered.update_note(&id,&note,"Unreviewed edit")?;
        assert!(recovered_reader.verify_evidence_note_exact(&id,3,&note,None,None,false,false).is_err());
        Ok(())
    }
    #[test]
    fn cross_unit_receipt_exact_native_write_and_separate_restore()->Result<()> {
        let td=tempfile::tempdir()?;
        let root=td.path().join("library");
        let mut lib=Library::open(&root)?;
        let a=lib.create_with_metadata("Target",Metadata{collections:vec!["Allowed".into()],..Default::default()})?;
        let b=lib.create_with_metadata("Source",Metadata{collections:vec!["Allowed".into()],
            abstract_text:Some("原始证据".into()),..Default::default()})?;
        let reader=LibraryReader::open(&root)?;
        let ids=BTreeSet::from([a.clone(),b.clone()]);
        let limited=BTreeSet::from([a.clone()]);
        let keys=BTreeSet::from(["Allowed".into()]);
        let select=AgentSourceSelection{unit_id:b.clone(),revision:1,locator:AgentSourceLocator::Abstract,offset:0,length:6};
        let snap=reader.capture_agent_source_exact(&select,Some(&ids),Some(&keys))?;
        let fp=reader.evidence_target_fingerprint_exact(&a,1,Some(&ids),Some(&keys))?;
        let before=lib.load(&a)?;
        let source_before=lib.load(&b)?;
        let write=|lib:&mut Library,ss:&AgentSourceSnapshot,authority:&BTreeSet<String>|
            lib.add_reviewed_evidence_note(&a,1,&fp,"Reviewed cross-unit evidence",
                std::slice::from_ref(ss),"Uncertain inference",Some(authority),Some(&keys),false);
        assert!(write(&mut lib,&snap,&limited).is_err());
        let mut fake=snap.clone();fake.text_sha256="0".repeat(64);
        assert!(write(&mut lib,&fake,&ids).is_err());
        assert_eq!(before,lib.load(&a)?);
        let note=write(&mut lib,&snap,&ids)?;
        assert_eq!(source_before,lib.load(&b)?);
        assert_eq!(lib.load(&a)?.notes[0].evidence.as_ref().unwrap().format_version,2);
        let report=reader.verify_evidence_note_exact(&a,2,&note,Some(&ids),Some(&keys),false,false)?;
        assert_eq!(report.sources[0].status,"verified");
        assert_eq!(report.sources[0].receipt.as_ref().unwrap().selection,select);
        assert!(!serde_json::to_string(&report)?.contains("原始证据"));
        let hidden=reader.verify_evidence_note_exact(&a,2,&note,Some(&limited),Some(&keys),false,false)?;
        assert_eq!(hidden.sources[0].status,"source_unavailable");
        assert!(hidden.sources[0].receipt.is_none());
        assert!(!serde_json::to_string(&hidden)?.contains(&b));
        // A selected-only grant has no collection keys. It must still
        // hide foreign history, not widen to the generic whole-library loader.
        let selected_only=reader.verify_evidence_note_exact(&a,2,&note,Some(&limited),None,false,false)?;
        assert_eq!(selected_only,hidden);
        assert_eq!(reader.verify_evidence_note_exact(&a,2,&note,Some(&ids),None,false,false)?,report);
        assert!(reader.verify_evidence_note_exact(&a,2,&note,Some(&BTreeSet::from([b.clone()])),None,false,false).is_err());
        // Target-only package cannot prove a distinct source.
        let target_package=td.path().join("target.lit");lib.export_lit(&a,&target_package)?;
        let source_package=td.path().join("source.lit");lib.export_lit(&b,&source_package)?;
        let recovery_root=td.path().join("recovered");let mut recovered=Library::open(&recovery_root)?;
        recovered.import_lit(&target_package)?;recovered.rebuild_index()?;
        let rr=LibraryReader::open(&recovery_root)?;
        let missing=rr.verify_evidence_note_exact(&a,2,&note,None,None,false,false)?;
        assert_eq!(missing.sources[0].status,"source_unavailable");assert!(missing.sources[0].receipt.is_none());
        recovered.import_lit(&source_package)?;recovered.rebuild_index()?;
        assert_eq!(rr.verify_evidence_note_exact(&a,2,&note,None,None,false,false)?,report);
        // Current membership governs history access, even if historical bytes remain exact.
        let mut md=lib.load(&b)?.metadata;md.collections=vec!["Moved".into()];lib.set_metadata(&b,md)?;
        let denied=reader.verify_evidence_note_exact(&a,2,&note,Some(&ids),Some(&keys),false,false)?;
        assert_eq!(denied.sources[0].status,"source_unavailable");assert!(denied.sources[0].receipt.is_none());
        assert_eq!(reader.verify_evidence_note_exact(&a,2,&note,None,None,false,false)?.sources[0].status,"verified");
        let fp2=reader.evidence_target_fingerprint_exact(&a,2,None,None)?;
        let prior=lib.load(&a)?;
        assert!(lib.add_reviewed_evidence_note(&a,2,&fp2,"stale source",std::slice::from_ref(&snap),"Uncertain",None,None,false).is_err());
        assert_eq!(prior,lib.load(&a)?);
        Ok(())
    }

    #[test]
    fn verified_evidence_receipts_survive_unit_only_recovery_without_relabeling_edits()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("library");
        let mut lib=Library::open(&root)?;
        let id=lib.create_with_metadata("Evidence study",Metadata{
            abstract_text:Some("甲乙 evidence".into()),collections:vec!["Allowed".into()],..Default::default()
        })?;
        let reader=LibraryReader::open(&root)?;
        let select=AgentSourceSelection{unit_id:id.clone(),revision:1,
            locator:AgentSourceLocator::Abstract,offset:0,length:6};
        let ids=BTreeSet::from([id.clone()]);
        let keys=BTreeSet::from(["Allowed".to_owned()]);
        let denied=BTreeSet::from(["Denied".to_owned()]);
        let snap=reader.capture_agent_source_exact(&select,Some(&ids),Some(&keys))?;
        let before=lib.load(&id)?;
        let write=|lib:&mut Library,sources:&[AgentSourceSnapshot],keys:&BTreeSet<String>|
            lib.add_reviewed_evidence_note(&id,1,&snap.manifest_fingerprint,"Reviewed analysis",
                sources,"Sample size uncertain",Some(&ids),Some(keys),false);
        assert!(write(&mut lib,&[snap.clone()],&denied).is_err());
        let mut bad=snap.clone();bad.text="丙丁".into();
        assert!(write(&mut lib,&[bad],&keys).is_err());
        let mut bad=snap.clone();bad.text_sha256="0".repeat(64);
        assert!(write(&mut lib,&[bad],&keys).is_err());
        assert!(write(&mut lib,&[snap.clone(),snap.clone()],&keys).is_err());
        let mut bad=snap.clone();bad.selection.unit_id=Uuid::new_v4().to_string();
        assert!(write(&mut lib,&[bad],&keys).is_err());
        assert_eq!(lib.load(&id)?,before);
        let note_id=write(&mut lib,&[snap.clone()],&keys)?;
        assert!(write(&mut lib,&[snap.clone()],&keys).is_err());
        let note=lib.load(&id)?.notes[0].clone();
        let record=note.evidence.clone().context("receipt absent")?;
        assert_eq!(record.sources[0].selection,select);
        assert_eq!(record.sources[0].text_sha256,snap.text_sha256);
        assert_eq!(record.sources[0].manifest_fingerprint,snap.manifest_fingerprint);
        let serialized=serde_json::to_string(&record)?;
        assert!(!serialized.contains("甲乙") && !serialized.contains("relative_path"));
        lib.update_note(&id,&note_id,"Edited interpretation")?;
        assert!(lib.load(&id)?.notes[0].evidence.is_none());
        lib.restore_note_revision(&id,&note_id,2,3)?;
        assert_eq!(lib.load(&id)?.notes[0].evidence,Some(record.clone()));
        let package=td.path().join("study.lit");
        lib.export_lit(&id,&package)?;
        let mut recovered=Library::open(&td.path().join("recovered"))?;
        assert_eq!(recovered.import_lit(&package)?,id);
        recovered.rebuild_index()?;
        assert_eq!(recovered.load(&id)?.notes[0].evidence,Some(record.clone()));
        assert_eq!(fingerprint(&recovered.load_revision(&id,1)?)?,record.sources[0].manifest_fingerprint);
        let source=recovered.load_revision(&id,1)?.metadata.abstract_text.unwrap();
        assert_eq!(hash(source.as_bytes().get(..6).unwrap()),record.sources[0].text_sha256);
        assert_eq!(recovered.search("Evidence")?.len(),1);
        // Old manifests keep byte serialization identical: no new null field.
        assert!(!serde_json::to_string(&before)?.contains("\"evidence\""));
        Ok(())
    }

    #[test]
    fn attachment_evidence_requires_separate_authority_and_preserves_exact_locator()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("library");
        let mut lib=Library::open(&root)?;
        let id=lib.create("Attachment evidence")?;
        let original=td.path().join("source.txt");
        fs::write(&original,"first line\nreviewed data\nlast line")?;
        lib.add_attachment(&id,&original)?;
        let m=lib.load(&id)?;
        let a=&m.attachments[0];
        let selected=AgentSourceSelection{unit_id:id.clone(),revision:m.revision,
            locator:AgentSourceLocator::AttachmentUtf8{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone()},
            offset:11,length:13};
        let reader=LibraryReader::open(&root)?;
        let snap=reader.capture_agent_source_exact(&selected,None,None)?;
        let call=|lib:&mut Library,allow|lib.add_reviewed_evidence_note(&id,m.revision,&snap.manifest_fingerprint,
            "Observed value",&[snap.clone()],"Independent verification needed",None,None,allow);
        assert!(call(&mut lib,false).is_err());
        assert_eq!(lib.load(&id)?,m);
        call(&mut lib,true)?;
        let receipt=lib.load(&id)?.notes[0].evidence.clone().unwrap();
        assert_eq!(receipt.sources[0].selection,selected);
        assert_eq!(receipt.sources[0].text_sha256,hash(b"reviewed data"));
        assert_eq!(lib.load(&id)?.attachments,m.attachments);
        Ok(())
    }
    #[test]
    fn guarded_evidence_writer_selected_scope_and_corruption()->Result<()>{
        use std::sync::atomic::{AtomicUsize,Ordering};
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");let mut lib=Library::open(&root)?;
        let target=lib.create("Target")?;
        let source=lib.create("Source")?;lib.add_note(&source,"Stored immutable quote")?;
        let m=lib.load(&source)?;let note=m.notes[0].clone();
        let reader=LibraryReader::open(&root)?;
        let ids=BTreeSet::from([target.clone(),source.clone()]);
        let narrow=BTreeSet::from([target.clone()]);
        let s=AgentSourceSelection{unit_id:source.clone(),revision:m.revision,locator:AgentSourceLocator::Note{note_id:note.id},offset:0,length:6};
        assert!(reader.capture_evidence_note_source_exact(&s,Some(&narrow),None).is_err());
        let snapshot=reader.capture_evidence_note_source_exact(&s,Some(&ids),None)?;
        let fp=reader.evidence_target_fingerprint_exact(&target,1,Some(&ids),None)?;
        let before=lib.load(&target)?;
        assert!(lib.add_reviewed_evidence_note_guarded(&target,1,&fp,"Analysis",&[snapshot.clone()],"Uncertain",Some(&narrow),None,false,&||true).is_err());
        let checks=AtomicUsize::new(0);
        assert!(lib.add_reviewed_evidence_note_guarded(&target,1,&fp,"Analysis",&[snapshot.clone()],"Uncertain",Some(&ids),None,false,&||checks.fetch_add(1,Ordering::SeqCst)<2).is_err());
        assert_eq!(lib.load(&target)?,before);
        let packed=lib.unit_path(&source)?.join(unit_pack::UNIT_META_FILE);
        let raw=fs::read(&packed)?;let mut damaged=raw.clone();let i=damaged.len()/2;damaged[i]^=1;
        fs::write(&packed,damaged)?;
        assert!(reader.capture_evidence_note_source_exact(&s,Some(&ids),None).is_err());
        assert!(lib.add_reviewed_evidence_note_guarded(&target,1,&fp,"Analysis",&[snapshot.clone()],"Uncertain",Some(&ids),None,false,&||true).is_err());
        assert_eq!(lib.load(&target)?,before);
        fs::write(&packed,&raw)?;
        let staged=lib.unit_path(&target)?.join(".pack-staging").join("notes");
        let late=std::sync::atomic::AtomicBool::new(false);
        let late_guard=||{
            if !late.load(Ordering::SeqCst)&&fs::read_dir(&staged).is_ok_and(|entries|
                entries.filter_map(|e|e.ok()).any(|e|e.path().extension().is_some_and(|x|x=="md"))){
                late.store(true,Ordering::SeqCst);
                let mut changed=raw.clone();changed[i]^=1;fs::write(&packed,changed).unwrap();
            }
            true
        };
        assert!(lib.add_reviewed_evidence_note_guarded(&target,1,&fp,"Analysis",&[snapshot.clone()],"Uncertain",Some(&ids),None,false,&late_guard).is_err());
        assert!(late.load(Ordering::SeqCst),"tamper happened only after staged note was visible");
        assert_eq!(lib.load(&target)?,before);
        assert!(!fs::read_dir(&staged).unwrap().filter_map(|e|e.ok()).any(|e|e.path().extension().is_some_and(|x|x=="md")));
        fs::write(&packed,raw)?;
        let added=lib.add_reviewed_evidence_note_guarded(&target,1,&fp,"Analysis",&[snapshot],"Uncertain",Some(&ids),None,false,&||true)?;
        assert_eq!(lib.load(&target)?.notes[0].id,added);
        assert_eq!(reader.verify_evidence_note_exact(&target,2,&added,Some(&ids),None,false,false)?.sources[0].status,"verified");
        Ok(())
    }

    #[test]
    fn one_retained_quote_current_scope_tamper_and_late_drift()->Result<()>{
        use std::sync::atomic::{AtomicUsize,Ordering};
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");let mut lib=Library::open(&root)?;
        let collection=lib.create_collection(0,"Approved",None)?;
        let key=collection_membership_key(&collection)?;
        let target=lib.create_with_metadata("Target",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let source=lib.create_with_metadata("Source",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let quoted="Original 甲乙 evidence";
        lib.add_note(&source,&format!("PREFIX {quoted} SUFFIX"))?;
        let source_before=lib.load(&source)?;
        let source_note=source_before.notes[0].id.clone();
        let selection=AgentSourceSelection{unit_id:source.clone(),revision:source_before.revision,locator:AgentSourceLocator::Note{note_id:source_note.clone()},offset:7,length:quoted.len() as u32};
        let reader=LibraryReader::open(&root)?;
        let snap=reader.capture_evidence_note_source_exact(&selection,None,None)?;
        let fp=reader.evidence_target_fingerprint_exact(&target,1,None,None)?;
        let note_id=lib.add_reviewed_evidence_note(&target,1,&fp,"Analysis",&[snap.clone()],"Uncertain",None,None,false)?;
        let target_before=lib.load(&target)?;
        let note_sha=target_before.notes[0].sha256.clone();
        lib.update_note(&source,&source_note,"Current replacement")?;
        let ids=BTreeSet::from([target.clone(),source.clone()]);let narrow=BTreeSet::from([target.clone()]);let keys=BTreeSet::from([key]);
        let read=|approved,live_keys,guard:&dyn Fn()->bool|reader.read_evidence_receipt_quote_exact(&target,2,&note_id,&note_sha,0,&snap.manifest_fingerprint,&snap.text_sha256,approved,live_keys,guard);
        let actual=read(Some(&ids),None,&||true)?;
        assert_eq!(actual.0,snap);assert_eq!(actual.1,source_before.revision+1);
        assert_eq!(actual,read(Some(&ids),Some(&keys),&||true)?);
        assert!(read(Some(&narrow),None,&||true).is_err());
        assert!(read(Some(&narrow),Some(&keys),&||true).is_err());
        assert!(read(Some(&ids),None,&||false).is_err());
        assert!(reader.read_evidence_receipt_quote_exact(&target,2,&note_id,&note_sha,1,&snap.manifest_fingerprint,&snap.text_sha256,None,None,&||true).is_err());
        let packed=lib.unit_path(&source)?.join(unit_pack::UNIT_META_FILE);
        let raw=fs::read(&packed)?;let mut damaged=raw.clone();let i=damaged.len()/2;damaged[i]^=1;
        fs::write(&packed,damaged)?;assert!(read(Some(&ids),None,&||true).is_err());fs::write(&packed,raw)?;
        assert_eq!(read(Some(&ids),None,&||true)?.0,snap);
        // Inject a source edit only after the selected live source witness
        // was captured, at the guard immediately before historical read.
        let lib=std::sync::Mutex::new(lib);let checks=AtomicUsize::new(0);
        let drift=||{
            if checks.fetch_add(1,Ordering::SeqCst)==2{lib.lock().unwrap().add_note(&source,"Late independent owner revision").unwrap();}
            true
        };
        assert!(read(Some(&ids),None,&drift).is_err(),"late current source revision must deny");
        assert!(checks.load(Ordering::SeqCst)>=3);
        let mut lib=lib.into_inner().unwrap();
        assert_eq!(lib.load(&target)?,target_before);
        let source_now=lib.load(&source)?;assert_eq!(source_now.revision,source_before.revision+2);
        let source_rev=source_now.revision;
        lib.set_collection_membership(&source,source_rev,&collection,false)?;
        assert!(read(Some(&ids),Some(&keys),&||true).is_err());
        assert!(read(Some(&ids),None,&||true).is_ok(),"selected-only independent current grant");
        lib.delete(&source)?;
        assert!(read(Some(&ids),None,&||true).is_err());
        assert_eq!(target_before,lib.load(&target)?);
        Ok(())
    }

}
