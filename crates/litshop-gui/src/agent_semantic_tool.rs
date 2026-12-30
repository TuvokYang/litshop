//! Owner-facing projections only. No approval decision is inferred from a label.
use super::*;
use serde_json::Value;
use litshop_plugins::lifecycle_wire::{self, LifecycleCall, CompletionOutcome};

/// Only these launch-reviewed local disclosures can use the same consent
/// as native transport. Unknown/future names and all external actions fail closed.
pub(super) use litshop_plugins::research_xml::{session_read,session_control};
pub(super) fn covered(name: &str) -> bool { session_read(name) || session_control(name) }

/// Ordinary text remains readable; don't let bidi controls or literal escape
/// sequences spoof direction or masquerade as hidden characters in a review.
pub(super) fn prose(text: &str) -> String {
    text.split('\n').map(approval_visible).collect::<Vec<_>>().join("\n")
}
pub(super) struct Report { pub title: &'static str, pub body: String, pub lines: Vec<String> }
pub(super) fn report(name: &str, args: &Value) -> Option<Report> {
    Some(match lifecycle_wire::parse(name, args).ok()? {
        LifecycleCall::Complete(r) => Report {
            title: match r.outcome { CompletionOutcome::Completed => "lifecycle.complete", CompletionOutcome::Blocked => "lifecycle.card.blocked", CompletionOutcome::Failed => "lifecycle.card.failed" },
            body: prose(&r.report),
            lines: r.checklist.iter().map(|i| format!("{}  {}", if i.done {"✓"} else {"□"}, prose(&i.item)))
                .chain(r.dependencies.iter().map(|d| format!("{}  {}: {}", if d.resolved {"✓"} else {"□"},i18n::compact("lifecycle.card.dependency"), approval_visible(&d.id)))).collect(),
        },
        LifecycleCall::Descriptor(r) => Report { title:"lifecycle.phase", body:prose(&r.summary), lines:vec![prose(&r.title)] },
        LifecycleCall::Phase(r) => Report { title:"lifecycle.phase", body:prose(&r.report), lines:vec![prose(&r.phase)] },
        LifecycleCall::Ask(q) => Report { title:"lifecycle.question", body:prose(&q.question), lines:q.options.iter().map(|o|format!("•  {}",prose(&o.label))).collect() },
    })
}
#[derive(Debug,PartialEq,Eq)]
enum Block { Heading(String),Paragraph(String),Bullet(String),Code(String) }
/// Deliberately local typography rather than a web page. No HTML, external
/// image fetches, URI-opening actions, script evaluation or tool re-dispatch.
fn report_blocks(body:&str)->Vec<Block>{
    let mut out=Vec::new();let mut para=Vec::new();let mut code:Option<Vec<String>>=None;
    let flush=|out:&mut Vec<Block>,para:&mut Vec<&str>|{
        if !para.is_empty(){out.push(Block::Paragraph(para.join("\n")));para.clear();}
    };
    for line in body.lines(){
        if let Some(lines)=code.as_mut(){
            if line.trim()=="```"{out.push(Block::Code(code.take().unwrap().join("\n")));}else{lines.push(line.to_owned());}
            continue;
        }
        if line.starts_with("```"){flush(&mut out,&mut para);code=Some(Vec::new());continue;}
        if line.trim().is_empty(){flush(&mut out,&mut para);continue;}
        let n=line.bytes().take_while(|b|*b==b'#').count();
        if (1..=6).contains(&n)&&line[n..].starts_with(' '){
            flush(&mut out,&mut para);out.push(Block::Heading(line[n+1..].to_string()));
        }else if let Some(item)=line.strip_prefix("- ").or_else(||line.strip_prefix("* ")){
            flush(&mut out,&mut para);out.push(Block::Bullet(item.to_owned()));
        }else{para.push(line);}
    }
    flush(&mut out,&mut para);if let Some(lines)=code{out.push(Block::Code(lines.join("\n")));}out
}
impl Report {
    pub fn render(self)->Div { self.render_with_width(None) }
    /// Transcript report body only. Consent/review rendering retains its
    /// existing independent layout and exact argument presentation.
    pub(super) fn render_transcript(self,width:f32)->Div { self.render_with_width(Some(width)) }
    fn render_with_width(self,width:Option<f32>)->Div {
        let fit=|block:Div|block.when_some(width,|d,w|d.w(px(w)).max_w(gpui::relative(1.)).min_w_0().whitespace_normal());
        div().min_w_0().flex().flex_col().gap_1()
            .when(width.is_none(),|d|d.w_full().pl(px(22.)))
            .when_some(width,|d,w|d.flex_none().w(px(w)))
            .children(report_blocks(&self.body).into_iter().map(|block|fit(match block{
                Block::Heading(text)=>div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(ds::INK)).child(text),
                Block::Paragraph(text)=>div().text_sm().text_color(rgb(ds::INK)).child(text),
                Block::Bullet(text)=>div().text_sm().text_color(rgb(ds::INK)).child(format!("•  {text}")),
                Block::Code(text)=>div().text_xs().font_family("monospace").text_color(rgb(ds::INK)).child(text),
            })))
            .children(self.lines.into_iter().map(|line|fit(div().text_xs().text_color(rgb(ds::MUTED)).child(line))))
    }
}

fn field_name(key:&str)->String {
    let label=match key {
        "path"=>"lifecycle.card.path","query"=>"lifecycle.card.query","text"|"content"=>"lifecycle.card.text",
        "title"=>"lifecycle.card.title","id"=>"research.write.item","old"=>"research.write.before","new"=>"research.write.after",
        "expected_revision"=>"research.write.revision", _=>return approval_visible(key),
    };
    i18n::compact(label).into()
}
/// A structured display of exact data; nested field/index boundaries and
/// empty values remain visible. This never changes the underlying request.
pub(super) fn semantic_rows(value:&Value)->Vec<(String,String)> {
    fn walk(value:&Value,path:String,out:&mut Vec<(String,String)>) {
        match value {
            Value::Object(map) if !map.is_empty() => for (k,v) in map {
                let key=if !k.is_empty()&&k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'){field_name(k)}else{super::agent_review_view::exact_json(&Value::String(k.clone()))}; let next=if path.is_empty(){key}else{format!("{path} › {key}")};
                walk(v,next,out);
            },
            Value::Array(a) if !a.is_empty()=>for (n,v) in a.iter().enumerate(){walk(v,format!("{path} [{}]",n+1),out);},
            Value::String(s) if !s.is_empty()&&serde_json::from_str::<Value>(s).is_err()=>out.push((path,prose(s))),
            x=>out.push((path,super::agent_review_view::exact_json(x))),
        }
    }
    let mut rows=vec![];walk(value,String::new(),&mut rows);rows
}
pub(super) fn values(value:&Value)->Div {
    div().flex().flex_col().min_w_0().gap_1().children(semantic_rows(value).into_iter().map(|(label,value)|
       div().flex().flex_col().min_w_0()
        .when(!label.is_empty(),|d|d.child(div().text_xs().text_color(rgb(ds::MUTED)).child(label)))
        .child(div().text_sm().text_color(rgb(ds::INK)).child(value))))
}
#[cfg(test)]
mod tests {
 use super::*;
 use serde_json::json;
 #[test] fn rich_reports_keep_content_inert(){
    assert_eq!(report_blocks("## 发现\n\n- A\n```html\n<img src=x>\n```"),vec![Block::Heading("发现".into()),Block::Bullet("A".into()),Block::Code("<img src=x>".into())]);
 }
 #[test] fn long_unicode_and_unbroken_report_blocks_remain_complete() {
    let words="科学研究 evidence ".repeat(96);
    let unbroken="W".repeat(1800);
    let raw=format!("## 阶段\n\n{words}\n\n{unbroken}\n\n- 结论");
    let blocks=report_blocks(&raw);
    assert_eq!(blocks,vec![Block::Heading("阶段".into()),Block::Paragraph(words),Block::Paragraph(unbroken),Block::Bullet("结论".into())]);
 }
 #[test] fn authorization_is_closed_not_a_read_prefix_or_group_wildcard() {
    for name in ["get_item","get_study_task","search_library","get_attachment_excerpt","read_workspace_file","complete","phase_report","ask_question"] { assert!(covered(name)); }
    for name in ["","get_secret","update_item","write_workspace_file","search_public_literature","read_selected_browser_page","call_reviewed_mcp_tool","read_reviewed_mcp_resource"] {assert!(!covered(name));}
 }
 #[test] fn completion_is_body_first_not_json_and_invalid_claim_is_not_a_completion() {
    let mut args=json!({"outcome":"completed","report":"回顾\n完成","checklist":[{"item":"检查","done":true}],"dependencies":[]});
    let r=report("complete",&args).unwrap();assert_eq!(r.title,"lifecycle.complete");assert_eq!(r.body,"回顾\n完成");assert_eq!(r.lines,["✓  检查"]);
    args["checklist"][0]["done"]=json!(false);assert!(report("complete",&args).is_none());
    args["outcome"]=json!("blocked");assert_eq!(report("complete",&args).unwrap().title,"lifecycle.card.blocked");
    assert_eq!(prose("a\u{202e}b"),"a\\u{202E}b");
 }
}
