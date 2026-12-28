//! Read-only receipt panel; history opens only on explicit local verification.
use super::*;
use crate::evidence_receipt_model::{receipt_key,receipt_view,verification_labels,show_source_details,ReceiptKey,ReceiptRow,ReceiptValue};

fn wrapped_receipt_text(s:&str)->Vec<String>{
    // Keep all escaped characters, including the suffix of long hashes. The
    // narrow inspector uses a conservative character-cell width.
    let visible=approval_visible(s);
    let mut rows=Vec::new();let mut line=String::new();let mut width=0;
    for c in visible.chars(){let w=if c.is_ascii(){1}else{2};if width+w>30&&!line.is_empty(){rows.push(std::mem::take(&mut line));width=0;}line.push(c);width+=w;}
    if !line.is_empty()||rows.is_empty(){rows.push(line);}rows
}
fn display_receipt_row(row:&ReceiptRow)->Div{
    let value=match &row.1{ReceiptValue::Exact(s)=>wrapped_receipt_text(s),ReceiptValue::Localized(key)=>vec![crate::i18n::text(key).into()]};
    div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(crate::i18n::text(row.0)))
        .children(value.into_iter().map(|line|div().text_xs().whitespace_normal().child(line)))
}
fn verify_receipt_on_disk(root:PathBuf,unit:&str,revision:u64,note:&litshop_core::Note)->Result<Option<Vec<&'static str>>>{
    let reader=litshop_core::LibraryReader::open(root)?;
    // Explicit local user click; Core applies historical-source and original-file budgets.
    let report=reader.verify_evidence_note_exact(unit,revision,&note.id,None,None,true,true)?;
    Ok(verification_labels(unit,revision,note,&report))
}
/// Local explicit navigation is to the *current literature*, never a
/// replacement of the recorded historical source revision.
fn local_receipt_destination(root:PathBuf,unit:&str,revision:u64,note:&litshop_core::Note,index:usize)->Result<UnitManifest>{
    let source=note.evidence.as_ref().and_then(|r|r.sources.get(index))
        .filter(|s|s.selection.unit_id!=unit).context("external source unavailable")?;
    let reader=litshop_core::LibraryReader::open(root)?;
    let current=reader.load(&source.selection.unit_id)?;
    anyhow::ensure!(current.id==source.selection.unit_id&&!current.deleted,"source unavailable");
    let expected=[(current.id.clone(),current.revision)];
    let current=reader.load_many_exact(&expected,None,None)?.pop().context("source unavailable")?;
    let report=reader.verify_evidence_note_exact(unit,revision,&note.id,None,None,true,true)?;
    let labels=verification_labels(unit,revision,note,&report).context("receipt changed")?;
    anyhow::ensure!(labels.get(index)==Some(&"note.evidence.verified"),"source unverified");
    anyhow::ensure!(reader.load_many_exact(&expected,None,None)?.pop().as_ref()==Some(&current),"source changed");
    Ok(current)
}
impl Workbench{
    fn verify_local_receipt(&mut self,key:ReceiptKey,note_id:String,cx:&mut Context<Self>){
        if self.desktop.evidence_verification_pending.is_some()||self.job.is_some()||self.desktop.evidence_receipt_open.as_ref()!=Some(&key){return;}
        let Some(item)=self.item.as_ref().filter(|i|self.selected.as_ref()==Some(&i.id)) else{return;};
        let Some(note)=item.notes.iter().find(|n|n.id==note_id) else{return;};
        if receipt_key(&item.id,item.revision,note).as_ref()!=Some(&key)||receipt_view(note).is_err(){return;}
        let root=self.root.clone();let unit=item.id.clone();let revision=item.revision;
        let local_note=note.clone();
        let epoch=self.desktop.evidence_verification_epoch;
        self.desktop.evidence_verification_pending=Some(key.clone());
        self.desktop.evidence_verification=None;
        let task=cx.background_executor().spawn(async move{
            verify_receipt_on_disk(root,&unit,revision,&local_note)
        });
        cx.spawn(async move|weak,cx|{
            let labels=task.await.ok().flatten();
            let _=weak.update(cx,|this,cx|{
                if this.desktop.evidence_verification_pending.as_ref()!=Some(&key){return;}
                this.desktop.evidence_verification_pending=None;
                let current=this.item.as_ref().filter(|i|this.selected.as_ref()==Some(&i.id))
                    .is_some_and(|i|i.notes.iter().any(|n|receipt_key(&i.id,i.revision,n).as_ref()==Some(&key)&&receipt_view(n).is_ok()));
                if current&&this.desktop.evidence_verification_epoch==epoch&&this.desktop.evidence_receipt_open.as_ref()==Some(&key){
                    this.desktop.evidence_verification=Some((key,labels));
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn open_local_receipt_source(&mut self,key:ReceiptKey,index:usize,cx:&mut Context<Self>){
        if self.desktop.evidence_receipt_open.as_ref()!=Some(&key)||self.desktop.evidence_verification_pending.is_some()||!self.guard_switch(cx){return;}
        let Some(item)=self.item.as_ref().filter(|i|self.selected.as_ref()==Some(&i.id))else{return;};
        let Some(note)=item.notes.iter().find(|n|receipt_key(&item.id,item.revision,n).as_ref()==Some(&key))else{return;};
        let verified=self.desktop.evidence_verification.as_ref().filter(|(k,_)|k==&key).and_then(|(_,labels)|labels.as_ref()).and_then(|l|l.get(index));
        if verified!=Some(&"note.evidence.verified"){return;}
        let root=self.root.clone();let unit=item.id.clone();let revision=item.revision;let note=note.clone();
        let epoch=self.desktop.evidence_verification_epoch;
        self.desktop.evidence_verification_pending=Some(key.clone());
        let task=cx.background_executor().spawn(async move{local_receipt_destination(root,&unit,revision,&note,index)});
        cx.spawn(async move|weak,cx|{
            let destination=task.await;
            let _=weak.update(cx,|this,cx|{
                if this.desktop.evidence_verification_pending.as_ref()!=Some(&key){return;}
                this.desktop.evidence_verification_pending=None;
                let current=this.item.as_ref().filter(|i|this.selected.as_ref()==Some(&i.id)).is_some_and(|i|i.notes.iter().any(|n|receipt_key(&i.id,i.revision,n).as_ref()==Some(&key)));
                if !current||this.desktop.evidence_verification_epoch!=epoch||this.desktop.evidence_receipt_open.as_ref()!=Some(&key){cx.notify();return;}
                if !this.guard_switch(cx){return;}
                let result=(||->Result<()>{
                    let destination=destination?;
                    // Native writer held by the Workbench; refuse a changed
                    // current source instead of selecting a replacement.
                    anyhow::ensure!(this.lib()?.load(&destination.id)?==destination,"source changed after verification");
                    this.select_loaded(destination)?;
                    Ok(())
                })();
                if result.is_err(){this.desktop.evidence_verification=None;}
                this.report(result.map_err(|_|anyhow!(crate::i18n::text("note.evidence.navigation-failed"))),crate::i18n::text("note.evidence.current-opened"));
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    pub(crate) fn render_evidence_receipt(&self,item:&UnitManifest,note:&litshop_core::Note,cx:&mut Context<Self>)->Option<Div>{
        note.evidence.as_ref()?;
        let Some(key)=receipt_key(&item.id,item.revision,note) else{return Some(muted(crate::i18n::text("note.evidence.invalid")));};
        let expanded=self.desktop.evidence_receipt_open.as_ref()==Some(&key);
        let id=note.id.clone();
        let guard_id=id.clone();
        let verify_id=id.clone();let verify_key=key.clone();
        let label=if expanded{"note.evidence.hide"}else{"note.evidence.show"};
        let mut panel=div().flex().flex_col().gap_1().child(div().flex().items_center().justify_between()
            .child(muted(crate::i18n::text("note.evidence.recorded")))
            .child(button(SharedString::from(format!("evidence-receipt-{id}")),crate::i18n::selected(crate::i18n::action(label),expanded)).on_click(cx.listener(move|this,_,_,cx|{
                // Reject a stale interaction if selection changed or the note
                // was edited/reset while the old button was being displayed.
                let valid=this.item.as_ref().filter(|i|this.selected.as_ref()==Some(&i.id)).and_then(|i|i.notes.iter().find(|n|n.id==guard_id).and_then(|n|receipt_key(&i.id,i.revision,n))).as_ref()==Some(&key);
                if valid{let was_open=this.desktop.evidence_receipt_open.as_ref()==Some(&key);this.desktop.invalidate_evidence_receipt();if !was_open{this.desktop.evidence_receipt_open=Some(key.clone());}cx.notify();}
            }))));
        if expanded{
            let outcome=self.desktop.evidence_verification.as_ref().filter(|(k,_)|k==&verify_key);
            let verification=outcome.and_then(|(_,labels)|labels.as_ref());
            let pending=self.desktop.evidence_verification_pending.as_ref()==Some(&verify_key);
            let status=if pending{"note.evidence.checking"}else if outcome.is_some(){if verification.is_some(){"note.evidence.checked"}else{"note.evidence.check-failed"}}else{"note.evidence.not-rechecked"};
            panel=panel.child(match receipt_view(note){
                Err(_)=>muted(crate::i18n::text("note.evidence.invalid")),
                Ok(view)=>div().flex().flex_col().gap_2().rounded_sm().border_1().border_color(rgb(BORDER)).p_2()
                    .child(div().flex().items_center().justify_between()
                        .child(muted(crate::i18n::text(status)))
                        .children((self.desktop.evidence_verification_pending.is_none()&&self.job.is_none()).then(||button(SharedString::from(format!("verify-receipt-{id}")),crate::i18n::action("note.evidence.verify")).on_click(cx.listener(move|this,_,_,cx|this.verify_local_receipt(verify_key.clone(),verify_id.clone(),cx))))))
                    .children(view.note.iter().map(display_receipt_row))
                    .children(view.sources.iter().enumerate().map(|(i,rows)|div().border_t_1().border_color(rgb(BORDER)).pt_2().flex().flex_col().gap_1()
                        .child(div().flex().items_center().justify_between().child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} {}",crate::i18n::text("note.evidence.source"),i+1))).children(verification.and_then(|labels|labels.get(i)).map(|label|muted(crate::i18n::compact(label)))))
                        .children(verification.and_then(|labels|labels.get(i).copied()).filter(|label|matches!(*label,"note.evidence.unavailable"|"note.evidence.not-requested")).map(|label|muted(crate::i18n::text(label))))
                        .children(show_source_details(note,&item.id,i,verification.and_then(|labels|labels.get(i).copied())).then(||div().flex().flex_col().gap_1().children(rows.iter().map(display_receipt_row))))
                        .children((note.evidence.as_ref().and_then(|r|r.sources.get(i)).is_some_and(|s|s.selection.unit_id!=item.id)&&
                            verification.and_then(|labels|labels.get(i).copied())==Some("note.evidence.verified")&&self.desktop.evidence_verification_pending.is_none()&&self.job.is_none()).then(||{
                                let key=receipt_key(&item.id,item.revision,note).expect("validated receipt");
                                button(SharedString::from(format!("open-receipt-source-{id}-{i}")),crate::i18n::action("note.evidence.open-current")).on_click(cx.listener(move|this,_,_,cx|this.open_local_receipt_source(key.clone(),i,cx)))
                            }))))
            });
        }
        Some(panel)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn local_verifier_uses_real_history_and_rejects_current_note_edits()->Result<()>{
        use litshop_core::{AgentSourceSelection,AgentSourceLocator,Metadata};
        let scratch=tempfile::tempdir()?;let root=scratch.path().join("library");
        let mut lib=litshop_core::Library::open(&root)?;
        let id=lib.create_with_metadata("Source title",Metadata{abstract_text:Some("exact excerpt".into()),..Default::default()})?;
        let reader=litshop_core::LibraryReader::open(&root)?;
        let selection=AgentSourceSelection{unit_id:id.clone(),revision:1,locator:AgentSourceLocator::Abstract,offset:0,length:5};
        let snapshot=reader.capture_agent_source_exact(&selection,None,None)?;
        let note_id=lib.add_reviewed_evidence_note(&id,1,&snapshot.manifest_fingerprint,"Reviewed note",std::slice::from_ref(&snapshot),"Uncertain",None,None,false)?;
        let current=reader.load(&id)?;
        let note=current.notes.iter().find(|n|n.id==note_id).unwrap();
        assert_eq!(verify_receipt_on_disk(root.clone(),&id,current.revision,note)?,Some(vec!["note.evidence.verified"]));
        // V2 note bytes are logical records in the authoritative unit pack,
        // not loose notes/<id>.md files. Corrupt the actual final commit frame.
        let packed=root.join("units").join(&id).join(litshop_core::UNIT_META_FILE);
        let original=std::fs::read(&packed)?;
        let mut damaged=original.clone();
        *damaged.last_mut().expect("packed commit frame")^=1;
        std::fs::write(&packed,damaged)?;
        let corrupt=verify_receipt_on_disk(root.clone(),&id,current.revision,note);
        std::fs::write(&packed,original)?;
        assert!(corrupt.is_err());
        // Real note edits append a revision and remove the old receipt;
        // neither the stale revision nor the new unreviewed note may verify.
        lib.update_note(&id,&note_id,"Unreviewed edit")?;
        assert!(verify_receipt_on_disk(root.clone(),&id,current.revision,note).is_err());
        let changed=reader.load(&id)?;
        let changed_note=changed.notes.iter().find(|n|n.id==note_id).unwrap();
        assert!(changed_note.evidence.is_none());
        assert!(verify_receipt_on_disk(root,&id,changed.revision,changed_note).is_err());
        Ok(())
    }
    #[test]
    fn tamper_outside_attachment_excerpt_reports_unverified_not_match()->Result<()>{
        use litshop_core::{AgentSourceSelection,AgentSourceLocator,Metadata};
        let scratch=tempfile::tempdir()?;let root=scratch.path().join("library");
        let mut lib=litshop_core::Library::open(&root)?;
        let id=lib.create_with_metadata("Source title",Metadata::default())?;
        let path=scratch.path().join("original.txt");std::fs::write(&path,b"exact excerpt suffix")?;
        lib.add_attachment(&id,&path)?;
        let before=lib.load(&id)?;let a=&before.attachments[0];
        let reader=litshop_core::LibraryReader::open(&root)?;
        let selection=AgentSourceSelection{unit_id:id.clone(),revision:before.revision,
            locator:AgentSourceLocator::AttachmentUtf8{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone()},offset:0,length:5};
        let snapshot=reader.capture_agent_source_exact(&selection,None,None)?;
        let note_id=lib.add_reviewed_evidence_note(&id,before.revision,&snapshot.manifest_fingerprint,"Reviewed note",std::slice::from_ref(&snapshot),"Uncertain",None,None,true)?;
        let current=reader.load(&id)?;let note=current.notes.iter().find(|n|n.id==note_id).unwrap();
        assert_eq!(verify_receipt_on_disk(root.clone(),&id,current.revision,note)?,Some(vec!["note.evidence.verified"]));
        let original=root.join("units").join(&id).join(&a.relative_path);
        // Synthetic fixture only; original attachment may be readonly on disk.
        let mut perms=std::fs::metadata(&original)?.permissions();
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;perms.set_mode(perms.mode()|0o200);}
        #[cfg(not(unix))] perms.set_readonly(false);
        std::fs::set_permissions(&original,perms)?;
        std::fs::write(&original,b"exact excerpt SUFFIX")?;
        assert_eq!(verify_receipt_on_disk(root,&id,current.revision,note)?,Some(vec!["note.evidence.unverified"]));
        Ok(())
    }
    #[test]
    fn external_receipt_navigation_opens_only_verified_current_literature()->Result<()>{
        use litshop_core::{AgentSourceSelection,AgentSourceLocator,Metadata};
        let td=tempfile::tempdir()?;let root=td.path().join("lib");
        let mut lib=litshop_core::Library::open(&root)?;
        let a=lib.create_with_metadata("Target",Metadata::default())?;
        let b=lib.create_with_metadata("Source",Metadata{abstract_text:Some("exact excerpt".into()),..Default::default()})?;
        let reader=litshop_core::LibraryReader::open(&root)?;
        let sel=AgentSourceSelection{unit_id:b.clone(),revision:1,locator:AgentSourceLocator::Abstract,offset:0,length:5};
        let snap=reader.capture_agent_source_exact(&sel,None,None)?;
        let fp=reader.evidence_target_fingerprint_exact(&a,1,None,None)?;
        let note_id=lib.add_reviewed_evidence_note(&a,1,&fp,"Reviewed evidence",&[snap],"Uncertain",None,None,false)?;
        let target=lib.load(&a)?;let note=target.notes.iter().find(|n|n.id==note_id).unwrap();
        let dest=local_receipt_destination(root.clone(),&a,target.revision,note,0)?;
        assert_eq!((dest.id,dest.revision),(b.clone(),1));
        // Current source can be newer; navigation doesn't rewrite the receipt.
        lib.set_metadata(&b,Metadata{abstract_text:Some("new text".into()),..Default::default()})?;
        assert_eq!(local_receipt_destination(root.clone(),&a,target.revision,note,0)?.revision,2);
        assert_eq!(lib.load(&a)?,target);
        let package=td.path().join("target.lit");lib.export_lit(&a,&package)?;
        let recovered_root=td.path().join("recovered");let mut recovered=litshop_core::Library::open(&recovered_root)?;
        recovered.import_lit(&package)?;recovered.rebuild_index()?;
        assert!(local_receipt_destination(recovered_root,&a,target.revision,note,0).is_err());
        lib.delete(&b)?;
        assert!(local_receipt_destination(root.clone(),&a,target.revision,note,0).is_err());
        lib.update_note(&a,&note_id,"Changed")?;
        assert!(local_receipt_destination(root,&a,target.revision,note,0).is_err());
        Ok(())
    }
    #[test]
    fn receipt_inspector_wraps_long_opaque_identifiers_and_controls_without_loss(){
        let s="a".repeat(64)+"\u{202e}尾\n";
        let rows=wrapped_receipt_text(&s);assert!(rows.len()>2);assert_eq!(rows.concat(),approval_visible(&s));assert!(rows.concat().contains("202E"));
    }
}
