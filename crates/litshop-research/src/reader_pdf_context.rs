//! Local native PDF document-context preparation. It does not start a model,
//! upload a file, grant reuse of a prior source, or estimate model tokens.
use anyhow::{ensure,Result};
use litshop_core::{LibraryReader,reader_assistant::ReaderAssistantSource,reader_pdf_source::ReaderPdfSourceProof};
use litshop_pdf::{PdfEngine,ReaderPdfTextPage,MAX_READER_PDF_CONTEXT_TEXT_BYTES,MAX_READER_PDF_CONTEXT_PAGES};
use litshop_plugins::execution_result_guard::ResultGuard;
use serde::Serialize;
use sha2::{Digest,Sha256};
use std::io::{self,Write};

pub const WHOLE_PDF_FILE_API_THRESHOLD_BYTES:u64=10*1024*1024;
/// Host-only capability decision, not a provider-admission receipt.
/// No whole-file route is implemented: raw PDF bytes are never sent here.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReaderPdfWholeFilePolicy{TextContextOnly,FileApiRequired}
fn whole_file_policy(bytes:u64)->ReaderPdfWholeFilePolicy{
    if bytes>WHOLE_PDF_FILE_API_THRESHOLD_BYTES{ReaderPdfWholeFilePolicy::FileApiRequired}
    else{ReaderPdfWholeFilePolicy::TextContextOnly}
}
/// All physical PDF pages' *native extractable text*, not an OCR or image
/// analysis claim. Empty/whitespace-only pages remain in order and counted.
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct ReaderPdfDocumentContext{
    pub pages:Vec<ReaderPdfTextPage>,
    pub pages_without_native_text:u32,
}
struct BoundedJson{bytes:Vec<u8>,limit:usize}
impl Write for BoundedJson{
    fn write(&mut self,buf:&[u8])->io::Result<usize>{
        if self.bytes.len().checked_add(buf.len()).is_none_or(|n|n>self.limit){
            return Err(io::Error::new(io::ErrorKind::InvalidData,"PDF encoded context exceeds budget"));
        }
        self.bytes.extend_from_slice(buf);Ok(buf.len())
    }
    fn flush(&mut self)->io::Result<()>{Ok(())}
}
impl ReaderPdfDocumentContext{
    fn validate_disclosure(&self,guard:&ResultGuard,budget:usize)->Result<String>{
        let mut joined=String::new();
        for page in &self.pages{
            ensure!(!crate::prompt_framework::portable_text_has_local_path(&page.text)
                &&page.label.as_ref().is_none_or(|label|!crate::prompt_framework::portable_text_has_local_path(label)),
                "PDF context contains a device-local locator");
            guard.check_bytes(page.text.as_bytes())?;
            if let Some(label)=page.label.as_ref(){guard.check_bytes(label.as_bytes())?;}
            // Check sequential text too, so a known literal split across
            // adjacent pages is not overlooked by per-field JSON checks.
            joined.push_str(&page.text);
        }
        ensure!(!crate::prompt_framework::portable_text_has_local_path(&joined),"PDF context contains a device-local locator");
        guard.check_bytes(joined.as_bytes())?;
        let mut encoded=BoundedJson{bytes:Vec::new(),limit:budget};
        serde_json::to_writer(&mut encoded,self).map_err(|_|anyhow::anyhow!("Selected PDF encoded text exceeds complete-context budget"))?;
        let value:serde_json::Value=serde_json::from_slice(&encoded.bytes)?;
        guard.check_json(&value)?;
        guard.check_bytes(&encoded.bytes)?;
        Ok(format!("{:x}",Sha256::digest(&encoded.bytes)))
    }
}
/// Local move-only prepared context. The private source witness is retained
/// independently from serializable text. The caller must explicitly review
/// the exact data, verify the actual model capacity, and recheck immediately
/// before any approved provider send. No such send is performed here.
pub struct PreparedReaderPdfDocumentContext{
    proof:ReaderPdfSourceProof,context:ReaderPdfDocumentContext,max_text_bytes:usize,context_sha256:String,
}
impl PreparedReaderPdfDocumentContext{
    pub fn source_bytes(&self)->u64{self.proof.size()}
    pub fn unit_revision(&self)->u64{self.proof.unit_revision()}
    pub fn source(&self)->&ReaderAssistantSource{self.proof.source()}
    pub fn whole_file_policy(&self)->ReaderPdfWholeFilePolicy{whole_file_policy(self.source_bytes())}
    /// Exact bounded text DTO commitment, independent of unrelated unit
    /// revisions. A new source review is still mandatory after a note save.
    /// Compare only alongside exact source and separately reviewed metadata.
    pub fn context_sha256(&self)->&str{&self.context_sha256}
    /// Fail closed for any stale source or newly blocked disclosure; no
    /// cached extraction is returned upon a failed proof.
    /// After provider completion, rehash exactly the reviewed physical
    /// source file, not a fresh extraction or a different same-named file.
    /// A fresh unit revision is returned for the caller's exact metadata
    /// and stable directory-scope check; this cannot be used for egress.
    pub fn verify_save_source(&self,reader:&LibraryReader,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<u64>{
        let revision=self.proof.revalidate_save_source(reader,current)?;
        ensure!(self.context.validate_disclosure(guard,self.max_text_bytes)?==self.context_sha256&&current(),
            "Prepared PDF text context changed before save");
        Ok(revision)
    }
    pub fn preview(&self,reader:&LibraryReader,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<&ReaderPdfDocumentContext>{
        self.proof.revalidate(reader,current)?;
        ensure!(self.context.validate_disclosure(guard,self.max_text_bytes)?==self.context_sha256,
            "Prepared PDF text context changed");
        ensure!(current(),"Reader PDF context cancelled");
        Ok(&self.context)
    }
}
/// Capture exact original or selected delta locally, one native memory
/// document read, then discard the raw file and revalidate before release.
/// A caller-supplied text/page budget is a conservative resource bound,
/// **not** proof of token capacity. Unknown provider context cannot be
/// inferred from these byte counts; caller must establish it separately.
pub fn prepare_reader_pdf_document_context(reader:&LibraryReader,source:&ReaderAssistantSource,engine:&PdfEngine,
    max_text_bytes:usize,max_pages:u32,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<PreparedReaderPdfDocumentContext>{
    ensure!((1..=MAX_READER_PDF_CONTEXT_TEXT_BYTES).contains(&max_text_bytes)
        &&(1..=MAX_READER_PDF_CONTEXT_PAGES).contains(&max_pages),"PDF context resource budget invalid");
    ensure!(current(),"Reader PDF context cancelled");
    // Guard blocks an unavailable policy before reading anything.
    guard.check_bytes(&[])?;
    let selected=reader.read_verified_reader_pdf_source(source,current)?;
    let pages=engine.extract_reader_document_text(selected.bytes(),max_text_bytes,max_pages,current)
        .map_err(|_|anyhow::anyhow!("Selected PDF native text extraction unavailable or complete-context budget exceeded"))?;
    let proof=selected.into_proof(); // raw PDF is dropped before model-facing text can be observed
    let pages_without_native_text=pages.iter().filter(|page|page.text.trim().is_empty()).count() as u32;
    ensure!(pages_without_native_text<pages.len() as u32,"No native PDF text available; OCR or another owner-reviewed source is required");
    let context=ReaderPdfDocumentContext{pages,pages_without_native_text};
    let context_sha256=context.validate_disclosure(guard,max_text_bytes)?;
    let prepared=PreparedReaderPdfDocumentContext{proof,context,max_text_bytes,context_sha256};
    prepared.preview(reader,guard,current)?;
    Ok(prepared)
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::Library;
    use std::fs;
    /// Self-authored PDF: two text pages and an empty page, real page labels.
    fn pdf(first:&str,second:&str)->Vec<u8>{pdf_with_padding(first,second,0)}
    fn pdf_with_padding(first:&str,second:&str,padding:usize)->Vec<u8>{
        let a=format!("BT /F1 12 Tf 20 60 Td ({first}) Tj ET\n");
        let b=format!("BT /F1 12 Tf 20 60 Td ({second}) Tj ET\n");
        let stream=|s:&str|format!("<< /Length {} >>\nstream\n{}\nendstream",s.len(),s);
        let mut objects=vec![
            "<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [0 << /S /r >> 1 << /P (Appendix-) /S /D /St 3 >>] >> >>".to_owned(),
            "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F1 6 0 R >> >> /Contents 7 0 R >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F1 6 0 R >> >> /Contents 8 0 R >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F1 6 0 R >> >> /Contents 9 0 R >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),stream(&a),stream(&b),stream(""),
        ];
        if padding>0{objects.push(stream(&" ".repeat(padding)));} // unused valid stream; no provider or OCR
        let mut bytes=b"%PDF-1.4\n".to_vec();let mut offsets=Vec::new();
        for (i,o) in objects.iter().enumerate(){offsets.push(bytes.len());bytes.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,o).as_bytes());}
        let xref=bytes.len();bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).as_bytes());
        for offset in offsets{bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
        bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).as_bytes());bytes
    }
    #[test]fn whole_file_route_threshold_is_not_an_upload_capability(){
        assert_eq!(whole_file_policy(WHOLE_PDF_FILE_API_THRESHOLD_BYTES),ReaderPdfWholeFilePolicy::TextContextOnly);
        assert_eq!(whole_file_policy(WHOLE_PDF_FILE_API_THRESHOLD_BYTES+1),ReaderPdfWholeFilePolicy::FileApiRequired);
        assert_eq!(litshop_core::reader_pdf_source::MAX_READER_PDF_SOURCE_BYTES as usize,litshop_pdf::MAX_READER_PDF_MEMORY_BYTES);
    }
    #[test]fn pdf_context_checks_encoded_budget_known_cross_page_secret_and_local_locator(){
        let page=|page,text:&str|ReaderPdfTextPage{page,label:None,text:text.into()};
        let context=ReaderPdfDocumentContext{pages:vec![page(1,"abc"),page(2,"def")],pages_without_native_text:0};
        let guard=ResultGuard::default();
        assert!(context.validate_disclosure(&guard,4096).is_ok());
        assert!(context.validate_disclosure(&guard,4).is_err());
        guard.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(6).any(|b|b==b"abcdef")));
        assert!(context.validate_disclosure(&guard,4096).is_err());
        let path=ReaderPdfDocumentContext{pages:vec![page(1,"Read /home/fixture/private.pdf")],pages_without_native_text:0};
        assert!(path.validate_disclosure(&ResultGuard::default(),4096).is_err());
        let portable=ReaderPdfDocumentContext{pages:vec![page(1,"Read https://example.org/paper and compute x / y")],pages_without_native_text:0};
        assert!(portable.validate_disclosure(&ResultGuard::default(),4096).is_ok());
    }
    #[test]
    #[ignore="requires pinned trusted native PDFium; set LIT_PDFIUM_PATH"]
    fn actual_reader_pdf_context_exact_pages_labels_delta_and_disclosure()->Result<()>{
        let t=tempfile::tempdir()?;let mut lib=Library::open(t.path().join("library"))?;
        let unit=lib.create("Synthetic native PDF context")?;
        let file=t.path().join("original.pdf");let bytes=pdf("Original first","Original second");fs::write(&file,&bytes)?;lib.add_attachment(&unit,&file)?;
        let a=lib.load(&unit)?.attachments[0].clone();
        let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256};
        let reader=LibraryReader::open(lib.root())?;let engine=PdfEngine::bind(None)?;let guard=ResultGuard::default();
        let prepare=|source:&ReaderAssistantSource|prepare_reader_pdf_document_context(&reader,source,&engine,4096,8,&guard,&||true);
        let old=prepare(&source)?;let view=old.preview(&reader,&guard,&||true)?;
        assert_eq!(view.pages.iter().map(|p|p.page).collect::<Vec<_>>(),vec![1,2,3]);
        assert_eq!(view.pages[0].label.as_deref(),Some("i"));
        assert_eq!(view.pages[1].label.as_deref(),Some("Appendix-3"));
        assert_eq!(view.pages[2].label.as_deref(),Some("Appendix-4"));
        assert_eq!(view.pages[0].text.trim(),"Original first");assert_eq!(view.pages[1].text.trim(),"Original second");
        assert!(view.pages[2].text.trim().is_empty());assert_eq!(view.pages_without_native_text,1);
        let wire=serde_json::to_string(view)?;
        assert!(!wire.contains(&source.unit_id)&&!wire.contains(&source.attachment_id)&&!wire.contains("original.pdf")&&!wire.contains(t.path().to_str().unwrap()));
        assert_eq!(old.source_bytes(),bytes.len() as u64);
        assert!(prepare_reader_pdf_document_context(&reader,&source,&engine,4,8,&guard,&||true).is_err());
        assert!(prepare_reader_pdf_document_context(&reader,&source,&engine,4096,2,&guard,&||true).is_err());
        assert!(prepare_reader_pdf_document_context(&reader,&source,&engine,4096,8,&guard,&||false).is_err());
        let delta_file=t.path().join("selected.pdf");let delta_bytes=pdf("Changed first","Changed second");fs::write(&delta_file,&delta_bytes)?;
        lib.add_delta(&unit,&source.attachment_id,&delta_file)?;
        assert!(old.preview(&reader,&guard,&||true).is_err());
        let d=lib.load(&unit)?.deltas[0].clone();let delta=ReaderAssistantSource{delta_id:Some(d.id.clone()),sha256:d.sha256,..source.clone()};
        let prepared=prepare(&delta)?;assert_eq!(prepared.preview(&reader,&guard,&||true)?.pages[0].text.trim(),"Changed first");
        assert_ne!(prepared.context_sha256(),old.context_sha256());
        let fresh_original=prepare(&source)?;
        assert_eq!(fresh_original.preview(&reader,&guard,&||true)?.pages[0].text.trim(),"Original first");
        assert_eq!(fresh_original.context_sha256(),old.context_sha256(),"fresh exact review of unchanged source text agrees after unrelated revision");
        assert!(fresh_original.unit_revision()>old.unit_revision());
        assert_eq!(format!("{:x}",Sha256::digest(fs::read(lib.attachment_path(&unit,&source.attachment_id)?)?)),source.sha256);
        assert_eq!(fs::read(lib.delta_path(&unit,&d.id)?)?,delta_bytes);
        guard.block();assert!(prepared.preview(&reader,&guard,&||true).is_err());
        assert!(prepare(&delta).is_err());

        // Actual reviewed >10 MiB PDF can still be extracted locally,
        // but its whole-file policy specifically requires a File API.
        let large_file=t.path().join("large.pdf");
        let large_bytes=pdf_with_padding("Large first","Large second",WHOLE_PDF_FILE_API_THRESHOLD_BYTES as usize);
        fs::write(&large_file,&large_bytes)?;lib.add_attachment(&unit,&large_file)?;
        let actual=lib.load(&unit)?.attachments.into_iter().find(|a|a.file_name=="large.pdf").unwrap();
        assert!(actual.size>WHOLE_PDF_FILE_API_THRESHOLD_BYTES);
        let large_source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:actual.id,
            attachment_version:actual.version,delta_id:None,sha256:actual.sha256};
        let clean=ResultGuard::default();
        let large=prepare_reader_pdf_document_context(&reader,&large_source,&engine,4096,8,&clean,&||true)?;
        assert_eq!(large.whole_file_policy(),ReaderPdfWholeFilePolicy::FileApiRequired);
        assert_eq!(large.source_bytes(),large_bytes.len() as u64);
        assert_eq!(large.preview(&reader,&clean,&||true)?.pages[0].text.trim(),"Large first");
        assert_eq!(fs::read(lib.attachment_path(&unit,&large_source.attachment_id)?)?,large_bytes);
        Ok(())
    }
}
