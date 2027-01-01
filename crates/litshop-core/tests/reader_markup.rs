use anyhow::Result;
use litshop_core::{AnnotationInput,Library};
use std::fs;
use tempfile::tempdir;

#[test]
fn text_and_region_commit_once_then_edit_same_id_and_leave_original_untouched()->Result<()>{
    let dir=tempdir()?;
    let mut lib=Library::open(dir.path().join("library"))?;
    let unit=lib.create("PDF reader markup")?;
    let pdf=dir.path().join("paper.pdf");
    let bytes=b"%PDF-1.7\nimmutable original\n";
    fs::write(&pdf,bytes)?;
    lib.add_attachment(&unit,&pdf)?;
    let file=lib.load(&unit)?.attachments[0].clone();
    for (i,kind) in ["highlight","underline","strikeout","square"].iter().enumerate(){
        let input=AnnotationInput{
            attachment_id:file.id.clone(),kind:(*kind).into(),text:if *kind=="square"{String::new()}else{"selected quote".into()},
            comment:"".into(),page:Some(i as u32),timestamp_ms:None,
            anchor:serde_json::json!({"delta_id":null,"rect":[0.1,0.2,0.5,0.3],"rects":[[0.1,0.2,0.5,0.3]]}),
            color:Some("#F6CB38".into())};
        let check=|m:&litshop_core::UnitManifest|m.attachments[0].sha256==file.sha256;
        let id=lib.save_reader_markup(&unit,None,input.clone(),check)?;
        let after=lib.load(&unit)?;
        assert_eq!(after.annotations.len(),i+1);
        assert_eq!(lib.save_reader_markup(&unit,Some(&id),input.clone(),check)?,id);
        assert_eq!(lib.load(&unit)?.revision,after.revision);
        let mut recolor=input.clone();
        recolor.color=Some("#AA66CC".into());recolor.text="do not overwrite selected text".into();
        assert_eq!(lib.save_reader_markup(&unit,Some(&id),recolor.clone(),check)?,id);
        let after_color=lib.load(&unit)?;
        let stored=after_color.annotations.iter().find(|a|a.id==id).unwrap();
        assert_eq!(after_color.annotations.len(),i+1);
        assert_eq!(stored.kind,*kind); assert_eq!(stored.anchor,input.anchor);
        assert_eq!(stored.text,input.text); assert_eq!(stored.color,recolor.color);
        assert!(lib.save_reader_markup(&unit,Some(&id),recolor.clone(),|_|false).is_err());
        recolor.page=Some(10);
        assert!(lib.save_reader_markup(&unit,Some(&id),recolor,check).is_err());
        assert_eq!(lib.load(&unit)?.revision,after_color.revision);
    }
    assert_eq!(fs::read(lib.verified_attachment_path(&unit,&file.id)?)?,bytes);
    drop(lib);let lib=Library::open(dir.path().join("library"))?;
    assert_eq!(lib.load(&unit)?.annotations.len(),4);
    Ok(())
}

#[test]
fn verified_reader_markup_rejects_same_size_original_and_delta_tamper_before_write()->Result<()>{
    let dir=tempdir()?;
    let mut lib=Library::open(dir.path().join("library"))?;
    let unit=lib.create("Verified PDF markup")?;
    let original_path=dir.path().join("original.pdf");
    let delta_path=dir.path().join("display.pdf");
    let original=b"%PDF-1.7\noriginal-A\n";
    let display=b"%PDF-1.7\nmodified-B\n";
    fs::write(&original_path,original)?;
    fs::write(&delta_path,display)?;
    lib.add_attachment(&unit,&original_path)?;
    let attachment=lib.load(&unit)?.attachments[0].clone();
    lib.add_delta(&unit,&attachment.id,&delta_path)?;
    let before=lib.load(&unit)?;
    let delta=before.deltas[0].clone();
    let stored_original=lib.verified_attachment_path(&unit,&attachment.id)?;
    let stored_delta=lib.verified_delta_path(&unit,&delta.id)?;
    let annotations_dir=lib.unit_path(&unit)?.join("annotations");
    let count_sidecars=||->Result<usize>{
        Ok(if annotations_dir.exists(){fs::read_dir(&annotations_dir)?.count()}else{0})
    };
    let prior_count=count_sidecars()?;
    for (selected_delta,path,bytes) in [
        (None,&stored_original,original.as_slice()),
        (Some(delta.id.clone()),&stored_delta,display.as_slice()),
    ]{
        let input=AnnotationInput{attachment_id:attachment.id.clone(),kind:"highlight".into(),
            text:"quote".into(),comment:String::new(),page:Some(0),timestamp_ms:None,
            anchor:serde_json::json!({"delta_id":selected_delta,"rect":[0.1,0.2,0.5,0.3]}),
            color:Some("#F6CB38".into())};
        let check=|m:&litshop_core::UnitManifest|{
            m.attachments.iter().any(|a|a.id==attachment.id&&a.version==attachment.version
                &&a.sha256==attachment.sha256&&a.size==attachment.size)
                &&selected_delta.as_ref().is_none_or(|id|m.deltas.iter().any(|d|
                    &d.id==id&&d.sha256==delta.sha256&&d.size==delta.size
                    &&d.attachment_id==attachment.id&&d.attachment_version==attachment.version))
        };
        let mut changed=bytes.to_vec();let last=changed.len()-2;changed[last]^=1;
        assert_eq!(changed.len(),bytes.len());
        fs::write(path,&changed)?; // deliberate tamper in a new test-only unit
        assert!(check(&lib.load(&unit)?),"manifest is unchanged; actual bytes differ");
        let error=lib.save_verified_reader_markup_receipt(&unit,None,input.clone(),path,check)
            .err().expect("tampered displayed source refused");
        assert!(error.to_string().contains("checksum mismatch"));
        assert_eq!(lib.load(&unit)?.revision,before.revision);
        assert!(lib.load(&unit)?.annotations.is_empty());
        assert_eq!(count_sidecars()?,prior_count);
        assert_eq!(fs::read(path)?,changed);
        fs::write(path,bytes)?;
        // Same bytes at a different file path cannot authorize the operation.
        let alias=if selected_delta.is_some(){&delta_path}else{&original_path};
        assert!(lib.save_verified_reader_markup_receipt(&unit,None,input,alias,check).is_err());
        assert_eq!(lib.load(&unit)?.revision,before.revision);
        assert_eq!(count_sidecars()?,prior_count);
    }
    for selected_delta in [None,Some(delta.id.clone())]{
        let path=if selected_delta.is_some(){&stored_delta}else{&stored_original};
        let input=AnnotationInput{attachment_id:attachment.id.clone(),kind:"highlight".into(),
            text:"quote".into(),comment:String::new(),page:Some(0),timestamp_ms:None,
            anchor:serde_json::json!({"delta_id":selected_delta,"rect":[0.1,0.2,0.5,0.3]}),
            color:Some("#F6CB38".into())};
        let check=|m:&litshop_core::UnitManifest|
            m.attachments[0].sha256==attachment.sha256&&m.deltas[0].sha256==delta.sha256;
        let receipt=lib.save_verified_reader_markup_receipt(&unit,None,input.clone(),path,check)?;
        assert!(receipt.changed&&receipt.projection_warning.is_none());
        let saved=receipt.annotation_id;
        let mut edit=input;edit.color=Some("#112233".into());
        let edited=lib.save_verified_reader_markup_receipt(&unit,Some(&saved),edit,path,check)?;
        assert!(edited.changed&&edited.projection_warning.is_none());
        assert_eq!(edited.annotation_id,saved);
    }
    assert_eq!(lib.load(&unit)?.annotations.len(),2);
    assert_eq!(lib.load(&unit)?.revision,before.revision+4);
    assert_eq!(fs::read(stored_original)?,original);
    assert_eq!(fs::read(stored_delta)?,display);
    Ok(())
}
