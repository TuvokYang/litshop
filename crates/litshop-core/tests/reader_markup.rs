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
