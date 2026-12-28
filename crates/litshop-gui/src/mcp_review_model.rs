// Typed human review projection for the exact sealed native MCP plan.
// No authorization, truncation or mutation happens here. The caller must also
// validate and retain the original complete escaped JSON review.
use anyhow::{ensure,Result};
use litshop_core::{AgentSourceLocator,AgentSourceSnapshot,AttachmentIngestPlan,MetadataEditState,MetadataEditTerminal,METADATA_EDIT_BATCH_MAX};
use sha2::{Digest,Sha256};
use litshop_mcp::{BatchAction,BatchReview,MutationPlan};
use std::collections::{BTreeSet,BTreeMap};

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum ReviewValue {
    Text(String), Number(u64), Bytes(u64), Optional(Option<String>),
    List(Vec<String>), Label(&'static str),
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum ReviewLine {
    Value{label:&'static str,value:ReviewValue},
    Change{label:&'static str,before:ReviewValue,after:ReviewValue},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct ReviewSection {
    pub heading:&'static str,
    pub ordinal:Option<usize>,
    pub lines:Vec<ReviewLine>,
}
fn row(label:&'static str,value:ReviewValue)->ReviewLine{ReviewLine::Value{label,value}}
fn text(label:&'static str,value:&str)->ReviewLine{row(label,ReviewValue::Text(value.to_owned()))}
fn number(label:&'static str,value:u64)->ReviewLine{row(label,ReviewValue::Number(value))}
fn choice(label:&'static str,value:&'static str)->ReviewLine{row(label,ReviewValue::Label(value))}
fn section(heading:&'static str,lines:Vec<ReviewLine>)->ReviewSection{ReviewSection{heading,ordinal:None,lines}}
fn valid_digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn identity(client_name:&str,client_id:&str,scope:&str)->ReviewSection{
    section("mcp.review.identity",vec![
        text("mcp.review.client",client_name),
        text("oauth.client-id",client_id),
        text("oauth.raw-scope",scope),
    ])
}
fn attachment_valid(unit_id:&str,current:u64,ingest:&AttachmentIngestPlan)->Result<()>{
    ensure!(!unit_id.is_empty()&&ingest.unit_id==unit_id&&ingest.expected_revision>0&&current>=ingest.expected_revision,"invalid attachment review identity or revision");
    ensure!(ingest.size>0&&ingest.size<=litshop_core::MAX_STAGED_ATTACHMENT_BYTES&&!ingest.operation_id.is_empty()&&!ingest.attachment_id.is_empty(),"incomplete attachment review");
    litshop_core::original_attachment_media_type(&ingest.file_name)?;
    ensure!([&ingest.sha256,&ingest.expected_manifest_sha256,&ingest.target_manifest_sha256].into_iter().all(|digest|valid_digest(digest)),"invalid attachment review digest");
    Ok(())
}
fn attachment_summary(unit_id:&str,title:&str,current:u64,ingest:&AttachmentIngestPlan,stage:Option<(&str,&str,&str,&str)>)->Result<Vec<ReviewSection>>{
    attachment_valid(unit_id,current,ingest)?;
    // Both revisions are intentional, including on an idempotent replay.
    // Do not collapse them into a single value; the old plan may have already
    // committed and the current reviewed revision may be newer.
    let mut main=vec![
        text("mcp.review.title",title),
        text("mcp.review.unit-id",unit_id),
        number("mcp.review.current-revision",current),
        number("mcp.review.expected-revision",ingest.expected_revision),
        text("mcp.review.filename",&ingest.file_name),
        row("mcp.review.size",ReviewValue::Bytes(ingest.size)),
        text("mcp.review.content-digest",&ingest.sha256),
    ];
    let mut exact=vec![
        text("mcp.review.operation-id",&ingest.operation_id),
        text("mcp.review.attachment-id",&ingest.attachment_id),
        text("mcp.review.before-digest",&ingest.expected_manifest_sha256),
        text("mcp.review.after-digest",&ingest.target_manifest_sha256),
    ];
    if let Some((stage_id,client_operation_id,media_type,category))=stage{
        ensure!(!stage_id.is_empty()&&!client_operation_id.is_empty()&&category=="original"&&media_type==litshop_core::original_attachment_media_type(&ingest.file_name)?,"incomplete staged attachment review");
        main.push(text("mcp.review.media-type",media_type));
        main.push(text("mcp.review.category",category));
        exact.push(text("mcp.review.stage-id",stage_id));
        exact.push(text("mcp.review.client-operation",client_operation_id));
    }else{
        ensure!(ingest.size<=litshop_core::MAX_DIRECT_ATTACHMENT_BYTES as u64,"direct attachment review exceeds size limit");
    }
    Ok(vec![section("mcp.review.attachment",main),section("mcp.review.technical",exact)])
}
fn field_key(field:&str)->Result<&'static str>{
    Ok(match field {
        "title"=>"mcp.review.title","doi"=>"mcp.review.doi","date"=>"mcp.review.date",
        "publication"=>"mcp.review.publication","url"=>"mcp.review.url","abstract_text"=>"mcp.review.abstract",
        _=>anyhow::bail!("unsupported reviewed metadata field"),
    })
}
fn state_key(state:&MetadataEditState)->&'static str{
    match state {
        MetadataEditState::Pending=>"status.mcp-batch-count-pending",
        MetadataEditState::Committed=>"status.mcp-batch-count-committed",
        MetadataEditState::ObservedExactAfter=>"status.mcp-batch-count-equivalent",
        MetadataEditState::AuthorityCommittedProjectionPending=>"status.mcp-batch-count-projection",
        MetadataEditState::Conflict=>"status.mcp-batch-count-conflict",
        MetadataEditState::AbortedPending=>"status.mcp-batch-count-aborted",
    }
}
fn terminal_key(state:&Option<MetadataEditTerminal>)->&'static str{
    match state {
        Some(MetadataEditTerminal::Completed)=>"status.mcp-batch-completed",
        Some(MetadataEditTerminal::CompletedWithEquivalent)=>"status.mcp-batch-completed-equivalent",
        Some(MetadataEditTerminal::Aborted)=>"status.mcp-batch-aborted",
        None=>"status.mcp-batch-nonterminal",
    }
}
fn batch_summary(review:&BatchReview)->Result<Vec<ReviewSection>>{
    let count=review.entries.len();
    ensure!((1..=METADATA_EDIT_BATCH_MAX).contains(&count)&&review.status.entries.len()==count,"batch review/status size differs");
    ensure!(!review.status.operation_id.is_empty()&&valid_digest(&review.status.plan_sha256),"invalid batch operation or digest");
    ensure!(review.status.terminal.is_none()&&!review.status.entries.iter().any(|e|e.state==MetadataEditState::AbortedPending),"batch review is terminal");
    let action=match &review.action{
        BatchAction::Apply=>{
            ensure!(!review.accept_equivalent&&review.status.entries.iter().all(|e|e.state==MetadataEditState::Pending),"invalid new batch review status");
            "mcp.review.apply"
        }
        BatchAction::Resume=>{
            ensure!(!review.status.entries.iter().any(|e|e.state==MetadataEditState::Conflict)&&
                (review.accept_equivalent||!review.status.entries.iter().any(|e|e.state==MetadataEditState::ObservedExactAfter)),"invalid batch resume review status");
            "mcp.review.resume"
        }
        BatchAction::Abort=>{
            ensure!(!review.accept_equivalent,"invalid batch abort review status");
            "mcp.review.abort"
        }
    };
    let mut sections=vec![section("mcp.review.batch",vec![
        choice("mcp.review.action",action),
        number("mcp.review.document-count",count as u64),
        choice("mcp.review.accept-equivalent",if review.accept_equivalent{"mcp.review.yes"}else{"mcp.review.no"}),
        choice("mcp.review.status",terminal_key(&review.status.terminal)),
    ])];
    let mut ids=BTreeSet::new();
    for (index,(entry,status)) in review.entries.iter().zip(&review.status.entries).enumerate(){
        ensure!(!entry.unit_id.is_empty()&&ids.insert(&entry.unit_id)&&entry.unit_id==status.unit_id&&entry.expected_revision==status.expected_revision&&entry.expected_revision>0,"batch review/status identity or revision differs");
        let mut lines=vec![
            text("mcp.review.title",&entry.title),
            text("mcp.review.unit-id",&entry.unit_id),
            number("mcp.review.expected-revision",entry.expected_revision),
            choice("mcp.review.status",state_key(&status.state)),
        ];
        let mut names=BTreeSet::new();
        for field in &entry.fields{
            ensure!(names.insert(&field.field)&&field.before!=field.after,"duplicate or no-op reviewed field");
            lines.push(ReviewLine::Change{label:field_key(&field.field)?,before:ReviewValue::Optional(field.before.clone()),after:ReviewValue::Optional(field.after.clone())});
        }
        if let Some(tags)=&entry.tags{
            ensure!(tags.before!=tags.after,"no-op reviewed tags");
            lines.push(ReviewLine::Change{label:"mcp.review.tags",before:ReviewValue::List(tags.before.clone()),after:ReviewValue::List(tags.after.clone())});
        }
        ensure!(!entry.fields.is_empty()||entry.tags.is_some(),"empty reviewed document change");
        sections.push(ReviewSection{heading:"mcp.review.document",ordinal:Some(index+1),lines});
    }
    sections.push(section("mcp.review.technical",vec![
        text("mcp.review.operation-id",&review.status.operation_id),
        text("mcp.review.plan-digest",&review.status.plan_sha256),
    ]));
    Ok(sections)
}
/// Render every reviewed source field, including the exact locator variant,
/// byte range, selected UTF-8 text and fingerprints. A matching digest is a
/// consistency assertion, not source authority; the MCP commit revalidates.
fn evidence_summary(unit_id:&str,title:&str,revision:u64,target_fingerprint:&str,note:&str,uncertainty:&str,receipts:&[AgentSourceSnapshot],scope:&str)->Result<Vec<ReviewSection>>{
    ensure!(!unit_id.is_empty()&&revision>0&&valid_digest(target_fingerprint)&&scope.split_ascii_whitespace().any(|s|s==litshop_mcp::WRITE_EVIDENCE_NOTES),"missing evidence note identity or scope");
    ensure!(!note.trim().is_empty()&&note.len()<=2*1024*1024&&!uncertainty.trim().is_empty()&&uncertainty.len()<=4096&&(1..=16).contains(&receipts.len()),"invalid evidence review bounds");
    let mut sections=vec![section("mcp.review.evidence-note",vec![
        text("mcp.review.title",title),text("mcp.review.unit-id",unit_id),
        number("mcp.review.expected-revision",revision),text("mcp.review.target-fingerprint",target_fingerprint),
        number("mcp.review.source-count",receipts.len() as u64),
        text("mcp.review.note-text",note),text("mcp.review.uncertainty",uncertainty),
    ])];
    ensure!(receipts.iter().try_fold(0usize,|n,r|n.checked_add(r.text.len())).is_some_and(|n|n<=64*1024)&&
        receipts.iter().filter(|r|matches!(&r.selection.locator,AgentSourceLocator::AttachmentUtf8{..})).count()<=2,"evidence aggregate bounds");
    let mut sources=BTreeMap::from([(unit_id,(revision,target_fingerprint))]);
    let mut seen=BTreeSet::new();
    for (index,receipt) in receipts.iter().enumerate(){
        let selection=&receipt.selection;
        ensure!(!selection.unit_id.is_empty()&&selection.revision>0&&
            selection.length>0&&selection.length<=64*1024&&receipt.text.len()==selection.length as usize&&
            selection.offset.checked_add(u64::from(selection.length)).is_some_and(|end|end<=litshop_core::MAX_ATTACHMENT_RESOURCE_SOURCE)&&
            valid_digest(&receipt.manifest_fingerprint)&&
            valid_digest(&receipt.text_sha256)&&format!("{:x}",Sha256::digest(receipt.text.as_bytes()))==receipt.text_sha256&&
            seen.insert(serde_json::to_string(selection)?),"invalid or duplicate evidence receipt");
        let identity=(selection.revision,receipt.manifest_fingerprint.as_str());
        ensure!(*sources.entry(selection.unit_id.as_str()).or_insert(identity)==identity,"inconsistent source fingerprint/revision");
        let mut lines=vec![text("mcp.review.unit-id",&selection.unit_id),number("mcp.review.expected-revision",selection.revision)];
        match &selection.locator{
            AgentSourceLocator::Title=>lines.push(choice("mcp.review.source-kind","mcp.review.title")),
            AgentSourceLocator::Abstract=>lines.push(choice("mcp.review.source-kind","mcp.review.abstract")),
            AgentSourceLocator::Note{note_id}=>{
                ensure!(!note_id.is_empty(),"missing source note identity");
                lines.push(choice("mcp.review.source-kind","mcp.review.evidence-source-note"));
                lines.push(text("mcp.review.note-id",note_id));
            },
            AgentSourceLocator::Annotation{annotation_id,comment}=>{
                ensure!(!annotation_id.is_empty(),"missing source annotation identity");
                lines.push(choice("mcp.review.source-kind","mcp.review.evidence-source-annotation"));
                lines.push(text("mcp.review.annotation-id",annotation_id));
                lines.push(choice("mcp.review.annotation-comment",if *comment{"mcp.review.yes"}else{"mcp.review.no"}));
            },
            AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=>{
                ensure!(!attachment_id.is_empty()&&*version>0&&valid_digest(sha256)&&scope.split_ascii_whitespace().any(|s|s==litshop_mcp::ATTACHMENT_SCOPE),"invalid attachment source or missing permission");
                lines.push(choice("mcp.review.source-kind","mcp.review.evidence-source-attachment"));
                lines.push(text("mcp.review.attachment-id",attachment_id));
                lines.push(number("mcp.review.attachment-version",*version));
                lines.push(text("mcp.review.content-digest",sha256));
            },
        }
        lines.extend([number("mcp.review.byte-offset",selection.offset),row("mcp.review.byte-length",ReviewValue::Bytes(u64::from(selection.length))),
            text("mcp.review.quote",&receipt.text),text("mcp.review.quote-digest",&receipt.text_sha256),
            text("mcp.review.manifest-fingerprint",&receipt.manifest_fingerprint)]);
        sections.push(ReviewSection{heading:"mcp.review.source-receipt",ordinal:Some(index+1),lines});
    }
    Ok(sections)
}
/// Only typed, fully reviewed variants receive a compact view. Other
/// mutation types retain the original full raw plan display. Never fall back
/// to a partial summary if a supported variant is invalid.
pub(super) fn compact_review(
    client_name:&str,client_id:&str,scope:&str,plan:&MutationPlan
)->Result<Option<Vec<ReviewSection>>> {
    let mut sections=match plan{
        MutationPlan::AddStagedAttachment{unit_id,title,reviewed_current_revision,stage_id,client_operation_id,media_type,category,ingest}=>
            attachment_summary(unit_id,title,*reviewed_current_revision,ingest,Some((stage_id,client_operation_id,media_type,category)))?,
        MutationPlan::AddAttachment{unit_id,title,reviewed_current_revision,ingest}=>
            attachment_summary(unit_id,title,*reviewed_current_revision,ingest,None)?,
        MutationPlan::MetadataBatch{review}=>batch_summary(review)?,
        MutationPlan::AddEvidenceNote{unit_id,title,expected_revision,target_manifest_fingerprint,text,uncertainty,receipts}=>evidence_summary(unit_id,title,*expected_revision,target_manifest_fingerprint,text,uncertainty,receipts,scope)?,
        _=>return Ok(None),
    };
    sections.insert(0,identity(client_name,client_id,scope));
    Ok(Some(sections))
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::{MetadataEditBatchStatus,MetadataEditEntryStatus};
    use litshop_mcp::{BatchReviewEntry,BatchTagChange,FieldChange};

    fn values(sections:&[ReviewSection],label:&str)->Vec<ReviewValue>{
        sections.iter().flat_map(|s|s.lines.iter()).filter_map(|line|match line{
            ReviewLine::Value{label:l,value}if *l==label=>Some(value.clone()),_=>None
        }).collect()
    }
    fn only(sections:&[ReviewSection],label:&str)->ReviewValue{
        let v=values(sections,label);assert_eq!(v.len(),1,"{label}");v[0].clone()
    }
    fn digest(c:char)->String{std::iter::repeat_n(c,64).collect()}
    #[test]
    fn staged_attachment_review_preserves_every_exact_digest_identity_and_revision(){
        let original=AttachmentIngestPlan{
            operation_id:"operation-owned".into(),unit_id:"unit-owned".into(),expected_revision:3,
            expected_manifest_sha256:digest('a'),attachment_id:"attachment-owned".into(),
            file_name:"文档\u{202e} suffix.pdf".into(),size:524293,sha256:digest('b'),target_manifest_sha256:digest('c'),
        };
        let plan=MutationPlan::AddStagedAttachment{
            unit_id:original.unit_id.clone(),title:"Unchanged title\u{200f}".into(),reviewed_current_revision:5,
            stage_id:"stage-owned".into(),client_operation_id:"caller-op-owned".into(),
            media_type:"application/pdf".into(),category:"original".into(),ingest:original.clone(),
        };
        let rows=compact_review("client\u{202e}name","client-owned","library:read item:write:attachments:staged",&plan).unwrap().unwrap();
        for (label,value) in [
            ("mcp.review.client","client\u{202e}name"),
            ("oauth.client-id","client-owned"),
            ("oauth.raw-scope","library:read item:write:attachments:staged"),
            ("mcp.review.title","Unchanged title\u{200f}"),
            ("mcp.review.unit-id",original.unit_id.as_str()),
            ("mcp.review.filename",original.file_name.as_str()),
            ("mcp.review.content-digest",original.sha256.as_str()),
            ("mcp.review.operation-id",original.operation_id.as_str()),
            ("mcp.review.attachment-id",original.attachment_id.as_str()),
            ("mcp.review.before-digest",original.expected_manifest_sha256.as_str()),
            ("mcp.review.after-digest",original.target_manifest_sha256.as_str()),
            ("mcp.review.stage-id","stage-owned"),
            ("mcp.review.client-operation","caller-op-owned"),
            ("mcp.review.media-type","application/pdf"),
            ("mcp.review.category","original"),
        ]{assert_eq!(only(&rows,label),ReviewValue::Text(value.into()));}
        assert_eq!(only(&rows,"mcp.review.size"),ReviewValue::Bytes(524293));
        assert_eq!(only(&rows,"mcp.review.current-revision"),ReviewValue::Number(5));
        assert_eq!(only(&rows,"mcp.review.expected-revision"),ReviewValue::Number(3));
        let mut bad=plan.clone();
        if let MutationPlan::AddStagedAttachment{ingest,..}=&mut bad{ingest.sha256="truncated".into();}
        assert!(compact_review("client","id","scope",&bad).is_err());
        let mut bad=plan.clone();
        if let MutationPlan::AddStagedAttachment{unit_id,..}=&mut bad{*unit_id="wrong unit".into();}
        assert!(compact_review("client","id","scope",&bad).is_err());
        let mut bad=plan;
        if let MutationPlan::AddStagedAttachment{category,..}=&mut bad{*category="derived".into();}
        assert!(compact_review("client","id","scope",&bad).is_err());
        let direct=MutationPlan::AddAttachment{unit_id:original.unit_id.clone(),title:"direct".into(),reviewed_current_revision:3,ingest:original};
        let direct_rows=compact_review("client","id","scope",&direct).unwrap().unwrap();
        assert!(values(&direct_rows,"mcp.review.stage-id").is_empty());
    }

    #[test]
    fn evidence_review_is_exact_and_fail_closed_for_all_locator_kinds(){
        use litshop_core::AgentSourceSelection;
        let quote="来源🧪\n\u{202e}可信";
        let note="An exact proposal\n".repeat(100)+" trailing ";
        let uncertainty="Uncertain\u{200f} suffix";
        let sources=vec![AgentSourceLocator::Title,AgentSourceLocator::Abstract,AgentSourceLocator::Note{note_id:"note-owned".into()},
            AgentSourceLocator::Annotation{annotation_id:"annotation-owned".into(),comment:true},
            AgentSourceLocator::AttachmentUtf8{attachment_id:"file-owned".into(),version:7,sha256:digest('f')}];
        let receipts=sources.into_iter().enumerate().map(|(i,locator)|AgentSourceSnapshot{
            selection:AgentSourceSelection{unit_id:"owned-unit".into(),revision:5,locator,offset:i as u64*100,length:quote.len() as u32},
            manifest_fingerprint:digest('b'),text_sha256:format!("{:x}",Sha256::digest(quote.as_bytes())),text:quote.into(),
        }).collect::<Vec<_>>();
        let scope=format!("library:read item:write:evidence_notes {}",litshop_mcp::ATTACHMENT_SCOPE);
        let plan=MutationPlan::AddEvidenceNote{unit_id:"owned-unit".into(),title:"Title".into(),expected_revision:5,target_manifest_fingerprint:digest('b'),text:note.clone(),uncertainty:uncertainty.into(),receipts:receipts.clone()};
        let rows=compact_review("client","id",&scope,&plan).unwrap().unwrap();
        assert_eq!(only(&rows,"mcp.review.note-text"),ReviewValue::Text(note));
        assert_eq!(only(&rows,"mcp.review.uncertainty"),ReviewValue::Text(uncertainty.into()));
        assert_eq!(values(&rows,"mcp.review.quote"),vec![ReviewValue::Text(quote.into());5]);
        assert_eq!(values(&rows,"mcp.review.manifest-fingerprint"),vec![ReviewValue::Text(digest('b'));5]);
        assert_eq!(values(&rows,"mcp.review.quote-digest"),vec![ReviewValue::Text(receipts[0].text_sha256.clone());5]);
        assert_eq!(values(&rows,"mcp.review.byte-offset"),(0..5).map(|i|ReviewValue::Number(i*100)).collect::<Vec<_>>());
        assert_eq!(values(&rows,"mcp.review.byte-length"),vec![ReviewValue::Bytes(quote.len() as u64);5]);
        assert_eq!(only(&rows,"mcp.review.note-id"),ReviewValue::Text("note-owned".into()));
        assert_eq!(only(&rows,"mcp.review.annotation-id"),ReviewValue::Text("annotation-owned".into()));
        assert_eq!(only(&rows,"mcp.review.annotation-comment"),ReviewValue::Label("mcp.review.yes"));
        assert_eq!(only(&rows,"mcp.review.attachment-id"),ReviewValue::Text("file-owned".into()));
        assert_eq!(only(&rows,"mcp.review.attachment-version"),ReviewValue::Number(7));
        assert_eq!(only(&rows,"mcp.review.content-digest"),ReviewValue::Text(digest('f')));
        assert!(compact_review("client","id","library:read item:write:evidence_notes",&plan).is_err());
        assert!(compact_review("client","id",litshop_mcp::ATTACHMENT_SCOPE,&plan).is_err());
        let mut cross=plan.clone();
        if let MutationPlan::AddEvidenceNote{receipts,..}=&mut cross{
            receipts[0].selection.unit_id="external-unit".into();
            receipts[0].selection.revision=9;
            receipts[0].manifest_fingerprint=digest('c');
        }
        let rows=compact_review("client","id",&scope,&cross).unwrap().unwrap();
        assert_eq!(only(&rows,"mcp.review.target-fingerprint"),ReviewValue::Text(digest('b')));
        assert!(values(&rows,"mcp.review.unit-id").contains(&ReviewValue::Text("external-unit".into())));
        assert!(values(&rows,"mcp.review.expected-revision").contains(&ReviewValue::Number(9)));
        assert!(values(&rows,"mcp.review.manifest-fingerprint").contains(&ReviewValue::Text(digest('c'))));
        for i in 0..7{
            let mut altered=plan.clone();
            if let MutationPlan::AddEvidenceNote{receipts, ..}=&mut altered{
                match i{
                    0=>receipts[0].text.push('x'),1=>receipts[0].selection.length+=1,
                    2=>receipts[0].selection.unit_id=String::new(),3=>receipts[0].selection.revision=4,
                    4=>receipts[0].manifest_fingerprint=digest('c'),5=>receipts[0].text_sha256=digest('d'),
                    _=>receipts.push(receipts[0].clone()),
                }
            }
            assert!(compact_review("client","id",&scope,&altered).is_err(),"malformation {i}");
        }
    }

    fn batch()->BatchReview{
        BatchReview{action:BatchAction::Resume,status:MetadataEditBatchStatus{
            operation_id:"batch-owned".into(),plan_sha256:digest('d'),terminal:None,
            entries:vec![
                MetadataEditEntryStatus{unit_id:"a".into(),expected_revision:7,state:MetadataEditState::ObservedExactAfter},
                MetadataEditEntryStatus{unit_id:"b".into(),expected_revision:9,state:MetadataEditState::Pending},
            ],
        },entries:vec![
            BatchReviewEntry{unit_id:"a".into(),title:"Before title".into(),expected_revision:7,
                fields:vec![FieldChange{field:"title".into(),before:Some("Before title".into()),after:Some("After title\u{202e}".into())},
                    FieldChange{field:"doi".into(),before:Some(String::new()),after:None}],
                tags:Some(BatchTagChange{before:vec!["one".into(),"one".into(),"space\u{00a0}tag".into()],after:vec![]})},
            BatchReviewEntry{unit_id:"b".into(),title:"Other".into(),expected_revision:9,
                fields:vec![FieldChange{field:"publication".into(),before:None,after:Some("Journal".into())}],tags:None},
        ],accept_equivalent:true,completion_model:"Independent document commits; partial completion is possible. Abort stops remaining work and never reverts committed revisions."}
    }
    #[test]
    fn batch_review_preserves_exact_ordered_fields_tags_null_empty_and_status(){
        let review=batch();let plan=MutationPlan::MetadataBatch{review:review.clone()};
        let rows=compact_review("name","client","library:read item:write:batch_metadata",&plan).unwrap().unwrap();
        assert_eq!(only(&rows,"mcp.review.operation-id"),ReviewValue::Text(review.status.operation_id.clone()));
        assert_eq!(only(&rows,"mcp.review.plan-digest"),ReviewValue::Text(review.status.plan_sha256.clone()));
        assert_eq!(only(&rows,"mcp.review.action"),ReviewValue::Label("mcp.review.resume"));
        assert_eq!(only(&rows,"mcp.review.accept-equivalent"),ReviewValue::Label("mcp.review.yes"));
        assert_eq!(only(&rows,"mcp.review.document-count"),ReviewValue::Number(2));
        let docs=rows.iter().filter(|s|s.heading=="mcp.review.document").collect::<Vec<_>>();
        assert_eq!(docs.len(),2);assert_eq!(docs[0].ordinal,Some(1));assert_eq!(docs[1].ordinal,Some(2));
        for (i,doc) in docs.iter().enumerate(){
            let entry=&review.entries[i];let status=&review.status.entries[i];
            assert_eq!(doc.lines[0],text("mcp.review.title",&entry.title));
            assert_eq!(doc.lines[1],text("mcp.review.unit-id",&entry.unit_id));
            assert_eq!(doc.lines[2],number("mcp.review.expected-revision",entry.expected_revision));
            assert_eq!(doc.lines[3],choice("mcp.review.status",state_key(&status.state)));
            let changes=&doc.lines[4..];
            assert_eq!(changes.len(),entry.fields.len()+usize::from(entry.tags.is_some()));
            for (j,field) in entry.fields.iter().enumerate(){
                assert_eq!(changes[j],ReviewLine::Change{label:field_key(&field.field).unwrap(),before:ReviewValue::Optional(field.before.clone()),after:ReviewValue::Optional(field.after.clone())});
            }
            if let Some(tags)=&entry.tags{
                assert_eq!(changes.last().unwrap(),&ReviewLine::Change{label:"mcp.review.tags",before:ReviewValue::List(tags.before.clone()),after:ReviewValue::List(tags.after.clone())});
            }
        }
        // Typed projection is strict; a compact display may not silently omit
        // a mismatched receipt entry, unknown field or duplicate row.
        for kind in 0..7{
            let mut altered=review.clone();
            match kind{
                0=>altered.status.entries[0].expected_revision=999,
                1=>altered.entries[0].fields[0].field="unrecognized".into(),
                2=>{let duplicate=altered.entries[0].fields[0].clone();altered.entries[0].fields.push(duplicate);},
                3=>{altered.status.entries.pop();},
                4=>{altered.accept_equivalent=false;},
                5=>{altered.status.terminal=Some(MetadataEditTerminal::Completed);},
                _=>{altered.status.entries[1].state=MetadataEditState::Conflict;},
            }
            assert!(compact_review("name","client","scope",&MutationPlan::MetadataBatch{review:altered}).is_err());
        }
    }
}
