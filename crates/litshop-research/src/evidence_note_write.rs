//! Owner-reviewed native synthesis from exact current stored-text excerpts.
//! The model supplies fingerprints, not quotes or a prebuilt receipt.
use super::*;
use litshop_plugins::evidence_note_write_wire::{Args,Locator};
use litshop_core::{EvidenceNoteReceipt,VerifiedSourceReceipt};

#[derive(Clone)]
pub(super) struct EvidenceNoteWrite{
    target_fingerprint:String,
    text:String,
    uncertainty:String,
    sources:Vec<AgentSourceSnapshot>,
    source_titles:Vec<Value>,
}
fn selection(src:&litshop_plugins::evidence_note_write_wire::Source)->AgentSourceSelection{
    let locator=match &src.locator{
        Locator::Title=>AgentSourceLocator::Title,
        Locator::Abstract=>AgentSourceLocator::Abstract,
        Locator::Note(note_id)=>AgentSourceLocator::Note{note_id:note_id.clone()},
        Locator::Annotation{annotation_id,comment}=>AgentSourceLocator::Annotation{annotation_id:annotation_id.clone(),comment:*comment},
    };
    AgentSourceSelection{unit_id:src.id.clone(),revision:src.revision,locator,offset:src.offset,length:src.length}
}
impl EvidenceNoteWrite{
    pub(super) fn prepare(r:&LibraryReader,scope:&EffectiveScope<'_>,args:Args)->Result<Self>{
        // All known IDs are prechecked, BEFORE reading any source. Selected
        // IDs must survive independently of the optional collection filter.
        scope.ensure_id(&args.id)?;
        for src in &args.sources{scope.ensure_id(&src.id)?;}
        let target_fingerprint=r.evidence_target_fingerprint_exact(&args.id,args.expected_revision,scope.ids,scope.live_keys.as_ref())?;
        let mut sources=Vec::with_capacity(args.sources.len());
        let mut source_titles=Vec::with_capacity(args.sources.len());
        for src in &args.sources{
            let snap=r.capture_evidence_note_source_exact(&selection(src),scope.ids,scope.live_keys.as_ref())?;
            ensure!(snap.manifest_fingerprint==src.manifest_fingerprint&&snap.text_sha256==src.text_sha256,"evidence source differs from selected excerpt");
            let m=scope.load_exact(r,&[(src.id.clone(),src.revision)])?.pop().context("evidence source unavailable")?;
            ensure!(m.title.len()<=8192,"source title exceeds exact review budget");
            source_titles.push(json!({"id":m.id,"revision":m.revision,"title":m.title}));
            sources.push(snap);
        }
        let plan=Self{target_fingerprint,text:args.text,uncertainty:args.uncertainty,sources,source_titles};
        plan.revalidate(r,scope,&args.id,args.expected_revision)?;
        Ok(plan)
    }
    pub(super) fn revalidate(&self,r:&LibraryReader,scope:&EffectiveScope<'_>,id:&str,rev:u64)->Result<()>{
        scope.ensure_id(id)?;
        for src in &self.sources{scope.ensure_id(&src.selection.unit_id)?;}
        ensure!(r.evidence_target_fingerprint_exact(id,rev,scope.ids,scope.live_keys.as_ref())?==self.target_fingerprint,"evidence note target changed");
        for src in &self.sources{
            ensure!(r.capture_evidence_note_source_exact(&src.selection,scope.ids,scope.live_keys.as_ref())?==*src,"evidence source changed after review");
        }
        Ok(())
    }
    pub(super) fn review(&self)->Value{
        json!({"text":self.text,"uncertainty":self.uncertainty,"target_manifest_fingerprint":self.target_fingerprint,
            "sources":self.sources,"source_titles":self.source_titles,"sources_are_stored_text_only":true,"scientific_validity_verified":false,"pdf_geometry_verified":false})
    }
    pub(super) fn apply(&self,library:&mut Library,scope:&EffectiveScope<'_>,id:&str,rev:u64,guard:&dyn Fn()->bool)->Result<String>{
        // Core repeats the exact current source set checks under the sole
        // native writer. Receipt generation never trusts the model's bytes.
        let r=LibraryReader::open(library.root())?;
        self.revalidate(&r,scope,id,rev)?;
        ensure!(guard(),"evidence note review revoked");
        library.add_reviewed_evidence_note_guarded(id,rev,&self.target_fingerprint,&self.text,&self.sources,&self.uncertainty,scope.ids,scope.live_keys.as_ref(),false,guard)
    }
    pub(super) fn receipt(&self,m:&UnitManifest,note_id:&str)->Result<Value>{
        let hash=format!("{:x}",Sha256::digest(self.text.as_bytes()));
        let note=m.notes.iter().find(|n|n.id==note_id).context("committed evidence note unavailable")?;
        let expected=EvidenceNoteReceipt{format_version:if self.sources.iter().any(|s|s.selection.unit_id!=m.id){2}else{1},
            reviewed_note_sha256:hash.clone(),uncertainty:self.uncertainty.clone(),sources:self.sources.iter().map(|s|
                VerifiedSourceReceipt{selection:s.selection.clone(),manifest_fingerprint:s.manifest_fingerprint.clone(),text_sha256:s.text_sha256.clone()}).collect()};
        ensure!(note.text==self.text&&note.sha256==hash&&note.evidence.as_ref()==Some(&expected)&&note.document.is_none()&&note.resources.is_empty(),"committed note differs from reviewed evidence");
        Ok(json!({"id":m.id,"revision":m.revision,"note_id":note.id,"note_sha256":hash,"source_count":expected.sources.len(),"committed":true,
            "scientific_validity_verified":false,"pdf_geometry_verified":false}))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::sync::atomic::AtomicUsize;
    #[test]
    fn modal_poll_is_io_free_but_changed_project_denies_approved_commit()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("library");
        let mut lib=Library::open(&root)?;let id=lib.create("Actual source")?;
        let current=lib.load(&id)?;
        let writer=Arc::new(Mutex::new(lib));let handler_writer=writer.clone();
        let checks=Arc::new(AtomicUsize::new(0));let current_project=Arc::new(AtomicBool::new(true));
        let observed=checks.clone();let live=current_project.clone();
        let host=ResearchHost::new(root.clone(),move|request|{
            let before=observed.load(Ordering::SeqCst);
            for _ in 0..50{assert!(request.is_current());}
            assert_eq!(observed.load(Ordering::SeqCst),before,"presentation must not execute exact project guard");
            live.store(false,Ordering::Release);
            assert!(request.is_current(),"display availability cannot substitute for commit authority");
            request.apply(&mut handler_writer.lock().unwrap())
        })?;
        let granted=BTreeSet::from(["get_verified_excerpt".to_owned(),"add_evidence_note".to_owned()]);
        let lease=host.issue(host.prepare_restricted(true,"reviewed source",Some(ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([id.clone()])}),&granted)?,true)?;
        let excerpt=json!({"id":id,"expected_revision":current.revision,"kind":"title","offset":0,"length":6});
        let snap=lease.call_tool("get_verified_excerpt",&excerpt)?;
        let mut source=excerpt;source["manifest_fingerprint"]=snap["manifest_fingerprint"].clone();source["text_sha256"]=snap["text_sha256"].clone();
        let args=json!({"id":id,"expected_revision":current.revision,"text":"Review proposal","uncertainty":"Provisional","sources":[source]});
        let exact:litshop_plugins::acp::OwnedTurnGuard=Arc::new(move||{checks.fetch_add(1,Ordering::SeqCst);current_project.load(Ordering::Acquire)});
        assert!(lease.call_tool_owned_guarded_in_project("add_evidence_note",&args,Arc::new(||true),Some(exact)).is_err());
        assert_eq!(writer.lock().unwrap().load(&id)?,current,"stale project cannot commit");
        Ok(())
    }
}
