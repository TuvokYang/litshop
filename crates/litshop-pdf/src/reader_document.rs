//! Native one-open text extraction for an explicitly reviewed in-memory
//! reader document. This is not OCR, a PDF upload, or a security sandbox.
use super::*;

pub const MAX_READER_PDF_MEMORY_BYTES:usize=50*1024*1024;
pub const MAX_READER_PDF_CONTEXT_TEXT_BYTES:usize=16*1024*1024;
pub const MAX_READER_PDF_CONTEXT_PAGES:u32=4096;
const MAX_PAGE_LABEL_BYTES:usize=1024;

/// Actual physical page ordinal and optional PDF-supplied page label.
/// Empty text means no native text was returned, not a verified blank page.
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct ReaderPdfTextPage{pub page:u32,pub label:Option<String>,pub text:String}

impl PdfEngine{
    /// Only the local host supplies the exact already verified buffer.
    /// Retain *all* pages in PDFium order or fail; no truncation or
    /// selection-only fallback silently changes the requested scope.
    /// The live callback must not reenter PDFium while its native lock is held.
    pub fn extract_reader_document_text(&self,bytes:&[u8],max_text_bytes:usize,max_pages:u32,
        current:&dyn Fn()->bool)->Result<Vec<ReaderPdfTextPage>>{
        ensure!(current(),"Reader PDF context cancelled");
        ensure!(!bytes.is_empty()&&bytes.len()<=MAX_READER_PDF_MEMORY_BYTES,"Reader PDF exceeds 50 MiB source limit");
        ensure!((1..=MAX_READER_PDF_CONTEXT_TEXT_BYTES).contains(&max_text_bytes)
            &&(1..=MAX_READER_PDF_CONTEXT_PAGES).contains(&max_pages),"Reader PDF context budget is invalid");
        // Existing pinned runtime identity proof. Anonymous system-loader
        // fallback is not sufficient for this exact reader-context route.
        let identity=self.index_runtime_identity()?;
        ensure!(current(),"Reader PDF context cancelled");
        let rows={
            let native=RUNTIME.lock().map_err(|_|anyhow!("PDF runtime lock poisoned"))?;
            let runtime=native.as_ref().context("PDFium runtime not initialized")?;
            let document=runtime.engine.load_pdf_from_byte_slice(bytes,None)
                .map_err(|_|anyhow!("Selected PDF cannot be opened for native text extraction"))?;
            ensure!(document.permissions().can_extract_text_and_graphics()?,"Selected PDF does not permit text extraction");
            let count=document.pages().len();
            ensure!(count>0&&count as u32<=max_pages,"Selected PDF exceeds complete-context page budget");
            let mut rows=Vec::with_capacity(count as usize);let mut used=0usize;
            for (i,p) in document.pages().iter().enumerate(){
                ensure!(current(),"Reader PDF context cancelled");
                let label=p.label().map(str::to_owned);
                ensure!(label.as_ref().is_none_or(|s|s.len()<=MAX_PAGE_LABEL_BYTES&&!s.chars().any(char::is_control)),
                    "PDF page label exceeds safe context bound");
                let text=page_text(&p)?;
                ensure!(!text.contains('\0'),"PDF text contains unsupported NUL");
                // Conservative per-page envelope overhead; caller also
                // checks actual encoded JSON bytes and negotiated model budget.
                let cost=64usize.checked_add(label.as_ref().map_or(0,String::len))
                    .and_then(|n|n.checked_add(text.len())).context("Reader PDF context size overflow")?;
                used=used.checked_add(cost).context("Reader PDF context size overflow")?;
                ensure!(used<=max_text_bytes,"Selected PDF exceeds complete-context text budget");
                rows.push(ReaderPdfTextPage{page:i as u32+1,label,text});
            }
            ensure!(rows.len()==count as usize&&current(),"Reader PDF text extraction did not complete");
            rows
        };
        ensure!(self.index_runtime_identity()?==identity&&current(),"Reader PDF runtime changed or review cancelled");
        Ok(rows)
    }
}
