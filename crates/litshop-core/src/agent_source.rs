//! Verified excerpts for a native Agent work window. No path or implicit
//! access grant leaves the library owner. User chooses which excerpt to send.
use super::*;
const MAX_AGENT_TEXT:usize=480*1024;
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum AgentSourceLocator{
    Title,Abstract,Note{note_id:String},Annotation{annotation_id:String,comment:bool},
    AttachmentUtf8{attachment_id:String,version:u64,sha256:String}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct AgentSourceSelection{pub unit_id:String,pub revision:u64,pub locator:AgentSourceLocator,pub offset:u64,pub length:u32}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct AgentSourceSnapshot{pub selection:AgentSourceSelection,pub manifest_fingerprint:String,pub text_sha256:String,pub text:String}
fn sha(b:&[u8])->String{hex::encode(Sha256::digest(b))}
fn fingerprint(m:&UnitManifest)->Result<String>{Ok(sha(&unit_pack::serialize_manifest(m)?))}
impl LibraryReader{
    /// Native owner-only helper for independently parsing exact source bytes.
    /// The caller must project/redact the returned manifest and keep both
    /// manifest and original bytes local. It is not an Agent wire DTO.
    ///
    /// Verify the entire bounded original on one file handle; never use the
    /// disposable text/index projection as evidence. If an OCR correction page
    /// is requested, verify that authoritative correction's immutable resource
    /// and binding to the exact PDF at the same revision. The caller must also
    /// verify the page ordinal against a fresh PDF parse before presenting it.
    pub fn capture_agent_attachment_original_exact(
        &self, id:&str, revision:u64, attachment_id:&str, version:u64, source_sha:&str,
        correction_page:Option<u32>, approved:Option<&BTreeSet<String>>, keys:Option<&BTreeSet<String>>,
    )->Result<(UnitManifest,String,Vec<u8>,Option<(String,u64,String)>)>{
        const MAX_NATIVE_ORIGINAL:u64=64*1024*1024;
        validate_id(attachment_id)?;
        ensure!(version>0&&source_sha.len()==64&&source_sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
            &&correction_page.is_none_or(|p|p>0), "invalid native attachment identity");
        let expected=[(id.to_owned(),revision)];
        let m=self.load_many_exact(&expected,approved,keys)?.pop().context("native attachment unit unavailable")?;
        ensure!(!m.deleted&&m.id==id&&m.revision==revision,"native attachment unit changed");
        let a=m.attachments.iter().find(|a|a.id==attachment_id).context("native attachment unavailable")?;
        ensure!(a.version==version&&a.sha256==source_sha&&a.size<=MAX_NATIVE_ORIGINAL,"source identity or native parse budget differs");
        validate_stored(&a.stored_file(),"attachments/")?;
        checked_dir(&self.root)?;
        let units=self.root.join("units");checked_dir(&units)?;
        let unit=units.join(id);
        let file=checked_file(&unit,&a.relative_path)?;
        let md=fs::symlink_metadata(&file)?;reject_reparse(&md)?;
        let before=index::stat_identity_metadata(&file,&md,false)?;
        let mut opened=File::open(&file)?;
        let md=opened.metadata()?;reject_reparse(&md)?;
        ensure!(md.len()==a.size&&index::stat_identity_metadata(&file,&md,false)?==before,"native attachment source changed before read");
        let mut bytes=Vec::with_capacity(usize::try_from(a.size)?);
        (&mut opened).take(a.size+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64==a.size&&sha(&bytes)==a.sha256,"native attachment source checksum differs");
        let correction=if let Some(page)=correction_page.filter(|_|a.media_type=="application/pdf"){
            m.ocr_corrections.iter().find(|c|c.attachment_id==attachment_id&&c.attachment_version==version&&c.page==page)
                .map(|c|->Result<_>{
                    ensure!(c.source_sha256==source_sha,"OCR correction source differs");
                    ocr_corrections::verify_correction_record_unit(&unit,c)?;
                    Ok((c.corrected_text.clone(),c.revision,c.sha256.clone()))
                }).transpose()?
        }else{None};
        let fp=fingerprint(&m)?;
        let late=self.load_many_exact(&expected,approved,keys)?.pop().context("native attachment unit disappeared")?;
        ensure!(late==m&&fingerprint(&late)?==fp,"native attachment authority changed during read");
        checked_dir(&units)?;
        ensure!(checked_file(&unit,&a.relative_path)?==file,"native attachment path changed during read");
        let md=fs::symlink_metadata(&file)?;reject_reparse(&md)?;
        let opened_md=opened.metadata()?;reject_reparse(&opened_md)?;
        ensure!(index::stat_identity_metadata(&file,&md,false)?==before&&index::stat_identity_metadata(&file,&opened_md,false)?==before,"native attachment file changed before release");
        if let Some(page)=correction_page.filter(|_|a.media_type=="application/pdf"){
            if let Some(c)=m.ocr_corrections.iter().find(|c|c.attachment_id==attachment_id&&c.attachment_version==version&&c.page==page){
                ocr_corrections::verify_correction_record_unit(&unit,c)?;
            }
        }
        Ok((m,fp,bytes,correction))
    }
    /// Owner-only bounded plaintext evidence. Scan the entire authoritative
    /// original (including bytes outside the selected range) for SHA-256 and
    /// UTF-8 validity, retaining at most 64 KiB of requested bytes. Return
    /// the current manifest/fingerprint locally, never as an Agent wire DTO.
    /// A missing selection is an inventory-only request; None encoding
    /// status means over budget and the original was NOT verified.
    pub fn capture_agent_plaintext_stream_exact(
        &self, id:&str, revision:u64, attachment_id:&str, version:u64, source_sha:&str,
        range:Option<(u64,u32)>, approved:Option<&BTreeSet<String>>, keys:Option<&BTreeSet<String>>,
    )->Result<(UnitManifest,String,Option<bool>,Vec<u8>)>{
        const MAX_SOURCE:u64=512*1024*1024;
        const CHUNK:usize=64*1024;
        validate_id(attachment_id)?;
        ensure!(version>0&&source_sha.len()==64&&source_sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)), "invalid native attachment identity");
        let expected=[(id.to_owned(),revision)];
        let m=self.load_many_exact(&expected,approved,keys)?.pop().context("native plaintext unit unavailable")?;
        ensure!(!m.deleted&&m.id==id&&m.revision==revision,"native plaintext unit changed");
        let a=m.attachments.iter().find(|a|a.id==attachment_id).context("native plaintext attachment unavailable")?;
        let mime=a.media_type.to_ascii_lowercase();
        let name=a.file_name.to_ascii_lowercase();
        ensure!(matches!(mime.as_str(),"text/plain"|"text/markdown"|"text/x-markdown"|"text/csv"|"text/tab-separated-values")
            && !(mime=="text/plain"&&(name.ends_with(".vtt")||name.ends_with(".srt"))),"attachment is not native plaintext");
        ensure!(a.version==version&&a.sha256==source_sha,"source identity differs");
        if a.size>MAX_SOURCE{
            ensure!(range.is_none(),"native plaintext streaming budget exceeded");
            let fp=fingerprint(&m)?;
            let late=self.load_many_exact(&expected,approved,keys)?.pop().context("native plaintext unit disappeared")?;
            ensure!(late==m&&fingerprint(&late)?==fp,"native plaintext authority changed");
            return Ok((m,fp,None,Vec::new()));
        }
        let (offset,end)=match range{
            Some((offset,length))=>{
                ensure!(length>0&&length<=CHUNK as u32&&offset<=a.size,"native plaintext excerpt budget or offset differs");
                (offset,offset.checked_add(u64::from(length)).context("native plaintext excerpt overflow")?.min(a.size))
            },
            None=>(0,0),
        };
        validate_stored(&a.stored_file(),"attachments/")?;
        checked_dir(&self.root)?;
        let units=self.root.join("units");checked_dir(&units)?;
        let unit=units.join(id);
        let file=checked_file(&unit,&a.relative_path)?;
        let md=fs::symlink_metadata(&file)?;reject_reparse(&md)?;
        let before=index::stat_identity_metadata(&file,&md,false)?;
        let mut opened=File::open(&file)?;
        let md=opened.metadata()?;reject_reparse(&md)?;
        ensure!(md.len()==a.size&&index::stat_identity_metadata(&file,&md,false)?==before,"native plaintext changed before read");
        let mut bytes=Vec::with_capacity((end-offset) as usize);
        let mut hash=Sha256::new();
        let mut pos=0u64;
        // UTF-8 scalar may span chunks. Carry at most 3 incomplete bytes,
        // hash only fresh bytes, and continue checksum even on bad encoding.
        let mut buf=[0u8;CHUNK+3];
        let mut carry=0usize;
        let mut valid=true;
        while pos<a.size{
            let n=(a.size-pos).min(CHUNK as u64) as usize;
            opened.read_exact(&mut buf[carry..carry+n])?;
            let next=pos+n as u64;
            hash.update(&buf[carry..carry+n]);
            let lo=offset.max(pos);let hi=end.min(next);
            if lo<hi{bytes.extend_from_slice(&buf[carry+(lo-pos) as usize..carry+(hi-pos) as usize]);}
            if valid{
                match std::str::from_utf8(&buf[..carry+n]){
                    Ok(_)=>carry=0,
                    Err(e) if e.error_len().is_none()=>{
                        let start=e.valid_up_to();
                        let remaining=carry+n-start;
                        ensure!(remaining<=3,"unexpected UTF-8 carry");
                        buf.copy_within(start..carry+n,0);
                        carry=remaining;
                    },
                    Err(_)=>{valid=false;carry=0;}
                }
            }
            pos=next;
        }
        valid &= carry==0;
        ensure!(opened.read(&mut buf[..1])?==0&&bytes.len() as u64==end-offset&&hex::encode(hash.finalize())==source_sha,"native plaintext checksum differs");
        let fp=fingerprint(&m)?;
        let late=self.load_many_exact(&expected,approved,keys)?.pop().context("native plaintext unit disappeared")?;
        ensure!(late==m&&fingerprint(&late)?==fp,"native plaintext authority changed during read");
        checked_dir(&units)?;
        ensure!(checked_file(&unit,&a.relative_path)?==file,"native plaintext path changed during read");
        let md=fs::symlink_metadata(&file)?;reject_reparse(&md)?;
        let opened_md=opened.metadata()?;reject_reparse(&opened_md)?;
        ensure!(index::stat_identity_metadata(&file,&md,false)?==before&&index::stat_identity_metadata(&file,&opened_md,false)?==before,"native plaintext file changed before release");
        Ok((m,fp,Some(valid),bytes))
    }
    /// Read exact current revision, source scope and UTF-8 byte boundaries.
    /// Fingerprint is canonical parsed manifest representation, not raw hash.
    pub fn capture_agent_source_exact(&self,s:&AgentSourceSelection,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<AgentSourceSnapshot>{
        ensure!(s.length>0&&(s.length as usize)<=MAX_AGENT_TEXT,"agent excerpt limit");
        let expected=[(s.unit_id.clone(),s.revision)];
        let mut manifests=self.load_many_exact(&expected,approved,keys)?;let m=manifests.pop().context("agent source unavailable")?;
        let fp=fingerprint(&m)?;
        let text=match &s.locator{
            AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=>{
                let range=self.read_attachment_range_exact(&s.unit_id,s.revision,attachment_id,*version,sha256,s.offset,s.length,approved,keys)?;
                // Raw HTML/script is not promoted to a verified rendered excerpt.
                ensure!(range.resource.media_type=="text/plain","attachment is not verified plain text");
                String::from_utf8(range.bytes)?
            },
            other=>{
                let body=match other{
                    AgentSourceLocator::Title=>m.title.as_str(),
                    AgentSourceLocator::Abstract=>m.metadata.abstract_text.as_deref().context("abstract absent")?,
                    AgentSourceLocator::Note{note_id}=>{validate_id(note_id)?;m.notes.iter().find(|n|n.id==*note_id).context("note absent")?.text.as_str()},
                    AgentSourceLocator::Annotation{annotation_id,comment}=>{validate_id(annotation_id)?;let a=m.annotations.iter().find(|a|a.id==*annotation_id).context("annotation absent")?;if *comment{a.comment.as_str()}else{a.text.as_str()}},
                    _=>unreachable!()
                };
                let start=usize::try_from(s.offset)?;let end=start.checked_add(s.length as usize).context("agent range overflow")?;
                body.get(start..end).context("invalid UTF8 source boundary")?.to_owned()
            }
        };
        let mut late=self.load_many_exact(&expected,approved,keys)?;
        ensure!(fingerprint(&late.pop().context("agent source removed")?)?==fp,"agent source changed");
        Ok(AgentSourceSnapshot{selection:s.clone(),manifest_fingerprint:fp,text_sha256:sha(text.as_bytes()),text})
    }
    pub fn revalidate_agent_source_exact(&self,s:&AgentSourceSnapshot,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>)->Result<()>{
        ensure!(&self.capture_agent_source_exact(&s.selection,approved,keys)?==s,"agent source changed since review");Ok(())
    }
}
impl Library{
    /// Native owner only after an explicit reviewed proposal. Session/root
    /// binding and current source grants must be enforced by the owner.
    pub fn add_reviewed_agent_note(&mut self,id:&str,revision:u64,manifest_fingerprint:&str,text:&str)->Result<()>{
        ensure!(!text.trim().is_empty()&&text.len()<=2*1024*1024,"agent note limit");
        let m=self.load_live_for_edit(id)?;
        ensure!(m.revision==revision&&fingerprint(&m)?==manifest_fingerprint,"agent note target changed; review again");
        self.add_note(id,text)
    }
}
/// Narrow, owner-reviewed child edit boundaries. The native owner supplies
/// the exact manifest witness and immutable child checksum; no path is caller
/// supplied and original attachment bytes are never modified.
impl Library {
    fn reviewed_child_manifest(&self,id:&str,revision:u64,digest:[u8;32])->Result<UnitManifest>{
        let m=self.load_live_for_edit(id)?;
        let current:[u8;32]=Sha256::digest(serde_json::to_vec(&m)?).into();
        ensure!(m.revision==revision&&current==digest,"reviewed child manifest changed");
        Ok(m)
    }
    fn checked_reviewed_record(&self,id:&str,path:&str,hash:&str,size:u64,cap:u64)->Result<Vec<u8>>{
        ensure!(size<=cap,"reviewed child record exceeds bound");
        let unit=self.unit_path(id)?;
        // Native units keep generated records in the authoritative virtual
        // pack. This accessor verifies pack records, and uses bounded
        // containment-checked reads for legacy physical metadata.
        let bytes=read_unit_bytes(&unit,path,cap)?;
        ensure!(bytes.len() as u64==size&&sha(&bytes)==hash,"reviewed child record checksum differs");
        Ok(bytes)
    }
    /// Plain note text only: structured, resource-bearing and provenance-
    /// bound evidence notes require their independent editing workflow.
    pub fn update_reviewed_agent_note_text(&mut self,id:&str,revision:u64,digest:[u8;32],note_id:&str,note_sha:&str,text:&str,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(guard(),"reviewed note edit revoked");
        validate_id(note_id)?;
        ensure!(!text.trim().is_empty()&&text.len()<=65536&&!text.contains('\0'),"invalid reviewed note replacement");
        let m=self.reviewed_child_manifest(id,revision,digest)?;
        let note=m.notes.iter().find(|n|n.id==note_id).context("reviewed note missing")?;
        ensure!(note.sha256==note_sha&&note.document.is_none()&&note.resources.is_empty()&&note.evidence.is_none()
            &&note.text.len()<=65536&&note.text!=text,"note identity, type, or replacement unavailable");
        let bytes=self.checked_reviewed_record(id,&note.relative_path,&note.sha256,note.size,65536)?;
        ensure!(bytes==note.text.as_bytes(),"reviewed note projection differs");
        self.reviewed_child_manifest(id,revision,digest)?;
        self.update_note_guarded(id,note_id,text,guard)
    }
    /// Comment-only edit to a current annotation. Exact attachment ID,
    /// version and checksum are reviewed and physically verified; the quote,
    /// page, timestamp, geometry, kind and color are copied from the immutable
    /// existing record rather than accepted from agent arguments.
    pub fn update_reviewed_agent_annotation_comment(&mut self,id:&str,revision:u64,digest:[u8;32],annotation_id:&str,annotation_sha:&str,attachment_id:&str,attachment_version:u64,attachment_sha:&str,comment:&str,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(guard(),"reviewed annotation edit revoked");
        validate_id(annotation_id)?;validate_id(attachment_id)?;
        ensure!(!comment.trim().is_empty()&&comment.len()<=65536&&!comment.contains('\0'),"invalid reviewed annotation comment");
        let m=self.reviewed_child_manifest(id,revision,digest)?;
        let ann=m.annotations.iter().find(|a|a.id==annotation_id).context("reviewed annotation missing")?;
        ensure!(ann.sha256==annotation_sha&&ann.attachment_id==attachment_id&&ann.attachment_version==attachment_version
            &&ann.comment.len()<=65536&&ann.comment!=comment,"annotation identity or replacement differs");
        let attachment=m.attachments.iter().find(|a|a.id==attachment_id).context("reviewed attachment missing")?;
        ensure!(attachment.version==attachment_version&&attachment.sha256==attachment_sha&&attachment.size<=128*1024*1024,
            "annotation attachment version/checksum or verification budget differs");
        let record=self.checked_reviewed_record(id,&ann.relative_path,&ann.sha256,ann.size,512*1024)?;
        let mut input:AnnotationInput=serde_json::from_slice(&record)?;
        verify_annotation_projection(&input,ann)?;
        let _=self.verified_attachment_path(id,attachment_id)?;
        self.reviewed_child_manifest(id,revision,digest)?;
        input.comment=comment.to_owned();
        self.update_annotation_guarded(id,annotation_id,input,guard)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn independent_source_snapshots_and_reviewed_owner_write()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let mut lib=Library::open(&root)?;
        let a=lib.create_with_metadata("甲文献",Metadata{collections:vec!["A".into()],abstract_text:Some("甲的原始摘要".into()),..Default::default()})?;
        let b=lib.create_with_metadata("乙文献",Metadata{collections:vec!["B".into()],abstract_text:Some("乙的原始摘要".into()),..Default::default()})?;
        let reader=LibraryReader::open(&root)?;
        let sa=AgentSourceSelection{unit_id:a.clone(),revision:1,locator:AgentSourceLocator::Abstract,offset:0,length:"甲的原始摘要".len() as u32};
        let mut sb=sa.clone();sb.unit_id=b.clone();
        let aa=BTreeSet::from([a.clone()]);let bb=BTreeSet::from([b.clone()]);let ka=BTreeSet::from(["A".into()]);let kb=BTreeSet::from(["B".into()]);
        let snap_a=reader.capture_agent_source_exact(&sa,Some(&aa),Some(&ka))?;let snap_b=reader.capture_agent_source_exact(&sb,Some(&bb),Some(&kb))?;
        assert_eq!(snap_a.text,"甲的原始摘要");assert_eq!(snap_b.text,"乙的原始摘要");assert_ne!(snap_a.text_sha256,snap_b.text_sha256);
        assert!(reader.capture_agent_source_exact(&sb,Some(&aa),Some(&ka)).is_err());
        assert!(reader.capture_agent_source_exact(&sa,Some(&aa),Some(&kb)).is_err());
        let mut wrong=sa.clone();wrong.offset=1;wrong.length=3;assert!(reader.capture_agent_source_exact(&wrong,Some(&aa),Some(&ka)).is_err());
        let raw=serde_json::to_string(&snap_a)?;assert!(!raw.contains("relative_path"));assert!(!raw.contains(&root.display().to_string()));
        reader.revalidate_agent_source_exact(&snap_a,Some(&aa),Some(&ka))?;
        lib.add_reviewed_agent_note(&a,1,&snap_a.manifest_fingerprint,"Reviewed result")?;
        assert!(lib.add_reviewed_agent_note(&a,1,&snap_a.manifest_fingerprint,"Duplicate/stale").is_err());
        assert!(reader.revalidate_agent_source_exact(&snap_a,Some(&aa),Some(&ka)).is_err());
        assert_eq!(lib.load(&a)?.notes.len(),1);assert!(lib.load(&b)?.notes.is_empty());
        reader.revalidate_agent_source_exact(&snap_b,Some(&bb),Some(&kb))?;
        Ok(())
    }
}
