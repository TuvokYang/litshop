//! User-facing research composer config policy. ACP options are provider
//! data, never an authorization grant. Only recognized model/reasoning/
//! context/speed controls are selectable by this workbench. The external
//! process remains independently trusted, not sandboxed by this filter.
use serde_json::Value;

fn normalized(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}
pub(crate) fn forbidden_descriptor(s: &str) -> bool {
    let n=normalized(s);
    // Match normalized semantic words across hyphen, underscore, whitespace
    // and camel-case aliases. Exact plan/execute and mode labels are not
    // model parameters even when a provider gives them a generic category.
    matches!(n.as_str(),"mode"|"plan"|"execute"|"execution"|"planning"|"approve"|"allow"|"always"|"reviewmode")
        || ["approval","permission","worktree","sandbox","autoapprove","autoapproval","autoaccept","autoallow","allowalways","alwaysallow",
            "allowonce","alwaysapprove","yolo","bypass","fullaccess","unrestricted","trustall","skipconfirmation","requireconfirmation",
            "planmode","planningmode","executemode","executionmode","executeplan","planexecute","autonomousmode"]
            .iter().any(|word|n.contains(word))
        || ["权限","自动批准","自动审批","自动允许","免确认","跳过确认","无需确认","全部信任","全权访问","沙箱","工作树","计划模式","执行模式","绕过"]
            .iter().any(|word|s.contains(word))
}
/// A source-labeled provider selection, not a measured model capacity or
/// a numeric interpretation of the provider's arbitrary choice IDs.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ModelCapacityControl{ContextWindow,MaxOutput}
fn output_id(id:&str)->bool{
    matches!(normalized(id).as_str(),"maxoutput"|"maxoutputtokens"|"outputtokenlimit"|"outputlimit")
}
fn output_category(category:Option<&str>)->bool{
    matches!(category,Some("max_output"|"_max_output"|"max_output_tokens"|"_max_output_tokens"|"output_token_limit"|"_output_token_limit"|"output_limit"|"_output_limit"))
}
pub(crate) fn capacity_control(category:Option<&str>,id:&str)->Option<ModelCapacityControl>{
    let context_category=matches!(category,None|Some("model_config"|"context_size"|"_context_size"|"context_window"|"_context_window"));
    let context_id=matches!(normalized(id).as_str(),"context"|"contextsize"|"contextwindow"|"contexttokens"|"contextwindowtokens");
    if context_category&&context_id{return Some(ModelCapacityControl::ContextWindow);}
    if output_id(id)&&(matches!(category,None|Some("model_config"))||output_category(category)){return Some(ModelCapacityControl::MaxOutput);}
    None
}
pub(crate) fn descriptor_allowed(category:Option<&str>,id:&str,label:&str,description:Option<&str>)->bool {
    let category_allowed=match category{
        Some("model"|"thought_level"|"model_config"|"context_size"|"_context_size"|"context_window"|"_context_window"|"speed"|"_speed")=>true,
        category if output_category(category)=>output_id(id),
        None=>matches!(normalized(id).as_str(),
            "model"|"modelid"|"modelselection"|"thoughtlevel"|"reasoningeffort"|"reasoning"|"reasoninglevel"|"context"|"contextsize"|"contextwindow"|"speed"|"fastmode")||output_id(id),
        _=>false,
    };
    category_allowed&&!forbidden_descriptor(id)&&!forbidden_descriptor(label)&&description.is_none_or(|s|!forbidden_descriptor(s))
}
pub(crate) fn option_value_allowed(value:&str,label:&str)->bool {
    !forbidden_descriptor(value)&&!forbidden_descriptor(label)
}
fn select_values_allowed(options:&Value)->bool {
    let Some(rows)=options.as_array().filter(|rows|!rows.is_empty()&&rows.len()<=64)else{return false;};
    let grouped=rows.iter().any(|row|row.get("options").is_some());
    let valid_value=|row:&Value|{
        row.get("options").is_none()
            && row["value"].as_str().is_some_and(|v|!v.is_empty()&&v.len()<=256&&row["name"].as_str().is_some_and(|name|!name.is_empty()&&name.len()<=256&&option_value_allowed(v,name)))
    };
    let mut count=0usize;
    if grouped {
        for group in rows {
            let Some(items)=group["options"].as_array().filter(|items|!items.is_empty()&&items.len()<=64)else{return false;};
            // Group headings also must not misrepresent a permissions list.
            if group.get("value").is_some()||!group["group"].as_str().is_some_and(|x|!forbidden_descriptor(x))
                || !group["name"].as_str().is_some_and(|x|!forbidden_descriptor(x)) || !items.iter().all(valid_value){return false;}
            count+=items.len();if count>64{return false;}
        }
    }else if !rows.iter().all(valid_value){return false;}
    true
}
pub(crate) fn raw_option_allowed(row:&Value)->bool {
    let Some(id)=row["id"].as_str()else{return false;};
    let Some(label)=row["name"].as_str()else{return false;};
    let category=match row.get("category"){None|Some(Value::Null)=>None,Some(Value::String(v))=>Some(v.as_str()),_=>return false};
    let description=match row.get("description"){None|Some(Value::Null)=>None,Some(Value::String(v))=>Some(v.as_str()),_=>return false};
    if !descriptor_allowed(category,id,label,description){return false;}
    // Output capacity is an exact advertised selection, never a Boolean
    // toggle or inferred arbitrary numeric input from a catalog value.
    if output_category(category)||output_id(id){
        if capacity_control(category,id)!=Some(ModelCapacityControl::MaxOutput)||row["type"].as_str()!=Some("select"){return false;}
    }
    match row["type"].as_str(){
        Some("select")=>row["currentValue"].as_str().is_some_and(|s|!forbidden_descriptor(s))&&select_values_allowed(&row["options"]),
        Some("boolean")=>row["currentValue"].is_boolean()&&row.get("options").is_none(),
        _=>false,
    }
}
pub(crate) fn raw_choice_allowed(state:&Value,id:&str)->bool{
    let Some(rows)=state["configOptions"].as_array().filter(|r|r.len()<=128)else{return false;};
    let mut found=rows.iter().filter(|r|r["id"].as_str()==Some(id));
    found.next().is_some_and(raw_option_allowed)&&found.next().is_none()
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn capacity_choices_are_explicit_selects_and_never_permission_aliases(){
        let exact=json!({"category":"max_output_tokens","id":"maxOutputTokens","name":"Max output tokens","type":"select",
            "currentValue":"4096","options":[{"value":"4096","name":"4K"},{"value":"8192","name":"8K"}]});
        assert!(raw_option_allowed(&exact));
        assert_eq!(capacity_control(Some("max_output_tokens"),"maxOutputTokens"),Some(ModelCapacityControl::MaxOutput));
        assert_eq!(capacity_control(Some("model_config"),"context"),Some(ModelCapacityControl::ContextWindow));
        let mut ungrouped=exact.clone();ungrouped.as_object_mut().unwrap().remove("category");assert!(raw_option_allowed(&ungrouped));
        let mut spoof=exact.clone();spoof["id"]=json!("approvalMode");assert!(!raw_option_allowed(&spoof));
        let mut other=exact.clone();other["id"]=json!("arbitrary");assert!(!raw_option_allowed(&other));
        let mut deceptive=exact.clone();deceptive["options"][1]["value"]=json!("allowAlways");assert!(!raw_option_allowed(&deceptive));
        let toggle=json!({"category":"max_output_tokens","id":"maxOutputTokens","name":"Max output tokens","type":"boolean","currentValue":true});
        assert!(!raw_option_allowed(&toggle));
        let mut ambiguous=exact.clone();ambiguous["category"]=json!("unknown");assert!(!raw_option_allowed(&ambiguous));
        ambiguous["category"]=json!("model");assert!(!raw_option_allowed(&ambiguous));
        let mut alias=exact.clone();alias["category"]=json!("output_limit");assert!(raw_option_allowed(&alias));
        assert_eq!(capacity_control(Some("model_config"),"max_tokens"),None);
    }
    #[test]fn exact_research_controls_only(){
        for (category,id,label) in [(Some("model"),"model","Model"),(Some("thought_level"),"effort","Reasoning"),
            (Some("model_config"),"context","Context Size"),(Some("speed"),"fast","Fast"),(None,"model","Model")]{
            let mut o=json!({"id":id,"name":label,"type":"select","currentValue":"a","options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]});
            if let Some(category)=category{o["category"]=json!(category);}
            assert!(raw_option_allowed(&o),"{o}");
        }
        for (category,id,label) in [("mode","mode","Mode"),("model_config","approvalMode","Selection"),("model_config","setting","Plan / Execute"),
            ("speed","gitWorktree","Fast"),("model","model","Permissions"),("model_config","task","自动批准"),("unknown","model","Model")]{
            let o=json!({"category":category,"id":id,"name":label,"type":"boolean","currentValue":false});assert!(!raw_option_allowed(&o),"{o}");
        }
        let o=json!({"category":"model_config","id":"generic","name":"Setting","type":"select","currentValue":"manual","options":[{"value":"manual","name":"Manual"},{"value":"allowAlways","name":"Automatic"}]});
        assert!(!raw_option_allowed(&o));
        let o=json!({"category":"model_config","id":"generic","name":"Setting","type":"select","currentValue":"manual","options":[{"group":"mode","name":"Mode","options":[{"value":"manual","name":"Manual"}]}]});
        assert!(!raw_option_allowed(&o));
        assert!(!descriptor_allowed(None,"arbitrary","Other",None));
    }
}
