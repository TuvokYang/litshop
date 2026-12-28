use super::*;
#[path="mcp_review_model.rs"]
mod review_model;
use review_model::{ReviewLine,ReviewSection,ReviewValue};
struct MutationReview{
    fields:Vec<(String,String)>,
    lines:Vec<String>,
    compact:Option<Vec<ReviewSection>>,
}
/// Always validate the full exact escaped plan, even when its human-readable
/// projection is selected. An invalid typed projection must not fall back to
/// a potentially misleading partial review or allow approval.
fn mutation_review(r:&litshop_mcp::MutationRequest)->Result<MutationReview>{
    let (fields,lines)=mutation_review_parts(&r.client_name,&r.client_id,&r.scope,&r.plan)?;
    let compact=review_model::compact_review(&r.client_name,&r.client_id,&r.scope,&r.plan)?;
    // The raw display has its original 160 KiB bound; the compact rendering
    // is independently bounded because escaped multiline values can grow.
    if let Some(sections)=&compact{
        let mut visible_bytes=0usize;
        for section in sections{
            for line in &section.lines{
                let values=match line{ReviewLine::Value{value,..}=>vec![value],ReviewLine::Change{before,after,..}=>vec![before,after]};
                for value in values{
                    for chunk in value_lines(value,12){visible_bytes=visible_bytes.checked_add(chunk.len()+1).context("review size overflow")?;}
                }
                anyhow::ensure!(visible_bytes<=192*1024,"{}",crate::i18n::text("oauth.over-limit"));
            }
        }
    }
    Ok(MutationReview{fields,lines,compact})
}
/// Render the complete exact preview or deny. The serialized value is
/// compared after escaping invisible controls, so no data is dropped.
fn mutation_review_parts(client_name:&str,client_id:&str,scope:&str,plan:&litshop_mcp::MutationPlan)->Result<(Vec<(String,String)>,Vec<String>)>{
    use std::fmt::Write as _;
    let t=crate::i18n::text;
    anyhow::ensure!(client_name.len()<=200 && client_id.len()<=128 && scope.len()<=48*1024,"{}",t("oauth.over-limit"));
    let original=serde_json::to_value(plan)?;
    let json=serde_json::to_string_pretty(&original)?;
    let mut visible=String::new();
    for c in json.chars(){
        if c!='\n' && (c.is_control() || (c.is_whitespace()&&c!=' ') || matches!(c,'\u{00ad}'|'\u{034f}'|'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{e0000}'..='\u{e007f}')){
            let mut utf16=[0u16;2];
            for u in c.encode_utf16(&mut utf16){write!(&mut visible,"\\u{:04X}",u)?;}
        }else{visible.push(c);}
    }
    anyhow::ensure!(serde_json::from_str::<serde_json::Value>(&visible)?==original,"{}",t("oauth.over-limit"));
    let fields=vec![(t("oauth.client-name").into(),client_name.to_owned()),(t("oauth.client-id").into(),client_id.to_owned()),(t("oauth.raw-scope").into(),scope.to_owned())];
    let bytes=visible.len()+fields.iter().map(|(k,v):&(String,String)|k.len()+approval_visible(v).len()).sum::<usize>();
    anyhow::ensure!(bytes<=160*1024,"{}",t("oauth.over-limit"));
    let mut lines=Vec::new();
    for row in visible.lines(){let mut line=String::new();let mut width=0;for c in row.chars(){let w=if c.is_ascii(){1}else{2};if width+w>80&&!line.is_empty(){lines.push(std::mem::take(&mut line));width=0;}line.push(c);width+=w;}lines.push(line);}
    Ok((fields,lines))
}
/// Wrap an already escaped value without dropping any characters.
fn wrap_visible(visible:&str,columns:usize)->Vec<String>{
    let mut lines=Vec::new();let mut current=String::new();let mut width=0;
    for c in visible.chars(){
        let w=if c.is_ascii(){1}else{2};
        if width+w>columns&&!current.is_empty(){lines.push(std::mem::take(&mut current));width=0;}
        current.push(c);width+=w;
    }
    if !current.is_empty()||lines.is_empty(){lines.push(current);}
    lines
}
fn quote_visible(s:&str)->String{
    // Preserve backslashes, quote boundaries and visually ambiguous control
    // characters. Empty string ("") and missing value (∅) remain distinct.
    format!("\"{}\"",approval_visible(s).replace('"',"\\\""))
}
fn value_lines(value:&ReviewValue,columns:usize)->Vec<String>{
    let t=crate::i18n::text;
    match value{
        ReviewValue::Text(s)=>wrap_visible(&if s.is_empty()||s=="\"\""{quote_visible(s)}else{approval_visible(s)},columns),
        ReviewValue::Number(n)=>vec![n.to_string()],
        ReviewValue::Bytes(n)=>vec![format!("{n} B")],
        ReviewValue::Label(key)=>wrap_visible(t(key),columns),
        ReviewValue::Optional(Some(s))=>wrap_visible(&quote_visible(s),columns),
        ReviewValue::Optional(None)=>vec![format!("∅ ({})",t("mcp.review.unset"))],
        ReviewValue::List(values)=>{
            if values.is_empty(){return vec!["[]".into()];}
            // One quoted value per row: delimiters inside tags and repeated
            // exact tags cannot collapse into an ambiguous joined string.
            values.iter().flat_map(|value|wrap_visible(&quote_visible(value),columns)).collect()
        }
    }
}
fn review_label(label:&str,width:f32)->Div{
    div().w(px(width)).flex_shrink_0().text_sm().whitespace_normal().text_color(rgb(MUTED)).child(crate::i18n::text(label))
}
fn review_value(value:&ReviewValue,columns:usize)->Div{
    div().min_w_0().flex().flex_col().text_sm().text_color(rgb(INK))
        .children(value_lines(value,columns).into_iter().map(|line|div().whitespace_normal().child(line)))
}
fn visible_columns(available:f32,maximum:usize)->usize {
    // Conservative character-cell width; wrapped lines never elide suffixes.
    ((available/8.).floor().max(12.) as usize).min(maximum)
}
fn change_column(value:&ReviewValue,before:bool,columns:usize)->Div{
    let t=crate::i18n::text;
    div().min_w_0().flex().flex_col().p_1().rounded_sm().bg(rgb(if before{0xF4F6F8}else{0xEAF3F9}))
        .child(muted(t(if before{"mcp.review.before"}else{"mcp.review.after"})))
        .child(review_value(value,columns))
}
fn compact_section(section:&ReviewSection,width:f32)->Div{
    let t=crate::i18n::text;
    let stacked=width<440.;
    let label_width=if width>=620.{142.}else{112.};
    let value_width=(width-36.-if stacked{0.}else{label_width}).max(96.);
    let value_columns=visible_columns(value_width,80);
    let side_by_side=width>=560.;
    let change_columns=visible_columns(if side_by_side{(value_width-24.)/2.}else{value_width-16.},64);
    let title=if let Some(n)=section.ordinal{format!("{} {n}",t(section.heading))}else{t(section.heading).into()};
    div().flex().flex_col().gap_1().px_2().py_1().bg(rgb(0xFFFFFF)).rounded_md().border_1().border_color(rgb(BORDER))
        .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
        .children(section.lines.iter().map(|line|match line{
            ReviewLine::Value{label,value}=>{
                let row=div().flex().items_start().gap_1();
                if stacked{row.flex_col().child(review_label(label,label_width)).child(review_value(value,value_columns))}
                else{row.child(review_label(label,label_width)).child(review_value(value,value_columns).flex_1())}
            }
            ReviewLine::Change{label,before,after}=>{
                let pair=div().flex().gap_2().min_w_0();
                let pair=if side_by_side{pair.child(change_column(before,true,change_columns).flex_1()).child(change_column(after,false,change_columns).flex_1())}
                    else{pair.flex_col().child(change_column(before,true,change_columns)).child(change_column(after,false,change_columns))};
                let row=div().flex().items_start().gap_1();
                if stacked{row.flex_col().child(review_label(label,label_width)).child(pair.w_full())}
                else{row.child(review_label(label,label_width)).child(pair.flex_1())}
            }
        }))
}
fn compact_lines(sections:&[ReviewSection],width:f32)->Div{
    let body=div().flex().flex_col().gap_2();
    if width>=920.&&sections.len()==3&&sections[1].heading=="mcp.review.attachment"{
        let half=(width-8.)/2.;
        // At desktop width place the target/content next to identity/checksum
        // data, rather than forcing a long single column to scroll.
        body.child(div().flex().items_start().gap_2()
            .child(compact_section(&sections[1],half).flex_1().min_w_0())
            .child(div().flex_1().min_w_0().flex().flex_col().gap_2()
                .child(compact_section(&sections[0],half))
                .child(compact_section(&sections[2],half))))
    }else if width>=920.&&sections.len()>=3&&sections[1].heading=="mcp.review.batch"{
        let half=(width-8.)/2.;
        body.child(div().flex().items_start().gap_2()
            .child(compact_section(&sections[0],half).flex_1().min_w_0())
            .child(compact_section(&sections[1],half).flex_1().min_w_0()))
            .children(sections[2..].iter().map(|section|compact_section(section,width)))
    }else{
        body.children(sections.iter().map(|section|compact_section(section,width)))
    }
}
fn raw_lines(fields:Vec<(String,String)>,lines:Vec<String>,width:f32)->Div{
    let columns=visible_columns(width-24.,80);
    div().flex().flex_col().gap_1()
        .children(fields.into_iter().map(|(k,v)|div().flex().flex_col().gap_1().child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(k)).children(approval_chunks(&v).into_iter().flat_map(|line|wrap_visible(&line,columns)).map(|line|muted(line)))))
        .children(lines.into_iter().flat_map(|line|wrap_visible(&line,columns)).map(|line|muted(line)))
}
fn batch_receipt_message(batch:&litshop_core::MetadataEditBatchStatus)->String{
    use litshop_core::{MetadataEditState as S,MetadataEditTerminal as T};
    let t=crate::i18n::text;
    let terminal=match &batch.terminal{
        Some(T::Completed)=>"status.mcp-batch-completed",
        Some(T::CompletedWithEquivalent)=>"status.mcp-batch-completed-equivalent",
        Some(T::Aborted)=>"status.mcp-batch-aborted",
        None=>"status.mcp-batch-nonterminal",
    };
    let mut parts=vec![t("status.mcp-batch-receipt").to_owned(),t(terminal).to_owned()];
    for (state,key) in [
        (S::Committed,"status.mcp-batch-count-committed"),
        (S::ObservedExactAfter,"status.mcp-batch-count-equivalent"),
        (S::AuthorityCommittedProjectionPending,"status.mcp-batch-count-projection"),
        (S::Conflict,"status.mcp-batch-count-conflict"),
        (S::Pending,"status.mcp-batch-count-pending"),
        (S::AbortedPending,"status.mcp-batch-count-aborted"),
    ]{
        let n=batch.entries.iter().filter(|e|e.state==state).count();
        if n>0{parts.push(format!("{} {}",t(key),n));}
    }
    parts.join(" · ")
}
impl Workbench {
    fn decide_mutation(&mut self, id: &str, approve: bool, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.mutations
                .front()
                .is_some_and(|p| p.request.request_id == id),
            "写入请求已过期或变化"
        );
        if approve {
            mutation_review(&self.mutations.front().expect("checked request").request)?;
            anyhow::ensure!(
                self.mcp_shutdown
                    .as_ref()
                    .is_some_and(|s| !s.load(Ordering::Acquire)),
                "MCP 服务已关闭"
            );
            anyhow::ensure!(
                self.job.is_none() && self.library.is_some(),
                "当前文献库有后台写任务；稍后确认或拒绝"
            );
            anyhow::ensure!(self.guard_switch(cx), "先保存或取消笔记/元数据草稿");
        }
        let pending = self.mutations.pop_front().expect("checked request");
        if !approve || Instant::now() >= pending.expires_at {
            let _ = pending
                .reply
                .try_send(Err(anyhow!("native write request denied or expired")));
            return Ok(());
        }
        let request = pending.request;
        let reply = pending.reply;
        self.start_job(
            "执行已逐次确认的 MCP 写入",
            false,
            move |lib, _| match request.apply(lib) {
                Ok(result) => {
                    let _ = reply.try_send(Ok(result.clone()));
                    let mut message=if let Some(batch)=&result.batch{
                        batch_receipt_message(batch)
                    }else{format!("MCP 写入已提交：{} · 文献 {} · 修订 {}",result.operation,result.unit_id,result.revision)};
                    if !result.warnings.is_empty(){message.push_str(" · ");message.push_str(crate::i18n::text("status.mcp-trash-rebuild"));}
                    Ok(jobs::Outcome::message(message))
                }
                Err(e) => {
                    let _ = reply.try_send(Err(anyhow!("{e:#}")));
                    Err(e)
                }
            },
            cx,
        )
    }
    pub fn render_mutation_approval(&self, window:&Window, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.mutations.front()?;
        let deny = p.request.request_id.clone();
        let approve = deny.clone();
        let review=mutation_review(&p.request);
        let complete=review.is_ok();
        let can_toggle=review.as_ref().ok().is_some_and(|r|r.compact.is_some());
        let exact=p.show_exact||!can_toggle;
        let width=(f32::from(window.viewport_size().width)-36.).max(96.);
        let body=match review{
            Ok(review)=>if exact{raw_lines(review.fields,review.lines,width)}
                else if let Some(sections)=review.compact.as_ref(){compact_lines(sections,width)}
                else{div().child(muted(crate::i18n::text("mcp.review.invalid")))},
            Err(_)=>div().child(muted(crate::i18n::text("mcp.review.invalid"))),
        };
        let heading_key=match &p.request.plan{litshop_mcp::MutationPlan::TrashItem{..}=>"mcp.mutation.trash",litshop_mcp::MutationPlan::AddAttachment{..}|litshop_mcp::MutationPlan::AddStagedAttachment{..}=>"mcp.mutation.attachment",litshop_mcp::MutationPlan::MetadataBatch{..}=>"mcp.mutation.batch",litshop_mcp::MutationPlan::AddEvidenceNote{..}=>"mcp.mutation.evidence-note",_=>"ui.mcp-write-ui.mcp-write-request-each-change-requires-approval"};
        let toggle_id=p.request.request_id.clone();
        let scroll_id=SharedString::from(format!("mcp-mutation-preview-{}-{exact}",p.request.request_id));
        let can_confirm=complete&&self.job.is_none()&&self.library.is_some()&&Instant::now()<p.expires_at&&
            self.mcp_shutdown.as_ref().is_some_and(|s|!s.load(Ordering::Acquire));
        Some(
            div()
                .m_2()
                .p_2()
                .rounded_md()
                .bg(rgb(0xFFFDF8))
                .border_1()
                .border_color(rgb(0xDFB658))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().flex().items_center().justify_between()
                    .child(heading(crate::i18n::text(heading_key)))
                    .children(can_toggle.then(||button("mcp-review-toggle",crate::i18n::selected(crate::i18n::action(if exact{"mcp.review.summary"}else{"mcp.review.raw"}),exact))
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(p)=this.mutations.front_mut().filter(|p|p.request.request_id==toggle_id){
                                p.show_exact=!p.show_exact;
                                cx.notify();
                            }
                        })))))
                .when(matches!(&p.request.plan,litshop_mcp::MutationPlan::MetadataBatch{..}),|container|container.child(muted(crate::i18n::text("mcp.mutation.batch-model"))))
                .child(
                    div()
                        .id(scroll_id)
                        .max_h(px(if can_toggle{320.}else{220.}))
                        .overflow_y_scroll()
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("deny-mutation", crate::i18n::action("deny-mutation")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let res = this.decide_mutation(&deny, false, cx);
                                this.report(res, crate::i18n::text("status.mcp-write-request-denied"));
                                cx.notify();
                            },
                        )))
                        .children(can_confirm.then(|| {
                            button("approve-mutation", crate::i18n::selected(crate::i18n::action("approve-mutation"),true)).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let res = this.decide_mutation(&approve, true, cx);
                                    if let Err(e) = res {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                },
                            ))
                        }))
                        .children(self.job.is_some().then(|| muted(crate::i18n::text("ui.mcp-write-ui.confirm-after-the-background-write-finishes")))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_mutation_preview_preserves_exact_client_and_escapes_invisible_plan(){
        let title=format!("{}\u{202e}suffix\u{e0001}","x".repeat(150));
        let plan=litshop_mcp::MutationPlan::TrashItem{unit_id:"owned-id".into(),title,expected_revision:42,attachment_count:1,note_count:2,annotation_count:3};
        let client="x".repeat(180);
        let (fields,lines)=mutation_review_parts(&client,"owned-client","library:read item:write:trash",&plan).unwrap();
        assert_eq!(fields[0].1,client);
        let joined=lines.concat();assert!(joined.contains("\\u202E"));assert!(joined.contains("\\uDB40\\uDC01"));
        assert!(joined.contains("suffix"));assert!(joined.contains("42"));
        assert!(mutation_review_parts(&"a".repeat(201),"owned-client","library:read",&plan).is_err());
    }
    #[test]
    fn staged_and_batch_raw_views_remain_exact_even_with_narrow_wrapping(){
        let ingest=litshop_core::AttachmentIngestPlan{
            operation_id:"owned-operation".into(),unit_id:"owned-unit".into(),expected_revision:3,
            expected_manifest_sha256:"a".repeat(64),attachment_id:"owned-attachment".into(),
            file_name:"文档.pdf".into(),size:524293,sha256:"b".repeat(64),target_manifest_sha256:"c".repeat(64),
        };
        let staged=litshop_mcp::MutationPlan::AddStagedAttachment{
            unit_id:ingest.unit_id.clone(),title:"标题\u{202e}".into(),reviewed_current_revision:4,
            stage_id:"stage-owned".into(),client_operation_id:"caller-owned".into(),
            media_type:"application/pdf".into(),category:"original".into(),ingest,
        };
        let batch=litshop_mcp::MutationPlan::MetadataBatch{review:litshop_mcp::BatchReview{
            action:litshop_mcp::BatchAction::Apply,
            status:litshop_core::MetadataEditBatchStatus{operation_id:"batch-owned".into(),plan_sha256:"d".repeat(64),terminal:None,entries:vec![
                litshop_core::MetadataEditEntryStatus{unit_id:"owned-unit".into(),expected_revision:4,state:litshop_core::MetadataEditState::Pending},
            ]},
            entries:vec![litshop_mcp::BatchReviewEntry{unit_id:"owned-unit".into(),title:"Before".into(),expected_revision:4,
                fields:vec![litshop_mcp::FieldChange{field:"title".into(),before:Some("Before".into()),after:Some("After\u{2067} title".into())}],
                tags:Some(litshop_mcp::BatchTagChange{before:vec!["a,b".into()],after:vec![]})}],
            accept_equivalent:false,completion_model:"Independent document commits; partial completion is possible. Abort stops remaining work and never reverts committed revisions.",
        }};
        for plan in [staged,batch]{
            let (_,lines)=mutation_review_parts("owned client","owned-id","owned scope",&plan).unwrap();
            let raw=lines.concat();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap(),serde_json::to_value(&plan).unwrap());
            let narrow=lines.iter().flat_map(|line|wrap_visible(line,visible_columns(120.,80))).collect::<Vec<_>>().concat();
            assert_eq!(narrow,raw);
            assert!(review_model::compact_review("owned client","owned-id","owned scope",&plan).unwrap().is_some());
        }
    }
    #[test]
    fn evidence_note_raw_toggle_keeps_exact_quote_and_uncertainty_and_bounded_review(){
        use sha2::{Digest,Sha256};
        let quote="Exact source 🧪\u{202e} suffix\n";
        let receipt=litshop_core::AgentSourceSnapshot{
            selection:litshop_core::AgentSourceSelection{unit_id:"owned-unit".into(),revision:2,locator:litshop_core::AgentSourceLocator::Abstract,offset:10,length:quote.len() as u32},
            text:quote.into(),manifest_fingerprint:"a".repeat(64),text_sha256:format!("{:x}",Sha256::digest(quote.as_bytes())),
        };
        let scope="library:read item:write:evidence_notes";
        let plan=litshop_mcp::MutationPlan::AddEvidenceNote{unit_id:"owned-unit".into(),title:"Study".into(),expected_revision:2,target_manifest_fingerprint:"a".repeat(64),
            text:"Complete note\n trailing ".into(),uncertainty:"Uncertain\u{200b} suffix".into(),receipts:vec![receipt]};
        let (_,lines)=mutation_review_parts("owned client","owned-id",scope,&plan).unwrap();
        let exact=lines.iter().flat_map(|line|wrap_visible(line,visible_columns(120.,80))).collect::<Vec<_>>().concat();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&exact).unwrap(),serde_json::to_value(&plan).unwrap());
        let compact=review_model::compact_review("owned client","owned-id",scope,&plan).unwrap().unwrap();
        let quote_row=compact.iter().flat_map(|s|&s.lines).find_map(|l|match l{ReviewLine::Value{label:"mcp.review.quote",value}=>Some(value),_=>None}).unwrap();
        assert_eq!(value_lines(quote_row,12).concat(),approval_visible(quote));
        let mut excessive=plan;
        if let litshop_mcp::MutationPlan::AddEvidenceNote{text,..}=&mut excessive{*text="x".repeat(160*1024);}
        assert!(mutation_review_parts("owned client","owned-id",scope,&excessive).is_err());
    }
    #[test]
    fn compact_change_values_keep_invisible_controls_null_empty_and_tag_boundaries(){
        let raw="prefix\\\"suffix\u{202e}\n\u{200f}";
        let quoted=quote_visible(raw);
        let chunks=value_lines(&ReviewValue::Optional(Some(raw.into())),8);
        assert_eq!(chunks.concat(),quoted);
        assert!(quoted.contains("202E")&&quoted.contains("200F")&&quoted.contains("000A"));
        assert_eq!(value_lines(&ReviewValue::Optional(Some(String::new())),44),vec!["\"\"".to_owned()]);
        assert_ne!(value_lines(&ReviewValue::Optional(None),44),value_lines(&ReviewValue::Optional(Some(String::new())),44));
        let tags=vec!["a,b".to_owned(),"a,b".to_owned(),"line\nvalue".to_owned()];
        let exact=value_lines(&ReviewValue::List(tags.clone()),128);
        assert_eq!(exact,tags.iter().map(|tag|quote_visible(tag)).collect::<Vec<_>>());
        assert_eq!(value_lines(&ReviewValue::List(vec![]),44),vec!["[]".to_owned()]);
        assert_eq!(value_lines(&ReviewValue::Bytes(524293),44),vec!["524293 B".to_owned()]);
    }
    #[test]
    fn partial_batch_receipt_never_claims_all_documents_committed(){
        use litshop_core::{MetadataEditBatchStatus,MetadataEditState,MetadataEditEntryStatus};
        let receipt=MetadataEditBatchStatus{operation_id:"owned".into(),plan_sha256:"0".repeat(64),terminal:None,entries:vec![
            MetadataEditEntryStatus{unit_id:"a".into(),expected_revision:1,state:MetadataEditState::Committed},
            MetadataEditEntryStatus{unit_id:"b".into(),expected_revision:1,state:MetadataEditState::AuthorityCommittedProjectionPending},
            MetadataEditEntryStatus{unit_id:"c".into(),expected_revision:1,state:MetadataEditState::Pending},
        ]};
        let message=batch_receipt_message(&receipt);let t=crate::i18n::text;
        assert!(message.contains(t("status.mcp-batch-nonterminal")));
        assert!(message.contains(&format!("{} 1",t("status.mcp-batch-count-committed"))));
        assert!(message.contains(&format!("{} 1",t("status.mcp-batch-count-projection"))));
        assert!(message.contains(&format!("{} 1",t("status.mcp-batch-count-pending"))));
        assert!(!message.contains("修订 0")&&!message.contains("owned"));
    }

}
