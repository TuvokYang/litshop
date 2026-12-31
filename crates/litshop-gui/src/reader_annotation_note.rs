//! Explicit PDF annotation selection -> independently stored structured note.
//! The preview is local, bounded, and revalidated by the sole writer before
//! publication. Nothing writes to the source PDF or its display delta.
use super::*;
use crate::{design_system as ds, owned_dialog::{self,DialogOwner,DialogSpec}};
use litshop_pdf::notes::{BlockContent,Inline,NoteBlock,NoteDocument,SourceLink};

const MAX_SELECTION:usize=32;
const MAX_TEXT_BYTES:usize=256*1024;
#[derive(Clone)]
struct Review {
    root:PathBuf,
    source:reader::Source,
    serial:u64,
    revision:u64,
    pages:u32,
    annotations:Vec<litshop_core::Annotation>,
}
fn source_label(source:&reader::Source,a:&litshop_core::Annotation)->String{
    a.page.and_then(|p|p.checked_add(1)).map(|p|format!("{} · {} {p}",source.display_name,crate::i18n::text("text-page")))
        .unwrap_or_else(||source.display_name.clone())
}
fn build_note(review:&Review,title:&str)->Result<NoteDocument>{
    anyhow::ensure!(!title.trim().is_empty()&&title.len()<=512,crate::i18n::text("reader.annotation-note.title-error"));
    anyhow::ensure!((1..=MAX_SELECTION).contains(&review.annotations.len()),crate::i18n::text("reader.annotation-note.selection-error"));
    let mut notes=NoteDocument::new(title.trim().to_owned());
    notes.revision=1;
    let mut count=0usize;
    for a in &review.annotations{
        count=count.checked_add(a.text.len()).and_then(|n|n.checked_add(a.comment.len())).context("annotation text limit")?;
        anyhow::ensure!(count<=MAX_TEXT_BYTES,crate::i18n::text("reader.annotation-note.selection-error"));
        anyhow::ensure!(a.page.is_none_or(|p|p<review.pages)&&reader::annotation_matches_source(&review.source,&review.source.unit_id,a),crate::i18n::text("reader.annotation.stale"));
        let mut link=SourceLink::new(review.source.unit_id.clone(),source_label(&review.source,a));
        link.attachment_id=Some(review.source.attachment_id.clone());
        link.attachment_version=Some(review.source.attachment_version);
        link.delta_id=review.source.delta_id.clone();
        link.annotation_id=Some(a.id.clone());
        link.unit_revision=Some(review.revision);
        link.annotation_sha256=Some(a.sha256.clone());
        link.source_sha256=Some(review.source.sha256.clone());
        link.page=a.page.and_then(|p|p.checked_add(1));
        if a.anchor.get("coordinate_space").and_then(|v|v.as_str())==Some("normalized-visible-top-left-v1"){
            if let (Some(page),Some(rect))=(link.page,reader::rect_from_anchor(&a.anchor)){
                link.anchor=Some(litshop_pdf::PdfAnchor{page,rect,rects:reader::rects_from_anchor(&a.anchor),
                    quote:(!a.text.is_empty()).then(||a.text.clone()),prefix:None,suffix:None});
            }
        }
        if !a.text.trim().is_empty(){
            notes.blocks.push(NoteBlock::new(BlockContent::Quote{content:vec![Inline::Text{text:a.text.clone()}],source:Some(link.clone())}));
            if !a.comment.trim().is_empty(){notes.blocks.push(NoteBlock::paragraph(a.comment.clone()));}
        }else if !a.comment.trim().is_empty(){
            notes.blocks.push(NoteBlock::new(BlockContent::Paragraph{content:vec![Inline::Text{text:a.comment.clone()},Inline::Text{text:" ".into()},Inline::Citation{source:link}]}));
        }else{
            // Region/page evidence without textual content is an exact linked
            // reference, not an empty quote or fabricated excerpt.
            notes.blocks.push(NoteBlock::new(BlockContent::Reference{source:link}));
        }
    }
    notes.validate()?;
    Ok(notes)
}
fn preview_text(text:&str)->String{
    // Keep meaningful line breaks, escape invisible controls/bidi overrides.
    // The complete bounded text is reviewed, never ellipsized.
    let mut shown=String::with_capacity(text.len());
    for ch in text.chars(){
        if ch=='\n'{shown.push(ch);}
        else if ch.is_control()||matches!(ch,'\u{202A}'..='\u{202E}'|'\u{2066}'..='\u{2069}'|'\u{200E}'|'\u{200F}'){
            shown.extend(ch.escape_default());
        }else{shown.push(ch);}
    }
    shown
}
struct AnnotationNoteDialog{owner:DialogOwner<Workbench>,review:Review,title:Entity<InputState>,error:Option<String>}
impl AnnotationNoteDialog{
    fn save(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let review=self.review.clone();let title=self.title.read(cx).value().to_string();
        let result=self.owner.update_entity(cx,move|this,cx|this.commit_annotation_note(review,&title,cx)).and_then(|r|r);
        match result{Ok(())=>window.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()}),Err(e)=>{self.error=Some(format!("{e:#}"));cx.notify();}}
    }
}
impl Render for AnnotationNoteDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().p_3().gap_2()
            .child(div().flex().items_center().gap_2()
                .child(ds::icon("note",ds::ACCENT,20.))
                .child(div().flex_1().truncate().text_sm().child(display_untrusted(&self.review.source.display_name,160)))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(self.review.annotations.len().to_string())))
            .child(Input::new(&self.title).w_full())
            .child(div().id("annotation-note-preview").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(self.review.annotations.iter().enumerate().map(|(i,a)|{
                    let label=source_label(&self.review.source,a);
                    div().id(("annotation-note-preview-row",i)).flex().flex_col().gap_1().px_2().py_2().border_b_1().border_color(rgb(ds::LINE))
                        .child(div().flex().items_center().gap_1().text_xs().text_color(rgb(ds::MUTED))
                            .child(ds::state_icon(reader::AnnotationStyle::from_kind(&a.kind).icon(),reader::annotation_color(a).unwrap_or(ds::MUTED),15.))
                            .child(div().flex_1().min_w_0().truncate().child(display_untrusted(&label,160))))
                        .children((!a.text.trim().is_empty()).then(||div().text_sm().child(preview_text(&a.text))))
                        .children((!a.comment.trim().is_empty()).then(||div().text_sm().text_color(rgb(ds::MUTED)).child(preview_text(&a.comment))))
                })))
            .children(self.error.as_ref().map(|err|div().text_xs().text_color(rgb(ds::DANGER)).child(display_untrusted(err,512))))
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2().pt_2().border_t_1().border_color(rgb(ds::LINE))
                .child(ds::dialog_button("annotation-note-cancel",crate::i18n::action("pdf.external.cancel")).on_click(cx.listener(|_,_,w,cx|w.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()}))))
                .child(ds::dialog_button("annotation-note-save",crate::i18n::selected(crate::i18n::action("reader.annotation-note.save"),true)).on_click(cx.listener(|this,_,w,cx|this.save(w,cx)))))
    }
}
impl Workbench{
    pub(super) fn toggle_annotation_note(&mut self,serial:u64,id:String,sha:String,cx:&mut Context<Self>){
        let Some(r)=self.reader.as_mut().filter(|r|r.open_serial==serial)else{return;};
        if r.sidebar_ann_selected.get(&id)==Some(&sha){r.sidebar_ann_selected.remove(&id);}
        else if r.sidebar_ann_selected.len()<MAX_SELECTION{r.sidebar_ann_selected.insert(id,sha);}
        cx.notify();
    }
    pub(super) fn open_annotation_note(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        let r=self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading&&!r.region_loading&&!r.exporting&&self.job.is_none(),crate::i18n::text("pdf.external.busy"));
        let m=self.item.as_ref().context(crate::i18n::text("reader.annotation.stale"))?;
        anyhow::ensure!(reader::current_annotation_source(&r.source,m),crate::i18n::text("reader.annotation.stale"));
        let mut annotations=m.annotations.iter().filter(|a|r.sidebar_ann_selected.get(&a.id)==Some(&a.sha256)&&reader::annotation_matches_source(&r.source,&m.id,a)).cloned().collect::<Vec<_>>();
        anyhow::ensure!(annotations.len()==r.sidebar_ann_selected.len()&&!annotations.is_empty(),crate::i18n::text("reader.annotation.stale"));
        annotations.sort_by_key(|a|(a.page,a.id.clone()));
        let review=Review{root:self.root.clone(),source:r.source.clone(),serial:r.open_serial,revision:m.revision,pages:r.pages,annotations};
        let initial_title=crate::i18n::text("reader.annotation-note.title").to_owned();
        // Validate every selected locator/text budget before displaying the
        // preview; the owned window contains all bounded quote/comment text.
        let _=build_note(&review,&initial_title)?;
        // Fit short reviews rather than leaving a large empty modal. Long
        // selections retain the same footer and scroll in the preview region.
        let visual_lines=|text:&str|if text.trim().is_empty(){0}else{text.lines().map(|line|line.chars().count().div_ceil(72).max(1)).sum::<usize>()};
        let rows=review.annotations.iter().map(|a|40+20*(visual_lines(&a.text)+visual_lines(&a.comment))).sum::<usize>();
        let height=(132+rows).clamp(300,580) as f32;
        owned_dialog::open(window,cx,DialogSpec::new(crate::i18n::text("reader.annotation-note.title"),580.,height).min_size(420.,300.),move|owner,w,cx|{
            let title=cx.new(|cx|InputState::new(w,cx).default_value(initial_title).placeholder(crate::i18n::text("reader.annotation-note.title")));
            AnnotationNoteDialog{owner,review,title,error:None}
        })?;
        Ok(())
    }
    fn commit_annotation_note(&mut self,review:Review,title:&str,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(self.root==review.root&&self.job.is_none()&&self.reader.as_ref().is_some_and(|r|r.open_serial==review.serial&&r.source_matches(&review.source)&&!r.exporting&&!r.loading
            &&r.sidebar_ann_selected.len()==review.annotations.len()&&review.annotations.iter().all(|a|r.sidebar_ann_selected.get(&a.id)==Some(&a.sha256))),crate::i18n::text("reader.annotation.stale"));
        let doc=build_note(&review,title)?;
        self.start_job(crate::i18n::text("reader.annotation-note.title"),false,move|lib,_|{
            let m=lib.load(&review.source.unit_id)?;
            anyhow::ensure!(m.revision==review.revision&&reader::current_annotation_source(&review.source,&m),crate::i18n::text("reader.annotation.stale"));
            lib.verify_annotation_selection(&review.source.unit_id,review.revision,&review.annotations)?;
            // Exact source file body is checked, not only its manifest entry.
            if let Some(delta)=review.source.delta_id.as_ref(){let _=lib.verified_delta_path(&review.source.unit_id,delta)?;}
            else{let _=lib.verified_attachment_path(&review.source.unit_id,&review.source.attachment_id)?;}
            let md=doc.to_markdown()?;let value=serde_json::to_value(&doc)?;
            lib.add_structured_note(&review.source.unit_id,&value,&md,&[])?;
            Ok(jobs::Outcome{message:crate::i18n::text("reader-label.note.saved-result").into(),clear_annotation_note_selection:Some(review.serial),..Default::default()})
        },cx)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn selected_annotation_note_roundtrips_exact_receipt_and_independent_unit()->Result<()>{
        assert_eq!(preview_text("a\nb\u{202e}c"),"a\nb\\u{202e}c");
        let tmp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=tmp.path().join("library");let mut lib=Library::open(&root)?;
        let id=lib.create("Annotation evidence fixture")?;
        let pdf=tmp.path().join("fixture.pdf");
        let bytes=b"%PDF-1.4\n% immutable synthetic PDF fixture\n%%EOF\n";
        std::fs::write(&pdf,bytes)?;
        lib.add_attachment(&id,&pdf)?;
        let attachment=lib.load(&id)?.attachments[0].clone();
        let input=|text:&str,comment:&str,page:u32|litshop_core::AnnotationInput{attachment_id:attachment.id.clone(),kind:"highlight".into(),text:text.into(),comment:comment.into(),page:Some(page),timestamp_ms:None,
            anchor:serde_json::json!({"coordinate_space":"normalized-visible-top-left-v1","rect":[0.1,0.2,0.4,0.3],"rects":[[0.1,0.2,0.4,0.3]],"delta_id":null}),color:Some("#FFFF00".into())};
        lib.add_annotation(&id,input("甲 exact quotation","owner comment",0))?;
        lib.add_annotation(&id,input("unselected secret","not selected",1))?;
        lib.add_annotation(&id,input("","",2))?;
        let before=lib.load(&id)?;
        let selected=vec![before.annotations[0].clone(),before.annotations[2].clone()];
        let source=reader::Source{unit_id:id.clone(),attachment_id:attachment.id.clone(),attachment_version:attachment.version,delta_id:None,path:pdf.clone(),display_name:"fixture.pdf".into(),sha256:attachment.sha256.clone(),bytes:attachment.size};
        let review=Review{root:root.clone(),source,serial:1,revision:before.revision,pages:3,annotations:selected.clone()};
        lib.verify_annotation_selection(&id,before.revision,&selected)?;
        let doc=build_note(&review,"Selected evidence")?;
        assert_eq!(doc.blocks.len(),3);assert_eq!(doc.references().len(),2);
        let markdown=doc.to_markdown()?;
        assert!(markdown.contains("甲 exact quotation")&&markdown.contains("owner comment")&&!markdown.contains("unselected secret"));
        for (_,link) in doc.references(){
            assert_eq!(link.unit_revision,Some(before.revision));
            assert_eq!(link.source_sha256.as_ref(),Some(&attachment.sha256));
            let uri=link.to_uri()?;
            let parsed=SourceLink::from_uri(&uri,link.label.clone())?;
            assert_eq!(parsed.annotation_sha256,link.annotation_sha256);
            assert_eq!(parsed.unit_revision,link.unit_revision);
            assert_eq!(parsed.source_sha256,link.source_sha256);
            assert!(SourceLink::from_uri(&uri.replace(&format!("&source_sha256={}",attachment.sha256),""),link.label.clone()).is_err());
        }
        assert_eq!(NoteDocument::from_markdown_lossless(&doc.to_markdown_lossless()?)?,doc);
        let note=lib.add_structured_note(&id,&serde_json::to_value(&doc)?,&markdown,&[])?;
        assert!(lib.verify_annotation_selection(&id,before.revision,&selected).is_err());
        assert!(lib.verify_historical_annotation_receipt(&id,before.revision,&selected[0].id,&"0".repeat(64)).is_err());
        lib.update_annotation(&id,&selected[0].id,input("changed text","changed comment",0))?;
        assert_eq!(lib.verify_historical_annotation_receipt(&id,before.revision,&selected[0].id,&selected[0].sha256)?,selected[0]);
        assert_eq!(std::fs::read(lib.verified_attachment_path(&id,&attachment.id)?)?,bytes);
        assert_eq!(std::fs::read(&pdf)?,bytes);
        let package=tmp.path().join("evidence.lit");lib.export_lit(&id,&package)?;
        let mut recovered=Library::open(&tmp.path().join("recovered"))?;
        assert_eq!(recovered.import_lit(&package)?,id);recovered.rebuild_index()?;recovered.verify_unit(&id)?;
        let actual:NoteDocument=serde_json::from_value(recovered.load_note_document(&id,&note)?.unwrap())?;
        assert_eq!(actual,doc);
        assert_eq!(recovered.verify_historical_annotation_receipt(&id,before.revision,&selected[0].id,&selected[0].sha256)?,selected[0]);
        assert_eq!(std::fs::read(recovered.verified_attachment_path(&id,&attachment.id)?)?,bytes);
        Ok(())
    }
}
