//! Read-only projection of the already validated exact native launch-review
//! document. This module has no consent token, callbacks, or access to the
//! process manager; the parent retains the original review and decides consent.
use super::*;
use serde_json::Value;

const FIELDS: &[(&str,&str)] = &[
    ("operation","agent.review-operation"),
    ("effective_tool_transport","agent.settings.transport"),
    ("xml_session_delivery","research.delivery.label"),
    ("tool","research.card.tool"),
    ("id","research.card.call-id"),
    ("arguments","research.card.arguments"),
    ("result","research.card.result"),
    ("wire","research.card.wire"),
    ("research_scope","research.scope.review"),
    ("lifecycle_control","lifecycle.control"),
    ("project_scope","research.project.review"),
    ("todo_scope","research.todo.scope"),
    ("reference_candidate_scope","research.references.scope"),
    ("workspace_scope","workspace.review.scope"),
    ("workspace_auto_scope","agent.approval.workspace-auto"),
    ("public_search_scope","research.public.scope"),
    ("outbound_mcp_scope","research.mcp.scope"),
    ("browser_scope","research.browser.scope"),
    ("name","agent.profile-name"),
    ("profile_roles","research.launch.roles"),
    ("approval_policies","agent.settings.policy"),
    ("revision","agent.review-revision"),
    ("program","agent.program"),
    ("auxiliary_hashes","agent.catalog.review-auxiliary"),
    ("sha256","agent.review-sha256"),
    ("args","agent.args"),
    ("cwd","agent.cwd"),
    ("cwd_fingerprint","agent.review-cwd-fingerprint"),
    ("environment_refs","agent.env-refs"),
    ("timeout_seconds","agent.timeout"),
    ("persistent_auth_home","agent.catalog.auth-home"),
    ("network_route","agent.proxy.title"),
    ("managed_pin","agent.catalog.managed"),
    ("managed_workspace","agent.review-managed-path"),
    ("saved_remote_id","agent.review-remote-id"),
    ("managed_history_proof","agent.review-managed-proof"),
    ("config_choices","agent.settings.config-options"),
    ("profile_prompt","agent.settings.prompt"),
    ("research_tools","research.tools.review"),
];

#[derive(Debug,PartialEq,Eq)]
struct Field {
    key:String,
    label:Option<&'static str>,
    exact:String,
    readable:Option<String>,
}

// Serialize each field value so strings, null, empty arrays, empty strings,
// numeric values and nested restoration proof members remain distinguishable.
// Make invisible formatting characters explicit without changing the JSON
// value (including escaped literal backslashes and non-BMP controls).
pub(super) fn exact_json(value:&Value)->String {
    use std::fmt::Write;
    let serialized=serde_json::to_string_pretty(value).expect("JSON Value serializes");
    let mut out=String::with_capacity(serialized.len());
    for c in serialized.chars(){
        let explicit= c!='\n' && c!=' ' && (c.is_whitespace() || c.is_control() ||
            matches!(c as u32,0x00ad|0x034f|0x061c|0x115f..=0x1160|0x17b4..=0x17b5|0x180b..=0x180f|
                0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0x3164|0xfe00..=0xfe0f|
                0xfeff|0xffa0|0x1bca0..=0x1bca3|0x1d173..=0x1d17a|0xe0000..=0xe007f|0xe0100..=0xe01ef));
        if explicit {
            for unit in c.encode_utf16(&mut [0;2]){
                let _=write!(&mut out,"\\u{unit:04x}");
            }
        } else { out.push(c); }
    }
    debug_assert_eq!(serde_json::from_str::<Value>(&out).ok().as_ref(),Some(value));
    out
}

/// A known native path is not arbitrary JSON or argv. Show ordinary DOS/
/// UNC spelling and literal separators if every character is visible.
/// Unusual/invisible paths retain the exact JSON/escaped review instead.
pub(super) fn readable_path(value:&str)->Option<String>{
    if value.is_empty(){return None;}
    let text=crate::path_display::visible_text(value);
    (approval_visible(&text)==text.replace('\\',"\\\\")).then_some(text)
}
pub(super) fn path_review_text(value:&str)->String{
    readable_path(value).unwrap_or_else(||approval_visible(value))
}
fn readable_field(key:&str,value:&Value)->Option<String>{
    match key{
        "xml_session_delivery"|"effective_tool_transport"=>value.as_str().map(approval_visible),
        "program"|"cwd"|"managed_workspace"=>readable_path(value.as_str()?),
        "auxiliary_hashes"=>{
            let paths=value.as_array()?;
            if paths.is_empty(){return None;}
            let mut lines=Vec::new();
            for row in paths{
                let pair=row.as_array()?;
                if pair.len()!=2{return None;}
                let path=readable_path(pair[0].as_str()?)?;
                let hash=pair[1].as_str()?;
                if hash.len()!=64||!hash.bytes().all(|b|b.is_ascii_hexdigit()){return None;}
                lines.push(format!("{path}\n{hash}"));
            }
            Some(lines.join("\n"))
        }
        _=>None,
    }
}

fn fields(text:&str)->Option<Vec<Field>>{
    let document:Value=serde_json::from_str(text).ok()?;
    let obj=document.as_object()?;
    let mut rows=Vec::with_capacity(obj.len());
    for &(key,label) in FIELDS {
        if let Some(value)=obj.get(key){
            rows.push(Field{key:key.to_owned(),label:Some(label),exact:exact_json(value),readable:readable_field(key,value)});
        }
    }
    // Do not discard fields introduced by a future schema, including extension
    // keys. Render their exact escaped key rather than an ambiguous translation.
    for (key,value) in obj {
        if !FIELDS.iter().any(|&(known,_)|known==key){
            rows.push(Field{key:key.clone(),label:None,exact:exact_json(value),readable:None});
        }
    }
    Some(rows)
}

fn lines(text:&str,columns:usize)->Vec<String>{
    let mut rows=Vec::new();
    for line in text.split('\n') {
        if line.is_empty(){rows.push(String::new());continue;}
        let mut current=String::new();
        let mut width=0;
        for c in line.chars(){
            let next=if c.is_ascii(){1}else{2};
            if width+next>columns&&!current.is_empty(){
                rows.push(std::mem::take(&mut current));width=0;
            }
            current.push(c);width+=next;
        }
        rows.push(current);
    }
    rows
}

pub(super) fn value_view(exact:&str,columns:usize)->Div{
    div().flex().flex_col().min_w_0().text_sm().text_color(rgb(INK))
        .children(lines(exact,columns).into_iter().map(|s|div().min_w_0().child(s)))
}

pub(super) fn render(text:&str,floating:bool)->Div {
    let columns=if floating{30}else{64};
    let mut container=div().id("agent-exact-launch-review").flex_1().min_h_0().min_w_0()
        .overflow_y_scroll().flex().flex_col().gap_1()
        .border_1().border_color(rgb(BORDER)).rounded_lg().bg(rgb(0xffffff)).p_3();
    match fields(text) {
        Some(rows) if !rows.is_empty()=>{
            for row in rows {
                let label=match row.label {
                    Some("agent.args"|"agent.cwd"|"agent.env-refs")=>i18n::compact(row.label.unwrap()).to_owned(),
                    Some(key)=>i18n::text(key).to_owned(),
                    None=>exact_json(&Value::String(row.key)),
                };
                let stacked=floating||row.label.is_none();
                let field=div().flex().min_w_0().gap_1().py_2().border_b_1().border_color(rgb(BORDER))
                    .when(stacked,|d|d.flex_col())
                    .when(!stacked,|d|d.items_start())
                    .child(div().text_xs().text_color(rgb(MUTED)).flex_shrink_0().min_w_0().flex().flex_col()
                        .when(!stacked,|d|d.w(px(136.)))
                        .children(lines(&label,if stacked{columns}else{18}).into_iter().map(|l|div().child(l))))
                    .child(value_view(row.readable.as_deref().unwrap_or(&row.exact),columns).flex_1());
                container=container.child(field);
            }
        }
        // The parent validates the source before presenting consent. If a later
        // caller passes anything unexpected, show the entire exact escaped text
        // instead of losing information by pretending the fields are empty.
        _=>{container=container.child(muted(i18n::text("agent.review-raw")))
            .child(value_view(&exact_json(&Value::String(text.to_owned())),columns));}
    }
    div().flex().flex_1().min_h_0().min_w_0().child(container)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn review_fields_include_null_empty_nested_and_future_values(){
        let payload=json!({"operation":"resume","name":"fixture","revision":3,"program":"C:\\A\\bin.exe",
            "sha256":"a".repeat(64),"args":[""," a","b ","--tag=x"],"cwd":null,
            "cwd_fingerprint":null,"environment_refs":[],"timeout_seconds":180,
            "managed_workspace":"C:\\work","saved_remote_id":"remote-1","managed_history_proof":{
                "nonce":"secretless","directory":{"fingerprint":"f".repeat(90)}},
            "future\u{202e}field":{"additional":["foo",4]}});
        let original=serde_json::to_string_pretty(&payload).unwrap();
        let rows=fields(&original).unwrap();
        assert_eq!(rows.len(),14);
        assert_eq!(rows.iter().filter(|r|r.label.is_some()).count(),13);
        let reconstructed:serde_json::Map<String,Value>=rows.into_iter().map(|r|
            (r.key,serde_json::from_str(&r.exact).unwrap())).collect();
        assert_eq!(Value::Object(reconstructed),payload);
        assert_eq!(serde_json::to_string_pretty(&payload).unwrap(),original);
    }
    #[test]
    fn scope_precedes_launch_and_tool_prompt_without_losing_values(){
        let payload=json!({"operation":"new","research_scope":{"library_scope":{"kind":"selected_items","approved_ids":["owned-id"]}},"name":"fixture","program":"/owned/agent","research_tools":{"prompt":"exact schema"}});
        let rows=fields(&payload.to_string()).unwrap();
        assert_eq!(rows.iter().map(|x|x.key.as_str()).collect::<Vec<_>>(),vec!["operation","research_scope","name","program","research_tools"]);
        let values:serde_json::Map<String,Value>=rows.into_iter().map(|r|(r.key,serde_json::from_str(&r.exact).unwrap())).collect();
        assert_eq!(Value::Object(values),payload);
    }
    #[test]
    fn exact_json_escapes_invisible_no_mutation(){
        let original=json!(["\u{061c}A\u{202e}B\u{200b}\u{e0001}\u{feff}","a\\u202e","x\ny","  "]);
        let shown=exact_json(&original);
        for c in ['\u{061c}','\u{202e}','\u{200b}','\u{e0001}','\u{feff}']{assert!(!shown.contains(c));}
        assert!(shown.contains("\\u061c"));
        assert!(shown.contains("\\udb40\\udc01"));
        assert_eq!(serde_json::from_str::<Value>(&shown).unwrap(),original);
        assert!(fields("invalid").is_none());
    }
    #[test]
    fn exact_launch_path_has_readable_projection_without_mutating_json_or_argv(){
        let raw=r"\\?\E:\tools\agy.exe";
        let payload=json!({"program":raw,"cwd":r"C:\work","args":[raw],
            "auxiliary_hashes":[[raw,"a".repeat(64)]],"profile_prompt":"line\ntext"});
        let original=payload.to_string();
        let rows=fields(&original).unwrap();
        let program=rows.iter().find(|r|r.key=="program").unwrap();
        #[cfg(windows)]
        assert_eq!(program.readable.as_deref(),Some(r"E:\tools\agy.exe"));
        #[cfg(not(windows))]
        assert_eq!(program.readable.as_deref(),Some(raw));
        assert_eq!(serde_json::from_str::<Value>(&program.exact).unwrap(),json!(raw));
        assert!(rows.iter().find(|r|r.key=="args").unwrap().readable.is_none());
        assert!(rows.iter().find(|r|r.key=="auxiliary_hashes").unwrap().readable.is_some());
        assert!(readable_path("path\u{202e}hidden").is_none());
        let reconstructed:serde_json::Map<String,Value>=rows.into_iter().map(|r|
            (r.key,serde_json::from_str(&r.exact).unwrap())).collect();
        assert_eq!(Value::Object(reconstructed),payload);
    }
    #[test]
    fn visual_chunking_retains_every_character(){
        let exact=exact_json(&json!("long".repeat(80)));
        assert_eq!(lines(&exact,30).concat(),exact);
        assert_eq!(lines(&exact,64).concat(),exact);
    }
}
