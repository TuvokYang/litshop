//! Exact, version-bound selection adapters for native readers. This module
//! never starts a provider, writes a document, or reads arbitrary file paths.
use anyhow::{ensure, Result};
use litshop_core::reader_assistant::{ReaderAssistantAnchor, ReaderAssistantRect, ReaderAssistantSource};

pub(crate) const MAX_SELECTION_BYTES: usize = 16 * 1024;
pub(crate) const MAX_MARKDOWN_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Selection {
    pub source: ReaderAssistantSource,
    pub anchor: ReaderAssistantAnchor,
    pub text: String,
}

impl Selection {
    pub(crate) fn new(source: ReaderAssistantSource, anchor: ReaderAssistantAnchor, text: String) -> Result<Self> {
        source.validate()?;anchor.validate()?;
        ensure!(!text.trim().is_empty() && text.len() <= MAX_SELECTION_BYTES && !text.contains('\0'), "Selection is empty or too large");
        Ok(Self {source,anchor,text})
    }
}

/// Canonical fixed-point endpoints. The source reader and later verifier
/// must extract identical geometry rather than independently round width.
fn rect_ppm(rect: [f32;4]) -> Option<[u32;4]> {
    if !rect.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) || rect[0]>=rect[2] || rect[1]>=rect[3] {return None;}
    let q = rect.map(|v| (v as f64 * 1_000_000.0).round() as u32);
    (q[0]<q[2] && q[1]<q[3]).then_some(q)
}
pub(crate) fn pdf_rect(rect: [f32;4]) -> Option<ReaderAssistantRect> {
    let [x,y,right,bottom]=rect_ppm(rect)?;
    Some(ReaderAssistantRect{x,y,width:right-x,height:bottom-y})
}
/// Use precisely the same PPM-to-f32 conversion as capture_pdf_region.
pub(crate) fn quantized_pdf_claim_region(rect:[f32;4])->Option<[f32;4]>{
    Some(rect_ppm(rect)?.map(|v|(v as f64/1_000_000.0) as f32))
}

/// The exact owner-selected original, not an annotated PDF delta, typed text
/// guess or a union of disjoint line selections. Internal only.
pub(crate) struct PdfClaimSeed {
    pub source:litshop_research::claim_assessment::ClaimSource,
    pub quote:String,
}
pub(crate) struct PdfClaimRegion {
    root:std::path::PathBuf,
    source:crate::reader::Source,
    open_serial:u64,
    selection_token:u64,
    args:litshop_plugins::pdf_region_wire::PdfRegionArgs,
}
pub(crate) struct PdfClaimReceipt {
    region:PdfClaimRegion,
    // Compare exact bytes, including whitespace; never normalize a quote.
    quote:String,
}
fn claim_text(text:&str)->bool{
    !text.trim().is_empty()&&text.len()<=MAX_SELECTION_BYTES&&!text.contains('\0')
}
fn claim_region_eligible(r:&crate::reader::Reader)->bool{
    r.select_region&&!r.loading&&!r.region_loading&&r.drag_start.is_none()&&r.saved_markup.is_none()
        &&r.source.delta_id.is_none()&&r.page>0&&r.page<=r.pages
        &&r.selection.is_some_and(|rect|r.selection_rects.as_slice()==[rect])
}
fn original_current(root:&std::path::Path,manifest:&litshop_core::UnitManifest,source:&crate::reader::Source,revision:u64)->bool{
    manifest.revision==revision&&revision>0&&source.delta_id.is_none()
        &&crate::reader::current_annotation_source(source,manifest)
        &&manifest.attachments.iter().any(|a|{
            let mime=a.media_type.to_ascii_lowercase();
            a.id==source.attachment_id&&a.version==source.attachment_version
                &&(mime=="application/pdf"||(mime=="application/octet-stream"&&a.file_name.to_ascii_lowercase().ends_with(".pdf")))
                &&source.path==root.join("units").join(&manifest.id).join(&a.relative_path)
        })
}
/// Owned unverified request, captured from already displayed metadata only.
/// It cannot be used as claim evidence, and carries no GPUI entities or
/// native document handles across the reader worker boundary.
pub(crate) struct PdfClaimRegionRequest {
    pending:PdfClaimRegion,
}
impl PdfClaimRegionRequest {
    pub(crate) fn capture(r:&crate::reader::Reader,root:&std::path::Path,
        displayed:&litshop_core::UnitManifest)->Result<Self>{
        ensure!(claim_region_eligible(r),"Select an unsaved region of the original PDF");
        ensure!(original_current(root,displayed,&r.source,displayed.revision),"Original PDF revision changed");
        let selection=r.selection.ok_or_else(||anyhow::anyhow!("Missing claim region"))?;
        let rect=rect_ppm(selection).ok_or_else(||anyhow::anyhow!("Invalid claim region"))?;
        ensure!(Some(selection)==quantized_pdf_claim_region(selection),"Claim region was not quantized before extraction");
        let args=litshop_plugins::pdf_region_wire::PdfRegionArgs{
            id:r.source.unit_id.clone(),expected_revision:displayed.revision,
            attachment_id:r.source.attachment_id.clone(),version:r.source.attachment_version,
            sha256:r.source.sha256.clone(),page:r.page,rect_ppm:rect,
        };
        Ok(Self{pending:PdfClaimRegion{root:root.to_path_buf(),source:r.source.clone(),
            open_serial:r.open_serial,selection_token:r.selection_token,args}})
    }
    /// Called by the existing PDF reader worker before glyph extraction. The
    /// displayed revision is pinned at capture; a queued request cannot bind
    /// itself to a newer record. Full PDF bytes are verified independently by
    /// VerifiedSelectionPage before geometry is used.
    pub(crate) fn prepare(self,source:&crate::reader::Source,page:u32,rect:crate::reader::Rect,region:bool)->Result<PdfClaimRegion>{
        let pending=self.pending;
        ensure!(region&&source==&pending.source&&page==pending.args.page
            &&rect==pending.args.rect_ppm.map(|v|(v as f64/1_000_000.0) as f32),
            "PDF claim does not match the queued selection");
        ensure!(litshop_plugins::pdf_region_wire::parse(&serde_json::to_value(&pending.args)?)?==pending.args,"Invalid exact PDF source");
        let reader=litshop_core::LibraryReader::open(&pending.root)?;
        ensure!(reader.root()==pending.root.as_path(),"Claim source library changed");
        let manifest=reader.load(&pending.args.id)?;
        ensure!(original_current(reader.root(),&manifest,&pending.source,pending.args.expected_revision),"Original PDF revision changed");
        Ok(pending)
    }
}
impl PdfClaimRegion {
    fn matches(&self,r:&crate::reader::Reader)->bool{
        claim_region_eligible(r)&&self.source==r.source&&self.open_serial==r.open_serial
            &&self.selection_token==r.selection_token&&self.args.page==r.page
            &&r.selection==Some(self.args.rect_ppm.map(|v|(v as f64/1_000_000.0) as f32))
    }
    pub(crate) fn finish(self,r:&crate::reader::Reader,observed_page:u32)->Option<PdfClaimReceipt>{
        (observed_page==self.args.page&&self.matches(r)&&claim_text(&r.selected_text))
            .then(||PdfClaimReceipt{region:self,quote:r.selected_text.clone()})
    }
}
pub(crate) fn has_pdf_claim_seed(r:&crate::reader::Reader)->bool{
    r.claim_region.as_ref().is_some_and(|v|v.region.matches(r)&&claim_text(&r.selected_text)&&v.quote==r.selected_text)
}
/// Metadata-only palette projection. The owner host must match this exact
/// current source revision to the retained resident association, not merely
/// the unit ID. Do not read the filesystem in the rendering path.
pub(crate) fn pdf_claim_identity(r:&crate::reader::Reader)->Option<(&str,u64)>{
    if !has_pdf_claim_seed(r){return None}
    let receipt=r.claim_region.as_ref()?;
    Some((&receipt.region.args.id,receipt.region.args.expected_revision))
}
/// Called only by the explicit owner action, never during reader rendering.
/// Backend subsequently re-captures the same bounded original and checks the
/// exact quote digest under its independently reviewed association/actor.
pub(crate) fn pdf_claim_seed(r:&crate::reader::Reader,root:&std::path::Path)->Result<PdfClaimSeed>{
    ensure!(has_pdf_claim_seed(r),"Select and extract an exact original PDF region first");
    let receipt=r.claim_region.as_ref().ok_or_else(||anyhow::anyhow!("Missing claim extraction receipt"))?;
    let reader=litshop_core::LibraryReader::open(root)?;
    ensure!(reader.root()==receipt.region.root,"Claim source library changed");
    let manifest=reader.load(&receipt.region.args.id)?;
    ensure!(original_current(reader.root(),&manifest,&receipt.region.source,receipt.region.args.expected_revision),"Associate the current original PDF revision and extract again");
    Ok(PdfClaimSeed{source:litshop_research::claim_assessment::ClaimSource::PdfRegion{selection:receipt.region.args.clone()},quote:receipt.quote.clone()})
}
pub(crate) fn pdf_selection(r:&crate::reader::Reader)->Option<Selection> {
    if r.region_loading || r.drag_start.is_some() || r.selected_text.trim().is_empty() {return None;}
    let raw=if r.selection_rects.is_empty(){r.selection.into_iter().collect()}else{r.selection_rects.clone()};
    let rects=raw.into_iter().map(pdf_rect).collect::<Option<Vec<_>>>()?;
    if rects.is_empty() || rects.len()>256 || r.page==0 || r.page>r.pages {return None;}
    let s=&r.source;
    Selection::new(ReaderAssistantSource{unit_id:s.unit_id.clone(),attachment_id:s.attachment_id.clone(),
        attachment_version:s.attachment_version,delta_id:s.delta_id.clone(),sha256:s.sha256.clone()},
        ReaderAssistantAnchor::Pdf{page:r.page,rects},r.selected_text.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claim_ppm_is_exact_and_idempotent(){
        for input in [[0.,0.,1.,1.],[0.12345678,0.23456789,0.9876543,0.9987654],[0.99999,0.98,1.,1.]]{
            let q=rect_ppm(input).unwrap();let used=quantized_pdf_claim_region(input).unwrap();
            assert_eq!(used,q.map(|v|(v as f64/1_000_000.0) as f32));
            assert_eq!(rect_ppm(used),Some(q));assert_eq!(quantized_pdf_claim_region(used),Some(used));
        }
        for rect in [[0.0000001,0.,0.0000002,1.],[0.,0.,0.,1.],[0.9,0.2,0.1,0.8],[0.,0.,f32::NAN,1.],[0.,0.,1.1,1.]]{
            assert!(quantized_pdf_claim_region(rect).is_none());
        }
    }
    #[test]
    fn claim_seed_rechecks_original_revision_and_rejects_inexact_reader_state()->Result<()>{
        // Test the receipt's binding using an isolated ordinary library. The
        // fixture quote simulates an already observed native extraction; this
        // does not claim PDFium or provider acceptance.
        let temp=tempfile::tempdir()?;
        let mut lib=litshop_core::Library::open(temp.path().join("library"))?;
        let unit=lib.create("Fixture original")?;
        let path=temp.path().join("fixture.pdf");std::fs::write(&path,b"%PDF-1.4\nfixture")?;
        lib.add_attachment(&unit,&path)?;
        let original=lib.load(&unit)?;let a=&original.attachments[0];
        let source=crate::reader::Source{unit_id:unit.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,
            path:lib.verified_attachment_path(&unit,&a.id)?,display_name:"fixture.pdf".into(),sha256:a.sha256.clone(),bytes:a.size};
        let mut r=crate::reader::Reader::new(source,1,9);r.pages=1;r.select_region=true;
        r.selection=quantized_pdf_claim_region([0.12345678,0.2,0.7,0.9]);r.selection_rects=r.selection.into_iter().collect();r.selected_text=" A precise quote\n".into();
        // Capture must only consult the displayed metadata. A synthetic exact
        // source underneath an absent library root can be captured, but the
        // real queued worker preflight must reject it without creating files.
        let absent=temp.path().join("not-created");
        let mut absent_source=r.source.clone();
        absent_source.path=absent.join("units").join(&original.id).join(&a.relative_path);
        let mut absent_reader=crate::reader::Reader::new(absent_source,1,9);
        absent_reader.pages=1;absent_reader.select_region=true;
        absent_reader.selection=r.selection;absent_reader.selection_rects=r.selection_rects.clone();
        let absent_request=PdfClaimRegionRequest::capture(&absent_reader,&absent,&original)?;
        assert!(absent_request.prepare(&absent_reader.source,1,absent_reader.selection.unwrap(),true).is_err());
        assert!(!absent.exists());
        let request=||PdfClaimRegionRequest::capture(&r,lib.root(),&original);
        let rect=r.selection.unwrap();
        assert!(request()?.prepare(&r.source,2,rect,true).is_err());
        assert!(request()?.prepare(&r.source,1,[0.1,0.1,0.2,0.2],true).is_err());
        assert!(request()?.prepare(&r.source,1,rect,false).is_err());
        let mut wrong_source=r.source.clone();wrong_source.attachment_version+=1;
        assert!(request()?.prepare(&wrong_source,1,rect,true).is_err());
        let pending=request()?.prepare(&r.source,1,rect,true)?;
        assert!(pending.finish(&r,2).is_none());
        let pending=PdfClaimRegionRequest::capture(&r,lib.root(),&original)?
            .prepare(&r.source,r.page,r.selection.unwrap(),true)?;
        r.claim_region=pending.finish(&r,1);assert!(has_pdf_claim_seed(&r));
        assert_eq!(pdf_claim_identity(&r),Some((unit.as_str(),original.revision)));
        r.selection_rects.push([0.1,0.1,0.2,0.2]);assert!(pdf_claim_identity(&r).is_none());r.selection_rects.pop();
        let seed=pdf_claim_seed(&r,lib.root())?;assert_eq!(seed.quote,r.selected_text);
        let litshop_research::claim_assessment::ClaimSource::PdfRegion{selection}=seed.source else{panic!("wrong source kind")};
        assert_eq!(selection.expected_revision,original.revision);assert_eq!(selection.version,a.version);
        assert_eq!(selection.rect_ppm,rect_ppm(r.selection.unwrap()).unwrap());
        r.select_region=false;assert!(!has_pdf_claim_seed(&r));r.select_region=true;
        r.region_loading=true;assert!(!has_pdf_claim_seed(&r));r.region_loading=false;
        r.saved_markup=Some("saved".into());assert!(!has_pdf_claim_seed(&r));r.saved_markup=None;
        r.source.delta_id=Some("delta".into());assert!(!has_pdf_claim_seed(&r));r.source.delta_id=None;
        r.selected_text.push('x');assert!(!has_pdf_claim_seed(&r));r.selected_text.pop();
        let token=r.selection_token;r.selection_token+=1;assert!(!has_pdf_claim_seed(&r));r.selection_token=token;
        r.open_serial+=1;assert!(!has_pdf_claim_seed(&r));r.open_serial-=1;
        r.page=2;assert!(!has_pdf_claim_seed(&r));r.page=1;
        let other=litshop_core::Library::open(temp.path().join("other"))?;
        assert!(pdf_claim_seed(&r,other.root()).is_err());
        let request=PdfClaimRegionRequest::capture(&r,lib.root(),&original)?;
        lib.set_metadata(&unit,litshop_core::Metadata{publication:Some("Changed metadata".into()),..Default::default()})?;
        assert_ne!(lib.load(&unit)?.revision,original.revision);
        assert!(request.prepare(&r.source,r.page,r.selection.unwrap(),true).is_err());
        assert!(pdf_claim_seed(&r,lib.root()).is_err());
        r.clear_selection();assert!(!has_pdf_claim_seed(&r)&&r.claim_region.is_none());
        Ok(())
    }
    #[test]
    fn pdf_endpoints_stay_inside_and_reject_invalid_rectangles(){
        assert!(pdf_rect([0.,0.,1.,1.]).is_some());
        let r=pdf_rect([0.99999,0.98,1.,1.]).unwrap();
        assert_eq!(r.x+r.width,1_000_000);assert_eq!(r.y+r.height,1_000_000);
        for rect in [[0.2,0.2,0.1,0.9],[0.,0.,f32::NAN,1.],[0.,0.,1.1,1.],[0.,0.,0.,1.]]{assert!(pdf_rect(rect).is_none());}
    }
}
