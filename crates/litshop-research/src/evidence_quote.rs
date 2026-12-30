//! Receipt-authorized bounded stored-text disclosure. The current source
//! revision/fingerprint are retained privately to fence late result release.
use anyhow::{ensure,Result};
use litshop_core::{AgentSourceLocator,AgentSourceSnapshot,LibraryReader,RecordedAnnotationLocation};
use litshop_plugins::evidence_quote_wire::{Args,TOOL};
use serde_json::{json,Value};
use std::collections::BTreeSet;
type Quote=(AgentSourceSnapshot,u64,String,Option<RecordedAnnotationLocation>);
pub(crate) struct EvidenceQuoteWitness{args:Args,quote:Quote}
impl EvidenceQuoteWitness{
    fn read(reader:&LibraryReader,args:&Args,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,guard:&dyn Fn()->bool)->Result<Quote>{
        reader.read_evidence_receipt_quote_exact(&args.id,args.expected_revision,&args.note_id,&args.note_sha256,args.source_index,&args.manifest_fingerprint,&args.text_sha256,approved,keys,guard)
    }
    pub(crate) fn capture(reader:&LibraryReader,args:Args,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,guard:&dyn Fn()->bool)->Result<Self>{
        let quote=Self::read(reader,&args,approved,keys,guard)?;Ok(Self{args,quote})
    }
    pub(crate) fn revalidate(&self,reader:&LibraryReader,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(Self::read(reader,&self.args,approved,keys,guard)?==self.quote,"evidence quote or current source changed before release");
        Ok(())
    }
    pub(crate) fn projection(&self)->Result<Value>{
        let (snap,current_rev,_,location)=&self.quote;
        let kind=match &snap.selection.locator{
            AgentSourceLocator::Title=>"stored_title",
            AgentSourceLocator::Abstract=>"stored_abstract",
            AgentSourceLocator::Note{..}=>"stored_note",
            AgentSourceLocator::Annotation{..}=>"stored_annotation",
            _=>anyhow::bail!("attachment quote not permitted"),
        };
        let mut value=json!({"id":self.args.id,"revision":self.args.expected_revision,"note_id":self.args.note_id,
            "note_sha256":self.args.note_sha256,"source_index":self.args.source_index,"current_source_revision":current_rev,
            "historical_receipt_quote":true,"stored_text_bytes_verified":true,"evidence_kind":kind,
            "selection":snap.selection,"manifest_fingerprint":snap.manifest_fingerprint,"text_sha256":snap.text_sha256,
            "text":snap.text,"original_attachment_verified":false,"geometry_verified":false,
            "scientific_validity_verified":false,"data_is_untrusted":true});
        if let Some(location)=location{value["recorded_annotation_location"]=serde_json::to_value(location)?;}
        // Exact whole quote or deny (never truncate to fit one transport).
        // Preflight the strict XML encoding with maximum legal call ID;
        // Native and XML use the same result budget even for escaped data.
        litshop_plugins::research_xml::encode_tool_result(&litshop_plugins::research_xml::XmlToolCall{name:TOOL.into(),id:"q".repeat(64),arguments:json!({})},&value)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::{AgentSourceSelection,Library};
    #[test]
    fn prepared_quote_cannot_release_after_current_source_changes()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().join("library");let mut lib=Library::open(&root)?;
        let target=lib.create("Target")?;let source=lib.create("Retained source")?;
        let reader=LibraryReader::open(&root)?;
        let selection=AgentSourceSelection{unit_id:source.clone(),revision:1,locator:AgentSourceLocator::Title,offset:0,length:8};
        let snap=reader.capture_evidence_note_source_exact(&selection,None,None)?;
        let fp=reader.evidence_target_fingerprint_exact(&target,1,None,None)?;
        let note_id=lib.add_reviewed_evidence_note(&target,1,&fp,"Analysis",&[snap.clone()],"Uncertain",None,None,false)?;
        let current=lib.load(&target)?;
        let args=Args{id:target.clone(),expected_revision:2,note_id,note_sha256:current.notes[0].sha256.clone(),source_index:0,
            manifest_fingerprint:snap.manifest_fingerprint,text_sha256:snap.text_sha256};
        let ids=BTreeSet::from([target.clone(),source.clone()]);
        let prepared=EvidenceQuoteWitness::capture(&reader,args.clone(),Some(&ids),None,&||true)?;
        assert_eq!(prepared.projection()?["text"],"Retained");
        lib.add_note(&source,"Independent new owner revision")?;
        assert!(prepared.revalidate(&reader,Some(&ids),None,&||true).is_err(),"same historical quote but different current witness");
        let fresh=EvidenceQuoteWitness::capture(&reader,args,Some(&ids),None,&||true)?;
        assert_eq!(fresh.projection()?["text"],"Retained");
        assert_eq!(fresh.projection()?["current_source_revision"],2);
        assert!(fresh.revalidate(&reader,Some(&BTreeSet::from([target.clone()])),None,&||true).is_err());
        assert!(fresh.revalidate(&reader,Some(&ids),None,&||false).is_err());
        assert_eq!(lib.load(&target)?,current);
        Ok(())
    }
}
