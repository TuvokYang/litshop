//! Launch authority is still the immutable reviewed profile + grant. This
//! module projects its actual stored document; it cannot create a grant.
use super::*;
use serde_json::Value;

type Row=(String,String);
fn label(key:&str)->String{i18n::compact(key).into()}
fn display(s:&str)->String{agent_review_view::path_review_text(s)}
fn join_args(values:&[Value])->String{values.iter().map(|v|{
    if let Some(s)=v.as_str(){if !s.is_empty()&&s.chars().all(|c|c.is_ascii_alphanumeric()||"-._/:=".contains(c)){return s.to_owned();}}
    agent_review_view::exact_json(v)
}).collect::<Vec<_>>().join(" ")}
fn scope_identity(v:&Value,out:&mut Vec<String>){
    match v{
        Value::Array(a)=>for e in a{scope_identity(e,out);},
        Value::Object(m)=>for(k,x)in m{
            match k.as_str(){
                "prompt"|"schema"|"inputSchema"|"description"|"systemPrompt"|"text"|"tools"|"definitions"=>{},
                "approved_ids"|"collections" if x.is_array()=>{
                    out.push(format!("{}: {}",if k=="approved_ids"{label("research.write.item")}else{label("research.scope.collection")},x.as_array().unwrap().len()));
                    if k=="collections"{scope_identity(x,out);}
                }
                "kind"|"scope"|"mode"|"project_name"|"project_id"|"workspace_root"|"provider"|"server"|"server_id"|"identity"|"endpoint"|"uri"|"url"|"origin"|"page_origin"|"page_title"|"name"|"title"|"display_path"|"tool_name"|"resource_uri"|"network_route"=>{
                    if let Some(s)=x.as_str(){let text=match s{
                        "whole_library"=>i18n::text("research.scope.library").into(),
                        "selected_items"=>i18n::text("research.scope.selected").into(),
                        "collections"=>i18n::text("research.scope.collection").into(),
                        _=>display(s),
                    };if !text.is_empty()&&!out.contains(&text){out.push(text);}}
                    else{scope_identity(x,out);}
                }
                _=>if x.is_object()||x.is_array(){scope_identity(x,out);},
            }
        },_=>{}
    }
}
fn tool_labels(tools:&Value)->String{
    use litshop_plugins::agent_profiles::*;
    let mut groups=Vec::new();let mut effects=Vec::new();let mut other=Vec::new();
    if let Some(names)=tools.as_array(){for v in names{
        if let Some(name)=v.as_str().or_else(||v.get("name").and_then(Value::as_str)){
            if let Some(t)=tool_presentation::presentation(name){
                if !groups.contains(&t.group){groups.push(t.group);}
                let key=match permission_class(name){
                    Some(PermissionClass::ScopedRead)=>"research.launch.effect.read",
                    Some(PermissionClass::Edit)=>"research.launch.effect.write",
                    Some(PermissionClass::Delete)=>"research.launch.effect.delete",
                    Some(PermissionClass::Execute)=>"agent.permissions.execute",
                    Some(PermissionClass::External)=>"research.launch.effect.external",
                    None if LIFECYCLE_TOOLS.contains(&name)=>"lifecycle.control",
                    None=>{other.push(approval_visible(name));continue;},
                };
                if !effects.contains(&key){effects.push(key);}
            }else{other.push(approval_visible(name));}
        }
    }}
    groups.into_iter().map(|g|label(g.key())).chain(effects.into_iter().map(label)).chain(other).collect::<Vec<_>>().join(" · ")
}
pub(super) fn rows(doc:&Value)->Vec<Row>{
    let mut rows=vec![];
    let mut row=|key:&str,text:String|if !text.is_empty(){rows.push((label(key),text));};
    if let Some(s)=doc["name"].as_str(){row("agent.profile-name",approval_visible(s));}
    if let Some(s)=doc["program"].as_str(){row("agent.program",display(s));}
    if let Some(a)=doc["args"].as_array().filter(|a|!a.is_empty()){row("agent.args",join_args(a));}
    if let Some(s)=doc["cwd"].as_str(){row("agent.cwd",display(s));}
    let model=doc["config_choices"].as_array().into_iter().flatten().filter(|c|matches!(c["id"].as_str(),Some("model"|"model_id"|"modelId"))).filter_map(|c|c["value"].as_str()).map(approval_visible).collect::<Vec<_>>();
    if doc["operation"]!="test"{row("research.launch.model",if model.is_empty(){i18n::text("research.launch.model-default").into()}else{model.join(" · ")});}
    if doc["profile_roles"].is_object(){row("research.launch.roles",[
        ("coordinator","study.agent.coordinator"),("executor","study.agent.executor"),("reviewer","study.agent.reviewer"),
    ].into_iter().filter(|(key,_)|doc["profile_roles"][key]==true).map(|(_,key)|label(key)).collect::<Vec<_>>().join(" · "));}
    if let Some(s)=doc["network_route"].as_str(){row("agent.proxy.title",display(s));}
    if let Some(a)=doc["environment_refs"].as_array().filter(|a|!a.is_empty()){row("agent.env-refs",join_args(a));}
    if doc["persistent_auth_home"]==true{row("agent.catalog.auth-home",label("agent.settings.on"));}
    let data_scopes=[
        ("research_scope","research.scope.review"),("project_scope","research.project.review"),("todo_scope","research.todo.scope"),
        ("reference_candidate_scope","research.references.scope"),("workspace_scope","workspace.review.scope"),("public_search_scope","research.public.scope"),
        ("outbound_mcp_scope","research.mcp.scope"),("browser_scope","research.browser.scope"),
    ];
    if !data_scopes.iter().any(|(k,_)|doc.get(*k).is_some()){
        row("research.launch.access",i18n::text("research.launch.no-data").into());
    }
    for (k,key) in data_scopes{
        if let Some(scope)=doc.get(k){
            let mut ids=vec![];scope_identity(scope,&mut ids);
            let caps=tool_labels(&scope["tools"]);if !caps.is_empty(){ids.push(caps);}
            row(key,if ids.is_empty(){i18n::text("research.launch.exact-scope").into()}else{ids.join(" · ")});
        }
    }
    if !doc["lifecycle_control"].is_null(){row("lifecycle.control",i18n::text("research.launch.control-tools").into());}
    // Preference is not authority. The only wired auto handler is the
    // reviewed reversible workspace write/delete lane; show this exactly.
    if doc["workspace_scope"].is_object(){
        let policies=doc["approval_policies"].as_object();
        let names=doc["workspace_auto_scope"]["tools"].as_array();
        let selected=|name:&str|names.is_some_and(|a|a.iter().any(|v|v.as_str()==Some(name)));
        for (key,tool,label_key) in [("edit","write_workspace_file","agent.permissions.edit"),("delete","delete_workspace_file","agent.permissions.delete")]{
            if policies.and_then(|p|p.get(key)).and_then(Value::as_str)==Some("scoped_auto")&&selected(tool){
                row(label_key,i18n::text("agent.approval.workspace-auto").into());
            }
        }
    }
    if let Some(policy)=doc["xml_session_delivery"].as_str(){row("research.delivery.label",policy.into());}
    rows
}
pub(super) fn summary(text:&str)->Div{
    let doc:Value=serde_json::from_str(text).unwrap_or(Value::Null);
    let fields=rows(&doc);
    div().flex().flex_col().gap_1().min_w_0()
        .children(fields.into_iter().map(|(label,value)|div().w_full().min_w_0().flex().items_start().gap_2()
            .child(div().w(px(88.)).min_w_0().flex_shrink_0().text_xs().text_color(rgb(ds::MUTED)).child(label))
            .child(div().flex_1().min_w_0().text_sm().text_color(rgb(ds::INK)).child(value))))
}
pub(super) struct Details{pub text:String}
impl Render for Details{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().min_w_0().min_h_0().gap_2().p_2()
            .child(agent_review_view::render(&self.text,f32::from(window.viewport_size().width)<500.))
            .child(div().flex().justify_end().child(button("launch-card-close",i18n::action("package.dialog.close")).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
#[cfg(test)]mod tests{
 use super::*;
 use serde_json::json;
 #[test]fn primary_consent_shows_real_subjects_not_raw_schema_or_prompt(){
     let doc=json!({"name":"Local","program":"/bin/provider","args":["--acp"],"operation":"new","profile_roles":{"coordinator":false,"executor":true,"reviewer":true},
       "config_choices":[{"id":"model","value":"real-model"}],"network_route":"proxy-A",
       "research_scope":{"mode":"read","library_scope":{"kind":"selected_items","approved_ids":["A","B"]},"tools":["get_item","add_note","delete_item"]},
       "public_search_scope":{"provider":"IEEE","endpoint":"https://example.invalid/search"},
       "lifecycle_control":{"tools":[{"name":"complete","inputSchema":{"owner_fixture_schema":true}}],"prompt":"owner_fixture_prompt"},
       "research_tools":{"prompt":"owner_fixture_prompt"}});
     let summary=rows(&doc).into_iter().map(|(_,s)|s).collect::<Vec<_>>().join("\n");
     for t in ["Local","/bin/provider","--acp","real-model","proxy-A","IEEE","https://example.invalid/search","2"]{assert!(summary.contains(t),"{t}");}
     for key in ["research.launch.effect.read","research.launch.effect.write","research.launch.effect.delete"]{assert!(summary.contains(i18n::compact(key)));}
     assert!(!summary.contains("owner_fixture")&&!summary.contains("inputSchema"));
     assert!(doc.to_string().contains("owner_fixture_schema"));
 }
}
