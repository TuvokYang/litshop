//! Owner-facing status semantics. A registry metadata match must never be
//! rendered as article authenticity, full attachment verification, or proof
//! of claim support. This typed projection is usable by both native renderers.
use litshop_core::literature_validation::{CitationField,CitationFields,CheckResult,ValidationEvidence,ValidationReport,ValidationState};
use serde::{Serialize,Deserialize};
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum BibliographicDisplay{Pending,Running,MetadataMatch,Conflict,InsufficientEvidence}
impl BibliographicDisplay{
    pub fn zh_label(self)->&'static str{match self{Self::Pending=>"待校验",Self::Running=>"校验中",Self::MetadataMatch=>"题录一致",Self::Conflict=>"发现冲突",Self::InsufficientEvidence=>"证据不足"}}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum OriginalDisplay{NotEstablished,LimitedHtmlIntegrity,IntegrityConflict}
impl OriginalDisplay{
    pub fn zh_label(self)->&'static str{match self{Self::NotEstablished=>"原件尚未核实",Self::LimitedHtmlIntegrity=>"部分 HTML 原件校验通过",Self::IntegrityConflict=>"原件校验冲突"}}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct BibliographicVerificationView{
    pub bibliography:BibliographicDisplay,pub original:OriginalDisplay,
    /// Always false for this lane; semantic claim receipts have an
    /// independent typed history, source anchor and real physical turn.
    pub claim_assessed:bool,
}
impl BibliographicVerificationView{
    pub fn from_report(state:ValidationState,report:Option<&ValidationReport>)->Self{
        let r=report.filter(|r|r.state==state);
        let checked=[CitationField::Doi,CitationField::Title,CitationField::Authors,CitationField::Year,CitationField::Publication];
        let conflict=r.is_some_and(|r|r.findings.iter().any(|f|f.evidence<r.evidence.len()&&matches!(f.result,CheckResult::Conflict|CheckResult::Malformed)));
        let complete=|v:&CitationFields|v.doi.as_ref().is_some_and(|s|!s.trim().is_empty())&&v.title.as_ref().is_some_and(|s|!s.trim().is_empty())&&!v.authors.is_empty()&&v.authors.iter().all(|s|!s.trim().is_empty())&&v.year.is_some()&&v.publication.as_ref().is_some_and(|s|!s.trim().is_empty());
        let exact_match=r.is_some_and(|r|r.reason=="reviewed_official_fields_match"&&!conflict&&r.evidence.iter().any(|e|matches!(e,ValidationEvidence::LocalMetadata{fields} if complete(fields)))&&r.evidence.iter().enumerate().any(|(i,e)|matches!(e,ValidationEvidence::Official{fields,..} if complete(fields))&&checked.iter().all(|field|r.findings.iter().any(|f|f.evidence==i&&f.field==*field&&f.result==CheckResult::Match))));
        let bibliography=match state{
            ValidationState::Pending=>BibliographicDisplay::Pending,ValidationState::Running=>BibliographicDisplay::Running,
            ValidationState::Suspicious if conflict=>BibliographicDisplay::Conflict,
            ValidationState::Verified if exact_match=>BibliographicDisplay::MetadataMatch,
            _=>BibliographicDisplay::InsufficientEvidence,
        };
        let original=if r.is_some_and(|r|r.findings.iter().any(|f|f.evidence<r.evidence.len()&&f.field==CitationField::AttachmentIntegrity&&f.result==CheckResult::Conflict)){
            OriginalDisplay::IntegrityConflict
        }else if r.is_some_and(|r|r.evidence.iter().enumerate().any(|(i,e)|matches!(e,ValidationEvidence::OriginalHtml{..})&&r.findings.iter().any(|f|f.evidence==i&&f.field==CitationField::AttachmentIntegrity&&f.result==CheckResult::Match))){
            OriginalDisplay::LimitedHtmlIntegrity
        }else{OriginalDisplay::NotEstablished};
        Self{bibliography,original,claim_assessed:false}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::literature_validation::Finding;
    #[test]
    fn labels_do_not_promote_registry_match_to_original_or_claim(){
        let fields=CitationFields{doi:Some("10.1234/fixture".into()),title:Some("Fixture".into()),authors:vec!["Fixture Author".into()],year:Some(2024),publication:Some("Fixture Journal".into()),url:None};
        let mut r=ValidationReport{state:ValidationState::Verified,reason:"reviewed_official_fields_match".into(),evidence:vec![ValidationEvidence::Official{provider:"fixture".into(),url:"https://example.invalid".into(),receipt_sha256:"ab".repeat(32),retrieved_unix_ms:1,fields:fields.clone()},ValidationEvidence::LocalMetadata{fields}],findings:vec![]};
        assert_eq!(BibliographicVerificationView::from_report(r.state,Some(&r)).bibliography,BibliographicDisplay::InsufficientEvidence);
        for field in [CitationField::Doi,CitationField::Title,CitationField::Authors,CitationField::Year,CitationField::Publication]{r.findings.push(Finding{field,result:CheckResult::Match,evidence:0});}
        let v=BibliographicVerificationView::from_report(r.state,Some(&r));assert_eq!(v.bibliography.zh_label(),"题录一致");assert_eq!(v.original,OriginalDisplay::NotEstablished);assert!(!v.claim_assessed);
        r.evidence.push(ValidationEvidence::OriginalUnavailable{attachment_id:"fixture".into(),version:1,sha256:"ab".repeat(32),reason:"original_checksum_mismatch".into()});r.findings.push(Finding{field:CitationField::AttachmentIntegrity,result:CheckResult::Conflict,evidence:2});r.state=ValidationState::Suspicious;
        let v=BibliographicVerificationView::from_report(r.state,Some(&r));assert_eq!(v.bibliography,BibliographicDisplay::Conflict);assert_eq!(v.original,OriginalDisplay::IntegrityConflict);assert!(!v.claim_assessed);
    }
}
