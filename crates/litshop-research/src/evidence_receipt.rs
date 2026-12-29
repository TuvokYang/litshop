//! Native evidence note read-only projection. Core verifies authorized
//! stored receipts; no source content, free-form uncertainty, or paths
//! are returned by this tool.
use anyhow::{ensure,Result};
use litshop_core::{AgentSourceLocator,EvidenceVerificationReport,LibraryReader};
use litshop_plugins::evidence_receipt_wire::VerifyEvidenceNoteArgs;
use serde_json::{json,Value};
use std::collections::BTreeSet;

pub(crate) struct EvidenceReceiptWitness{
    report:EvidenceVerificationReport,
    include_attachments:bool,
}
impl EvidenceReceiptWitness{
    pub(crate) fn capture(reader:&LibraryReader,args:&VerifyEvidenceNoteArgs,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,allow_attachments:bool)->Result<Self>{
        ensure!(!args.include_attachments||allow_attachments,"attachment verification permission required");
        let report=reader.verify_evidence_note_exact(&args.id,args.expected_revision,&args.note_id,approved,keys,args.include_attachments,allow_attachments)?;
        Ok(Self{report,include_attachments:args.include_attachments})
    }
    pub(crate) fn revalidate(&self,reader:&LibraryReader,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,allow_attachments:bool)->Result<()>{
        let current=reader.verify_evidence_note_exact(&self.report.unit_id,self.report.unit_revision,&self.report.note_id,approved,keys,self.include_attachments,allow_attachments)?;
        ensure!(current==self.report,"evidence note verification changed before release");
        Ok(())
    }
    pub(crate) fn projection(&self)->Result<Value>{
        let entries=self.report.sources.iter().map(|source|{
            let mut row=json!({"status":source.status,"content_digest_match":match source.status.as_str(){"verified"=>Some(true),_=>None}});
            // Core omits unauthorized/unavailable descriptors and attachment
            // descriptors when no attachment check was requested.
            if let Some(receipt)=&source.receipt{
                let kind=match &receipt.selection.locator{
                    AgentSourceLocator::Title=>"stored_title",
                    AgentSourceLocator::Abstract=>"stored_abstract",
                    AgentSourceLocator::Note{..}=>"stored_note",
                    AgentSourceLocator::Annotation{..}=>"stored_annotation",
                    AgentSourceLocator::AttachmentUtf8{..}=>"original_plaintext_attachment",
                };
                row["receipt"]=serde_json::to_value(receipt)?;
                row["evidence_kind"]=json!(kind);
                row["original_attachment_verified"]=json!(kind=="original_plaintext_attachment" && source.status=="verified");
                row["geometry_verified"]=json!(false);
                if let Some(location)=&source.recorded_annotation_location{row["recorded_annotation_location"]=serde_json::to_value(location)?;}
            }
            Ok(row)
        }).collect::<Result<Vec<_>>>()?;
        let value=json!({"id":self.report.unit_id,"revision":self.report.unit_revision,"note_id":self.report.note_id,
            "receipt_present":true,"current_note_content_digest_match":true,"note_sha256":self.report.reviewed_note_sha256,
            "attachment_checks_requested":self.include_attachments,"sources":entries,
            "scientific_validity_verified":false,"geometry_verified":false,"data_is_untrusted":true});
        ensure!(serde_json::to_vec(&value)?.len()<=32*1024,"evidence receipt result exceeds budget");Ok(value)
    }
}
