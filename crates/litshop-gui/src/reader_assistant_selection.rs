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

/// Quantize endpoints once, rather than independently rounding width and
/// position (which could move the end beyond the page).
pub(crate) fn pdf_rect(rect: [f32;4]) -> Option<ReaderAssistantRect> {
    if !rect.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) || rect[0]>=rect[2] || rect[1]>=rect[3] {return None;}
    let [x,y,right,bottom] = rect.map(|v| (v as f64 * 1_000_000.0).round() as u32);
    if right<=x || bottom<=y {return None;}
    Some(ReaderAssistantRect{x,y,width:right-x,height:bottom-y})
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
    fn pdf_endpoints_stay_inside_and_reject_invalid_rectangles(){
        assert!(pdf_rect([0.,0.,1.,1.]).is_some());
        let r=pdf_rect([0.99999,0.98,1.,1.]).unwrap();
        assert_eq!(r.x+r.width,1_000_000);assert_eq!(r.y+r.height,1_000_000);
        for rect in [[0.2,0.2,0.1,0.9],[0.,0.,f32::NAN,1.],[0.,0.,1.1,1.],[0.,0.,0.,1.]]{assert!(pdf_rect(rect).is_none());}
    }
}
