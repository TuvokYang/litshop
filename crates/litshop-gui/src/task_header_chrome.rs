//! Native rendering of the confirmed canonical task-header chrome.
//! Every value is actual scoped display data or explicitly unknown. Header
//! collapse and clipboard are presentation only; no launch/delete/approval.
use super::*;
use base64::Engine as _;
use gpui_component::Disableable;
use litshop_plugins::turn_telemetry::{TokenBasis,TurnStatistics};
use litshop_research::study_scheduler::TaskStatus;

pub(super) const ACTION_SIZE:f32=24.;
pub(super) fn icon(id:&'static str,glyph:&'static str,key:&str,enabled:bool,cx:&App)->gpui::Stateful<Div>{
    let p=session_controls::composer_palette(cx);
    let tip=i18n::text(key);
    let row=div().id(id).size(px(ACTION_SIZE)).flex_shrink_0().flex().items_center().justify_center().rounded(px(5.))
        .child(ds::icon(glyph,if enabled{p.ink}else{p.muted},13.))
        .tooltip(move|w,cx|gpui_component::tooltip::Tooltip::new(tip).build(w,cx));
    if enabled{row.tab_index(0).cursor_pointer().hover(move|el|el.bg(rgb(p.hover))).focus(move|el|el.bg(rgb(p.hover)))}else{row}
}

pub(super) fn canonical_summary(value:&str)->(String,Option<String>){
    let value=approval_visible(value);
    if value.chars().count()>128{(format!("{}…",value.chars().take(127).collect::<String>()),Some(value))}else{(value,None)}
}
pub(super) fn summary(value:&str)->impl IntoElement+use<>{
    let (short,full)=canonical_summary(value);
    div().id("canonical-task-summary").w_full().min_w_0().flex_shrink_0().text_sm().text_color(rgb(ds::MUTED)).truncate()
        .when_some(full,|el,full|el.tooltip(move|w,cx|gpui_component::tooltip::Tooltip::new(full.clone()).build(w,cx)))
        .child(short)
}

fn canonical_id(value:&str)->bool{
    uuid::Uuid::parse_str(value).is_ok_and(|v|!v.is_nil()&&v.to_string()==value)
}
fn reference_base(project:&str,generation:u64,child:&str,revision:u64)->bool{
    generation>0&&revision>0&&project!=child&&canonical_id(project)&&canonical_id(child)
}
fn encode_reference(value:serde_json::Value)->Option<String>{
    let bytes=serde_json::to_vec(&value).ok()?;
    Some(format!("litshop-task-ref:v1:{}",base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)))
}
// The caller supplies the title already made visible for this exact header;
// do not escape it a second time in the portable display-only reference.
pub(super) fn task_reference(project:&str,generation:u64,task:&litshop_research::study_scheduler::StudyTask,title:&str,summary:Option<&str>)->Option<String>{
    if !reference_base(project,generation,&task.id,task.revision){return None}
    let status=match task.status{TaskStatus::Pending=>"pending",TaskStatus::Claimed=>"claimed",TaskStatus::Running=>"running",
        TaskStatus::Succeeded=>"completed",TaskStatus::Failed=>"failed",TaskStatus::Cancelled=>"cancelled",
        TaskStatus::Interrupted=>"interrupted",TaskStatus::Invalidated=>"invalidated"};
    let mut value=serde_json::json!({"version":1,"kind":"task","projectId":project,"projectGeneration":generation.to_string(),
        "taskId":task.id,"taskRevision":task.revision.to_string(),"title":title,"status":status});
    if let Some(s)=summary.filter(|s|s.chars().count()<=128&&!s.trim().is_empty()){value["summary"]=serde_json::json!(approval_visible(s));}
    encode_reference(value)
}
pub(super) fn coordinator_reference(project:&str,generation:u64,conversation:&str,revision:u64,title:&str,summary:Option<&str>)->Option<String>{
    if !reference_base(project,generation,conversation,revision){return None}
    let mut value=serde_json::json!({"version":1,"kind":"coordinator","projectId":project,"projectGeneration":generation.to_string(),
        "conversationId":conversation,"mainRevision":revision.to_string(),"title":title,"role":"coordinator"});
    if let Some(s)=summary.filter(|s|s.chars().count()<=128&&!s.trim().is_empty()){value["summary"]=serde_json::json!(approval_visible(s));}
    encode_reference(value)
}
#[derive(Debug,PartialEq)]
struct HeaderNumbers{
    input:Option<u64>,output:Option<u64>,cache:Option<f64>,rpm:Option<f64>,tpm:Option<f64>,tps:Option<f64>,
}
fn finite(v:Option<f64>)->Option<f64>{v.filter(|v|v.is_finite()&&*v>=0.)}
impl HeaderNumbers{
    fn observed(stats:Option<&TurnStatistics>,terminal:bool)->Self{
        let tpm=stats.filter(|s|terminal&&s.elapsed_ms>0&&matches!(s.token_basis,TokenBasis::ProviderTurn|TokenBasis::ObservedModelCalls))
            .and_then(|s|s.tokens.input_total?.checked_add(s.tokens.write?).map(|n|n as f64*60_000./s.elapsed_ms as f64));
        Self{input:stats.and_then(|s|s.tokens.input_total),output:stats.and_then(|s|s.tokens.write),
            cache:finite(stats.and_then(|s|s.cache_hit_percent)),rpm:finite(stats.and_then(|s|s.rpm)),
            tpm:finite(tpm),tps:finite(stats.and_then(|s|s.average_tps))}
    }
    fn compact(&self)->String{
        let token=|v:Option<u64>|v.map(litshop_plugins::agent_telemetry::format_token_count).unwrap_or_else(||"—".into());
        let rate=|v:Option<f64>|v.map(|n|format!("{n:.0}")).unwrap_or_else(||"—".into());
        format!("{}:{}  {}:{}  {}:{}  RPM:{}  TPM:{}  {}:—",
            i18n::compact("agent.metrics.input-total"),token(self.input),i18n::compact("agent.live.output"),token(self.output),
            i18n::compact("study.header.cache"),self.cache.map(|v|format!("{v:.2}%")).unwrap_or_else(||"—".into()),
            rate(self.rpm),rate(self.tpm),i18n::compact("study.header.amount"))
    }
    fn detail(&self,terminal:bool)->Vec<String>{
        let rate=|v:Option<f64>|v.map(|n|format!("{n:.2}")).unwrap_or_else(||"—".into());
        vec![self.compact(),i18n::text(if terminal{"study.header.recorded-turn"}else{"study.header.observed-turn"}).into(),
            format!("{}: {}",i18n::text("agent.metrics.avg-tps"),rate(self.tps)),
            i18n::text("study.header.amount-unreported").into()]
    }
}
pub(super) fn statistics(id:&'static str,stats:Option<&TurnStatistics>,terminal:bool,detail:Option<String>,cx:&App)->gpui::AnyElement{
    let numbers=HeaderNumbers::observed(stats,terminal);let p=session_controls::composer_palette(cx);let available=stats.is_some();
    let mut lines=numbers.detail(terminal);if let Some(extra)=detail{lines.push(extra);}
    let tip=lines.join("\n");
    let trigger=Button::new(id).ghost().small().h(px(ACTION_SIZE)).disabled(!available)
        .tooltip(tip).child(div().max_w(px(440.)).min_w_0().flex().items_center().gap_1()
            .child(ds::icon("chart",if available{p.ink}else{p.muted},16.))
            .child(div().min_w_0().truncate().text_xs().text_color(rgb(p.muted)).child(numbers.compact())));
    if !available{return trigger.into_any_element()}
    gpui_component::popover::Popover::new(SharedString::from(format!("{id}-observed"))).trigger(trigger)
        .anchor(gpui::Corner::TopRight).appearance(true).overlay_closable(true)
         .content(move|_,_,_|div().id(SharedString::from(format!("{id}-details"))).w(px(370.)).max_h(px(360.)).overflow_y_scroll().flex().flex_col().gap_1()
            .children(lines.iter().map(|line|div().text_xs().whitespace_normal().child(line.clone()))))
        .into_any_element()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn canonical_reference_is_portable_not_a_launch(){
        let project="10000000-0000-4000-8000-000000000001";let id="10000000-0000-4000-8000-000000000002";
        let text=coordinator_reference(project,7,id,9,"Coordinator",Some("Exact summary")).unwrap();
        let bytes=base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text.strip_prefix("litshop-task-ref:v1:").unwrap()).unwrap();
        let value:serde_json::Value=serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["projectGeneration"],"7");assert_eq!(value["mainRevision"],"9");assert_eq!(value["conversationId"],id);assert_eq!(value["summary"],"Exact summary");
        assert!(value.get("path").is_none()&&value.get("profileId").is_none()&&value.get("operation").is_none());
        let visible=approval_visible("Task\\text");
        let encoded=coordinator_reference(project,7,id,9,&visible,None).unwrap();
        let bytes=base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded.strip_prefix("litshop-task-ref:v1:").unwrap()).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["title"],visible);
        assert!(coordinator_reference(project,0,id,9,"Coordinator",None).is_none());
        assert!(coordinator_reference(project,7,project,9,"Coordinator",None).is_none());
    }
    #[test]
    fn canonical_header_rates_use_real_comparable_terminal_totals(){
        let mut stats=TurnStatistics{
            tokens:litshop_plugins::agent_telemetry::CanonicalTokens{input_total:Some(100),write:Some(20),..Default::default()},
            token_basis:TokenBasis::ProviderTurn,observed_model_calls:1,tools:Default::default(),
            elapsed_ms:60_000,average_tps:Some(0.33),max_tps:None,rpm:Some(1.),cache_hit_percent:Some(0.),
        };
        let observed=HeaderNumbers::observed(Some(&stats),true);
        assert_eq!(observed.tpm,Some(120.));assert_eq!(observed.rpm,Some(1.));assert_eq!(observed.cache,Some(0.));
        assert_eq!(HeaderNumbers::observed(Some(&stats),false).tpm,None);
        stats.token_basis=TokenBasis::LegacyResponseUnknownScope;
        assert_eq!(HeaderNumbers::observed(Some(&stats),true).tpm,None);
        stats.token_basis=TokenBasis::ProviderTurn;stats.tokens.write=None;
        assert_eq!(HeaderNumbers::observed(Some(&stats),true).tpm,None);
    }
    #[test]
    fn canonical_header_summary_and_unknown_observation(){
        let value="文".repeat(129);let (short,full)=canonical_summary(&value);
        assert_eq!(short.chars().count(),128);assert!(short.ends_with('…'));assert_eq!(full.as_deref(),Some(value.as_str()));
        let observed=HeaderNumbers::observed(None,false);assert_eq!(observed,HeaderNumbers{input:None,output:None,cache:None,rpm:None,tpm:None,tps:None});
        assert!(observed.compact().contains("RPM:—")&&observed.compact().contains("TPM:—"));
        assert_eq!(finite(Some(0.)),Some(0.));assert_eq!(finite(Some(f64::NAN)),None);
    }
}
