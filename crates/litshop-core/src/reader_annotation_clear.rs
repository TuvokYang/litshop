//! Exact current-PDF annotation deletion, using the same immutable revision
//! authority and post-publication projection receipt as reader markup saves.
use super::*;

/// One reviewed, exact display source. A PDF delta is a distinct source
/// from the immutable original, even when it has the same attachment ID.
#[derive(Clone,Debug)]
pub struct ReaderAnnotationClearRequest{
    pub unit_id:String,pub revision:u64,
    pub attachment_id:String,pub attachment_version:u64,pub delta_id:Option<String>,
    pub source_path:PathBuf,pub source_sha256:String,pub source_bytes:u64,
    pub reviewed_annotations:Vec<Annotation>,
}
pub struct ReaderAnnotationClearReceipt{
    pub manifest:UnitManifest,pub removed_ids:Vec<String>,
    pub projection_warning:Option<anyhow::Error>,
}
/// Shared exact display predicate for reader overlays, list and clear.
/// Unknown/malformed delta anchors never get swept into an original clear.
pub fn reader_annotation_scope_matches(annotation:&Annotation,attachment:&str,version:u64,delta:Option<&str>)->bool{
    annotation.attachment_id==attachment&&annotation.attachment_version==version&&
        match (delta,annotation.anchor.get("delta_id")){
            (None,None)|(None,Some(serde_json::Value::Null))=>true,
            (Some(id),Some(value))=>value.as_str()==Some(id),
            _=>false,
        }
}
impl ReaderAnnotationClearRequest{
    pub fn matches_source(&self,m:&UnitManifest)->bool{
        if m.deleted||m.id!=self.unit_id||m.revision!=self.revision{return false;}
        let Some(a)=m.attachments.iter().find(|a|a.id==self.attachment_id&&a.version==self.attachment_version)else{return false;};
        match &self.delta_id{
            None=>a.sha256==self.source_sha256&&a.size==self.source_bytes,
            Some(id)=>m.deltas.iter().any(|d|d.id==*id&&d.attachment_id==self.attachment_id
                &&d.attachment_version==self.attachment_version&&d.sha256==self.source_sha256&&d.size==self.source_bytes),
        }
    }
    fn matches_annotation(&self,a:&Annotation)->bool{
        reader_annotation_scope_matches(a,&self.attachment_id,self.attachment_version,self.delta_id.as_deref())
    }
    fn validate_review(&self,m:&UnitManifest)->Result<()>{
        ensure!(self.matches_source(m),"PDF annotation clear source changed");
        ensure!(m.annotations.iter().filter(|a|self.matches_annotation(a)).eq(self.reviewed_annotations.iter()),
            "PDF annotation clear reviewed set changed");
        Ok(())
    }
}
impl Library{
    /// Remove precisely all reviewed *current sidecar* annotations in one
    /// immutable revision. Original/delta files, other attachments, old
    /// revision history and embedded PDF annotation bytes stay untouched.
    /// A projection warning is distinct from a failed authority publication.
    pub fn clear_verified_reader_annotations(&mut self,request:&ReaderAnnotationClearRequest)->Result<ReaderAnnotationClearReceipt>{
        request.validate_review(&self.load_live_for_edit(&request.unit_id)?)?;
        let path=match &request.delta_id{
            Some(id)=>self.verified_delta_path(&request.unit_id,id)?,
            None=>self.verified_attachment_path(&request.unit_id,&request.attachment_id)?,
        };
        ensure!(path.as_os_str()==request.source_path.as_os_str(),"PDF annotation clear display path changed");
        let mut header=[0u8;1024];let count=File::open(&path)?.read(&mut header)?;
        ensure!(header[..count].windows(5).any(|bytes|bytes==b"%PDF-"),"Annotation clear source is not a PDF");
        let mut m=self.load_live_for_edit(&request.unit_id)?;
        request.validate_review(&m)?;
        let removed_ids=request.reviewed_annotations.iter().map(|a|a.id.clone()).collect::<Vec<_>>();
        if removed_ids.is_empty(){return Ok(ReaderAnnotationClearReceipt{manifest:m,removed_ids,projection_warning:None});}
        m.annotations.retain(|a|!request.matches_annotation(a));
        let (manifest,projection)=self.commit_revision(m)?;
        Ok(ReaderAnnotationClearReceipt{manifest,removed_ids,projection_warning:projection.err()})
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    // A complete tiny, offline, two-page PDF with one embedded annotation. Offsets/xref are derived from
    // its actual bytes rather than a mocked PDF source or a provider request.
    fn pdf(label:&str)->Vec<u8>{
        let mut data=format!("%PDF-1.4\n% {label}\n").into_bytes();
        let objects=["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> /Annots [5 0 R] >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>","<< /Type /Annot /Subtype /Text /Rect [10 10 20 20] /Contents (embedded retained) >>"];
        let mut offsets=vec![];
        for (i,o) in objects.iter().enumerate(){offsets.push(data.len());data.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n",i+1).as_bytes());}
        let xref=data.len();data.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for o in offsets{data.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());}
        data.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());data
    }
    fn request(lib:&Library,unit:&str,attachment:&Attachment,delta:Option<&Delta>)->Result<ReaderAnnotationClearRequest>{
        let m=lib.load(unit)?;
        let (source_path,source_sha256,source_bytes)=match delta{
            Some(d)=>(lib.verified_delta_path(unit,&d.id)?,d.sha256.clone(),d.size),
            None=>(lib.verified_attachment_path(unit,&attachment.id)?,attachment.sha256.clone(),attachment.size),
        };
        let delta_id=delta.map(|d|d.id.clone());
        let reviewed_annotations=m.annotations.iter().filter(|a|reader_annotation_scope_matches(a,&attachment.id,attachment.version,delta_id.as_deref())).cloned().collect();
        Ok(ReaderAnnotationClearRequest{unit_id:unit.to_owned(),revision:m.revision,attachment_id:attachment.id.clone(),attachment_version:attachment.version,delta_id,source_path,source_sha256,source_bytes,reviewed_annotations})
    }
    fn add(lib:&mut Library,unit:&str,a:&Attachment,delta:Option<&str>,text:&str,page:u32)->Result<()>{
        lib.add_annotation(unit,AnnotationInput{attachment_id:a.id.clone(),kind:"highlight".into(),text:text.into(),
            comment:String::new(),page:Some(page),timestamp_ms:None,
            anchor:serde_json::json!({"delta_id":delta,"rect":[0.1,0.2,0.4,0.5]}),color:Some("#F6CB38".into())})
    }
    fn has_hit(lib:&Library,text:&str)->Result<bool>{
        Ok(!lib.search_advanced(&SearchQuery{text:text.to_owned(),kinds:vec![SearchKind::Annotation],limit:20,..Default::default()})?.is_empty())
    }
    #[test]
    fn clear_current_pdf_is_atomic_and_preserves_delta_other_attachment_sources_and_history()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("lib");let mut lib=Library::open(&root)?;
        let unit=lib.create("Sidecar deletion fixture")?;
        let a_path=tmp.path().join("original.pdf");let b_path=tmp.path().join("other.pdf");let d_path=tmp.path().join("delta.pdf");
        let a_bytes=pdf("original");let b_bytes=pdf("other");let d_bytes=pdf("delta");
        fs::write(&a_path,&a_bytes)?;fs::write(&b_path,&b_bytes)?;fs::write(&d_path,&d_bytes)?;
        lib.add_attachment(&unit,&a_path)?;lib.add_attachment(&unit,&b_path)?;
        let a=lib.load(&unit)?.attachments[0].clone();let b=lib.load(&unit)?.attachments[1].clone();
        lib.add_delta(&unit,&a.id,&d_path)?;let d=lib.load(&unit)?.deltas[0].clone();
        add(&mut lib,&unit,&a,None,"clearfixturealpha",0)?;
        add(&mut lib,&unit,&a,None,"clearfixturebeta",1)?;
        add(&mut lib,&unit,&a,Some(&d.id),"deltafixturekeep",0)?;
        add(&mut lib,&unit,&b,None,"otherfixturekeep",0)?;
        let prior=lib.load(&unit)?;
        let plan=request(&lib,&unit,&a,None)?;
        assert_eq!(plan.reviewed_annotations.len(),2);
        assert!(has_hit(&lib,"clearfixturealpha")?);
        let mut partial=plan.clone();partial.reviewed_annotations.pop();
        assert!(lib.clear_verified_reader_annotations(&partial).is_err());
        let mut wrong=plan.clone();wrong.attachment_version+=1;
        assert!(lib.clear_verified_reader_annotations(&wrong).is_err());
        let mut wrong=plan.clone();wrong.source_path=b_path.clone();
        assert!(lib.clear_verified_reader_annotations(&wrong).is_err());
        // Same-length physical tamper must refuse before committing.
        let mut changed=a_bytes.clone();changed[11]^=1;
        fs::write(&plan.source_path,&changed)?;
        assert!(lib.clear_verified_reader_annotations(&plan).is_err());
        fs::write(&plan.source_path,&a_bytes)?;
        assert_eq!(lib.load(&unit)?.revision,prior.revision);
        let result=lib.clear_verified_reader_annotations(&plan)?;
        assert_eq!(result.manifest.revision,prior.revision+1);assert_eq!(result.removed_ids.len(),2);
        assert!(result.projection_warning.is_none());
        let kept=prior.annotations.iter().filter(|x|!plan.matches_annotation(x)).cloned().collect::<Vec<_>>();
        assert_eq!(result.manifest.annotations,kept);
        assert_eq!(result.manifest.attachments,prior.attachments);assert_eq!(result.manifest.deltas,prior.deltas);
        assert!(!has_hit(&lib,"clearfixturealpha")?);assert!(!has_hit(&lib,"clearfixturebeta")?);
        assert!(has_hit(&lib,"deltafixturekeep")?&&has_hit(&lib,"otherfixturekeep")?);
        assert_eq!(lib.load_revision(&unit,prior.revision)?.annotations,prior.annotations);
        assert_eq!(fs::read(lib.verified_attachment_path(&unit,&a.id)?)?,a_bytes);
        assert_eq!(fs::read(lib.verified_attachment_path(&unit,&b.id)?)?,b_bytes);
        assert_eq!(fs::read(lib.verified_delta_path(&unit,&d.id)?)?,d_bytes);
        assert!(lib.clear_verified_reader_annotations(&plan).is_err());
        drop(lib);
        let mut lib=Library::open(&root)?;
        assert_eq!(lib.load(&unit)?.annotations,kept);
        let empty=request(&lib,&unit,&a,None)?;
        assert!(empty.reviewed_annotations.is_empty());
        let no_op=lib.clear_verified_reader_annotations(&empty)?;
        assert!(no_op.removed_ids.is_empty());assert_eq!(no_op.manifest.revision,result.manifest.revision);
        let delta=request(&lib,&unit,&a,Some(&d))?;
        let cleared=lib.clear_verified_reader_annotations(&delta)?;
        assert_eq!(cleared.removed_ids.len(),1);assert_eq!(cleared.manifest.annotations.len(),1);
        assert_eq!(cleared.manifest.annotations[0].attachment_id,b.id);
        Ok(())
    }
    #[test]
    fn clear_receipt_survives_actual_sqlite_projection_failure_and_reopen()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("lib");let mut lib=Library::open(&root)?;
        let unit=lib.create("Clear receipt fixture")?;let file=tmp.path().join("source.pdf");
        let bytes=pdf("original");fs::write(&file,&bytes)?;lib.add_attachment(&unit,&file)?;
        let a=lib.load(&unit)?.attachments[0].clone();add(&mut lib,&unit,&a,None,"receiptfixtureclear",0)?;
        let plan=request(&lib,&unit,&a,None)?;
        lib.db.execute_batch(&format!(
            "CREATE TEMP TRIGGER reject_clear_insert BEFORE INSERT ON unit_projection
                WHEN NEW.revision>{0} BEGIN SELECT RAISE(ABORT,'clear projection test'); END;
             CREATE TEMP TRIGGER reject_clear_update BEFORE UPDATE OF revision ON unit_projection
                WHEN NEW.revision>{0} BEGIN SELECT RAISE(ABORT,'clear projection test'); END;",plan.revision))?;
        let cleared=lib.clear_verified_reader_annotations(&plan)?;
        assert!(cleared.projection_warning.is_some());assert!(cleared.manifest.annotations.is_empty());
        assert_eq!(cleared.removed_ids.len(),1);assert_eq!(cleared.manifest.revision,plan.revision+1);
        assert!(lib.load_revision(&unit,cleared.manifest.revision)?.annotations.is_empty());
        assert_eq!(fs::read(&plan.source_path)?,bytes);
        drop(lib);
        let mut lib=Library::open(&root)?;
        assert!(lib.load(&unit)?.annotations.is_empty());assert!(!has_hit(&lib,"receiptfixtureclear")?);
        assert_eq!(lib.load_revision(&unit,plan.revision)?.annotations.len(),1);
        let fresh=request(&lib,&unit,&a,None)?;assert!(lib.clear_verified_reader_annotations(&fresh)?.removed_ids.is_empty());
        Ok(())
    }
}
