//! Live, session-local ACP controls. The provider's exact advertised choices
//! are the only selectable values; labels and telemetry remain display data.
use super::*;
use gpui::WeakEntity;
use gpui_component::{menu::PopupMenu,Disableable};
use litshop_plugins::acp_sessions::{AgentOptionView,SessionStatus};

fn option_icon(category:Option<&str>)->&'static str{
    match category{
        Some("model")=>"agent",
        Some("thought_level")=>"research",
        Some("model_config")=>"filter",
        Some("mode")=>"layout",
        Some("context_size"|"_context_size"|"context_window"|"_context_window")=>"document",
        Some("speed"|"_speed")=>"clock",
        _=>"settings",
    }
}
fn option_priority(category:Option<&str>)->u8{
    match category{Some("model")=>0,Some("thought_level")=>1,Some("model_config")=>2,
        Some("context_size"|"_context_size"|"context_window"|"_context_window")=>3,
        Some("speed"|"_speed")=>4,Some("mode")=>5,_=>6}
}
fn exact_current(option:&AgentOptionView)->String{
    match &option.current{
        ConfigValue::Boolean(value)=>i18n::compact(if *value{"agent.settings.on"}else{"agent.settings.off"}).into(),
        ConfigValue::Select(value)=>option.values.iter().find(|(v,_)|v==&option.current)
            .map(|(_,name)|approval_visible(name)).unwrap_or_else(||approval_visible(value)),
    }
}
fn preview_visible(clean:&str,limit:usize)->String{
    let mut out=clean.chars().take(limit).collect::<String>();
    if clean.chars().nth(limit).is_some(){out.push('…');}
    out
}
fn preview(text:&str,limit:usize)->String{preview_visible(&approval_visible(text),limit)}
fn value_name(value:&ConfigValue,name:&str)->String{
    match value{
        ConfigValue::Boolean(value)=>i18n::compact(if *value{"agent.settings.on"}else{"agent.settings.off"}).into(),
        ConfigValue::Select(id)=>if id==name{approval_visible(name)}else{format!("{} · {}",approval_visible(name),approval_visible(id))},
    }
}
fn choice_items(mut menu:PopupMenu,option:&AgentOptionView,id:&str,revision:u64,weak:&WeakEntity<AgentWindow>)->PopupMenu{
    for (value,name) in &option.values{
        let value=value.clone();let oid=option.id.clone();let session=id.to_owned();let weak=weak.clone();
        menu=menu.item(PopupMenuItem::new(value_name(&value,name)).checked(value==option.current)
            .on_click(move|_,_,cx|{
                let _=weak.update(cx,|this,cx|{
                    // A menu from another tab or older provider projection
                    // cannot mutate the currently selected session.
                    if this.active!=session{return;}
                    let result=this.manager.set_config_option(&session,revision,&oid,value.clone());
                    this.report_live_action(&session,result.map(|_|()),cx);
                });
            }));
    }
    menu
}
// Local, flat styling for the research composer/footer only. A subtle
// filled surface and a constant border make button boundaries visible even
// when idle. Do not change the app/theme or add shadows.
const COMPOSER_CONTROL_BG:u32=0xEFF1F3;
const COMPOSER_CONTROL_BORDER:u32=0xCCD1D7;
const COMPOSER_CONTROL_HOVER:u32=0xE2E6EA;
const COMPOSER_CONTROL_ACTIVE:u32=0xD7DCE2;
const COMPOSER_CONTROL_SIZE:f32=34.;
fn flat_dropdown(id:impl Into<gpui::ElementId>,icon:&'static str,label:&str,tip:impl Into<SharedString>,enabled:bool,compact:bool,cx:&App)->Button{
    use gpui_component::button::ButtonCustomVariant;
    let variant=ButtonCustomVariant::new(cx)
        .color(rgb(COMPOSER_CONTROL_BG).into()).border(rgb(COMPOSER_CONTROL_BORDER).into())
        .foreground(rgb(ds::INK).into()).hover(rgb(COMPOSER_CONTROL_HOVER).into())
        .active(rgb(COMPOSER_CONTROL_ACTIVE).into()).shadow(false);
    let button=Button::new(id).small().custom(variant).rounded(px(6.))
        .h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).px_2()
        .tooltip(tip).disabled(!enabled);
    // Explicit child foreground avoids the component's generic red hover
    // text. Narrow and wide controls have exactly one presentation.
    if compact{
        button.w(px(COMPOSER_CONTROL_SIZE)).px_0().child(ds::icon(icon,if enabled{ds::INK}else{ds::MUTED},17.))
    }else{
        button.child(div().text_xs().text_color(rgb(if enabled{ds::INK}else{ds::MUTED})).child(label.to_owned()))
    }
}
fn direct_control(option:&AgentOptionView,index:usize,status:&SessionStatus,enabled:bool,compact:bool,weak:WeakEntity<AgentWindow>,cx:&App)->impl IntoElement{
    let current=exact_current(option);
    let exact=match &option.current{ConfigValue::Boolean(v)=>v.to_string(),ConfigValue::Select(v)=>approval_visible(v)};
    let tip=format!("{} · {}\n{} = {}{}",approval_visible(&option.label),current,approval_visible(&option.id),exact,option.description.as_ref().map(|v|format!("\n{}",approval_visible(v))).unwrap_or_default());
    let id=status.local_id.clone();let revision=status.config_revision;
    let icon=option_icon(option.category.as_deref());let option=option.clone();
    let text=preview_visible(&current,16);
    let button=flat_dropdown(SharedString::from(format!("live-acp-option-{}-{index}",status.local_id)),icon,&text,tip,enabled,compact,cx);
    button.dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|menu,_,_|choice_items(menu,&option,&id,revision,&weak))
}
fn readonly_current(icon:&'static str,label:&'static str,value:&str,compact:bool)->gpui::Stateful<Div>{
    let tip:SharedString=format!("{} · {}",i18n::text(label),approval_visible(value)).into();
    div().id(SharedString::from(format!("live-acp-readonly-{icon}"))).min_w_0().flex().items_center().gap_1()
        .h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).px_2().justify_center().rounded(px(6.))
        .border_1().border_color(rgb(COMPOSER_CONTROL_BORDER)).bg(rgb(COMPOSER_CONTROL_BG))
        .text_xs().text_color(rgb(ds::MUTED))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .children(compact.then(||ds::icon(icon,ds::MUTED,15.)))
        .children((!compact).then(||preview(value,16)))
}
/// Narrow uses only icons; wide uses only compact localized text. The
/// sidebar and shell dimensions are subtracted before the composer width cap.
pub(super) fn composer_is_compact(viewport:f32,embedded:bool,floating:bool,sidebar_collapsed:bool)->bool{
    let sidebar=if sidebar_collapsed{0.}else if floating{142.}else{228.};
    (viewport-if embedded{64.}else{0.}-sidebar-48.).min(780.)<560.
}
pub(super) fn composer_action(id:impl Into<gpui::ElementId>,icon:&'static str,label:i18n::ActionText,enabled:bool,compact:bool)->gpui::Stateful<Div>{
    let tip=label.full;
    let control=div().id(id).h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).flex_shrink_0().px_2().flex().items_center().justify_center().rounded(px(6.))
        .border_1().border_color(rgb(COMPOSER_CONTROL_BORDER)).bg(rgb(if enabled{COMPOSER_CONTROL_BG}else{0xF5F6F7}))
        .text_xs().text_color(rgb(if enabled{ds::INK}else{ds::MUTED}))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .children(compact.then(||ds::icon(icon,if enabled{ds::INK}else{ds::MUTED},17.)))
        .children((!compact).then_some(label.label));
    if enabled{control.cursor_pointer().tab_index(0).hover(|s|s.bg(rgb(COMPOSER_CONTROL_HOVER))).active(|s|s.bg(rgb(COMPOSER_CONTROL_ACTIVE))).focus(|s|s.border_color(rgb(ds::ACCENT)))}else{control}
}
fn context_ratio(used:Option<u64>,size:Option<u64>)->Option<f32>{
    match (used,size){(Some(used),Some(size)) if size>0=>Some((used as f64/size as f64).clamp(0.,1.) as f32),_=>None}
}
fn display_number(value:Option<u64>)->String{
    value.map(|v|v.to_string()).unwrap_or_else(||i18n::text("agent.live.unreported").into())
}
fn compact_number(value:u64)->String{
    if value>=1_000_000{format!("{:.1}M",value as f64/1_000_000.)}
    else if value>=1000{format!("{:.1}k",value as f64/1000.)}
    else{value.to_string()}
}
/// A compact quota badge uses only one actual meter in provider order.
/// It never subtracts percentages, divides used by limit, or invents units.
#[derive(Clone,Debug,PartialEq)]
enum ReportedQuotaMetric{
    UsedPercent(f64),
    Remaining{amount:f64,unit:String},
    Used{amount:f64,unit:String},
}
#[derive(Clone,Debug,PartialEq)]
struct QuotaBadge{pool:String,meter:String,metric:ReportedQuotaMetric}
impl QuotaBadge{
    fn value(&self,compact:bool)->String{
        let unit_label=|unit:&str|if compact{preview(unit,8)}else{approval_visible(unit)};
        match &self.metric{
            ReportedQuotaMetric::UsedPercent(p)=>format!("{} {p}%",i18n::compact("agent.live.used")),
            ReportedQuotaMetric::Remaining{amount,unit}=>format!("{} {amount} {}",i18n::compact("agent.live.remaining"),unit_label(unit)),
            ReportedQuotaMetric::Used{amount,unit}=>format!("{} {amount} {}",i18n::compact("agent.live.used"),unit_label(unit)),
        }
    }
    fn label(&self)->String{format!("{} · {} · {}",approval_visible(&self.pool),approval_visible(&self.meter),self.value(false))}
}
fn primary_quota_badge(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Option<QuotaBadge>{
    for pool in &quota?.pools{
        for meter in &pool.meters{
            let meaningful_unit=meter.unit.as_ref().filter(|s|!s.is_empty());
            let metric=if let Some(p)=meter.used_percent.filter(|v|v.is_finite()&&*v>=0.){
                Some(ReportedQuotaMetric::UsedPercent(p))
            }else if let Some((amount,unit))=meter.remaining.filter(|v|v.is_finite()).zip(meaningful_unit){
                Some(ReportedQuotaMetric::Remaining{amount,unit:unit.clone()})
            }else if let Some((amount,unit))=meter.used.filter(|v|v.is_finite()&&*v>=0.).zip(meaningful_unit){
                Some(ReportedQuotaMetric::Used{amount,unit:unit.clone()})
            }else{None};
            if let Some(metric)=metric{return Some(QuotaBadge{pool:pool.label.clone().unwrap_or_else(||pool.pool_id.clone()),meter:meter.label.clone().unwrap_or_else(||meter.meter_id.clone()),metric});}
        }
    }
    None
}
#[derive(Clone,Default)]
struct UsageDisplay{
    context_used:Option<u64>,context_size:Option<u64>,
    turn_total:Option<u64>,model_total:Option<u64>,
    cost:Option<String>,details:Vec<String>,
    breakdown:Vec<(&'static str,Option<u64>)>,
}
impl UsageDisplay{
    fn tooltip(&self)->String{
        let missing=i18n::text("agent.live.unreported");
        [
            format!("{}: {} / {}",i18n::text("agent.live.context"),display_number(self.context_used),display_number(self.context_size)),
            format!("{}: {}",i18n::text("agent.live.turn"),display_number(self.turn_total)),
            format!("{}: {}",i18n::text("agent.live.model-call"),display_number(self.model_total)),
            format!("{}: {}",i18n::text("agent.live.cost"),self.cost.as_deref().unwrap_or(missing)),
        ].join("\n")
    }
    fn render(&self,_compact:bool,session:String,cx:&mut Context<AgentWindow>)->gpui::Stateful<Div>{
        let ratio=context_ratio(self.context_used,self.context_size);
        let tip:SharedString=self.tooltip().into();
        let detail=self.clone();
        div().id("live-acp-usage").size(px(COMPOSER_CONTROL_SIZE)).flex_shrink_0().flex().items_center().justify_center()
            .cursor_pointer().tab_index(0).rounded_full().border_1().border_color(rgb(COMPOSER_CONTROL_BORDER)).bg(rgb(COMPOSER_CONTROL_BG))
            .hover(|s|s.bg(rgb(COMPOSER_CONTROL_HOVER))).active(|s|s.bg(rgb(COMPOSER_CONTROL_ACTIVE))).focus(|s|s.border_color(rgb(ds::ACCENT)))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
            .child(context_ring(ratio,22.))
            .on_click(cx.listener(move|this,_,window,cx|{
                if this.active!=session{return;}
                let detail=detail.clone();
                let result=crate::owned_dialog::open(window,cx,crate::owned_dialog::DialogSpec::new(i18n::text("agent.live.context"),500.,490.).min_size(420.,380.),
                    move|_,_,_|ContextDetails{display:detail}).map(|_|());
                this.report_live_action(&session,result,cx);
            }))
    }

}
/// A neutral full circle when capacity is unknown. A reported zero is an
/// empty track; a reported usage above capacity is visually full but its
/// exact numeric overrun remains visible in the details.
fn context_ring(ratio:Option<f32>,size:f32)->impl IntoElement{
    gpui::canvas(|_,_,_|(),move|bounds,_,window,_|{
        let center=(f32::from(bounds.origin.x)+f32::from(bounds.size.width)/2.,f32::from(bounds.origin.y)+f32::from(bounds.size.height)/2.);
        let radius=(size/2.-2.).max(1.);
        let draw=|window:&mut Window,fraction:f32,color:u32|{
            if fraction<=0.{return;}
            let segments=((fraction*64.).ceil() as usize).max(1);
            let mut path=gpui::PathBuilder::stroke(px(2.4));
            for i in 0..=segments{
                let angle=-std::f32::consts::FRAC_PI_2+std::f32::consts::TAU*fraction*(i as f32/segments as f32);
                let pos=gpui::point(px(center.0+radius*angle.cos()),px(center.1+radius*angle.sin()));
                if i==0{path.move_to(pos);}else{path.line_to(pos);}
            }
            if let Ok(path)=path.build(){window.paint_path(path,rgb(color));}
        };
        draw(window,1.,if ratio.is_none(){0xA3A3A3}else{0xD5D9E0});
        if let Some(r)=ratio{draw(window,r,if r>=0.9{0xB45309}else{ds::ACCENT});}
    }).size(px(size)).flex_shrink_0()
}
struct ContextDetails{display:UsageDisplay}
impl Render for ContextDetails{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let d=&self.display;
        let ratio=context_ratio(d.context_used,d.context_size);
        div().size_full().min_h_0().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_3().child(context_ring(ratio,44.))
                .child(div().flex().flex_col().gap_1()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(i18n::text("agent.live.context")))
                    .child(div().text_lg().child(format!("{} / {}",display_number(d.context_used),display_number(d.context_size))))))
            .child(div().id("live-acp-context-detail").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                .children(d.breakdown.iter().map(|(key,value)|div().flex().items_center().gap_2().px_2().py_2().border_b_1().border_color(rgb(ds::LINE))
                    .child(div().flex_1().text_sm().child(i18n::text(key)))
                    .child(div().text_sm().text_color(rgb(if value.is_some(){ds::INK}else{ds::MUTED})).child(display_number(*value)))))
                .children(d.details.iter().skip(1).cloned().map(|row|div().text_xs().px_2().py_1().border_b_1().border_color(rgb(ds::LINE)).child(row))))
            .child(div().flex().justify_end().child(ds::action("live-acp-context-close","close",i18n::action("agent.back"),true)
                .on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
struct UsageDetails{title:&'static str,rows:Vec<String>}
impl Render for UsageDetails{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().min_h_0().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_2().child(ds::icon("info",ds::ACCENT,20.)).child(heading(i18n::text(self.title))))
            .child(div().id("live-acp-usage-detail").flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
                .children(self.rows.iter().cloned().map(|row|div().text_sm().px_2().py_2().border_b_1().border_color(rgb(ds::LINE)).child(row))))
            .child(div().flex().justify_end().child(ds::action("live-acp-usage-close","close",i18n::action("agent.back"),true)
                .on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
fn token_line(title:&str,counts:Option<&litshop_plugins::agent_telemetry::TokenUsage>)->String{
    let Some(counts)=counts else{return format!("{title}: {}",i18n::text("agent.live.unreported"));};
    let rows=[
        ("agent.live.total",Some(counts.total_tokens)),("agent.live.input",counts.input_tokens),
        ("agent.live.output",counts.output_tokens),("agent.live.cache-read",counts.cached_read_tokens),
        ("agent.live.cache-write",counts.cached_write_tokens),("agent.live.thought",counts.thought_tokens),
    ];
    format!("{title}\n{}",rows.into_iter().map(|(key,value)|format!("{}: {}",i18n::compact(key),display_number(value))).collect::<Vec<_>>().join(" · "))
}
fn quota_lines(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Vec<String>{
    let Some(quota)=quota else{return vec![format!("{}: {}",i18n::text("agent.live.quota"),i18n::text("agent.live.unreported"))];};
    let missing=i18n::text("agent.live.unreported");
    if quota.pools.is_empty(){return vec![format!("{}: {}",i18n::text("agent.live.quota"),i18n::text("agent.live.unavailable"))];}
    let mut rows=vec![format!("{}: {} {}",i18n::text("agent.live.quota"),quota.pools.len(),i18n::text("agent.live.pools"))];
    for pool in &quota.pools{
        rows.push(format!("{} · {}",approval_visible(pool.label.as_deref().unwrap_or(&pool.pool_id)),
            pool.state.map(|s|i18n::compact(match s{
                litshop_plugins::agent_telemetry::QuotaPoolState::Available=>"agent.live.available",
                litshop_plugins::agent_telemetry::QuotaPoolState::Exhausted=>"agent.live.exhausted",
                litshop_plugins::agent_telemetry::QuotaPoolState::Unavailable=>"agent.live.unavailable",
            })).unwrap_or(missing)));
        for m in &pool.meters{
            let number=|v:Option<f64>|v.map(|x|x.to_string()).unwrap_or_else(||missing.into());
            let percent=m.used_percent.map(|x|format!("{x}%")).unwrap_or_else(||missing.into());
            let status=m.status.map(|s|i18n::compact(match s{
                litshop_plugins::agent_telemetry::QuotaMeterStatus::Ok=>"agent.live.available",
                litshop_plugins::agent_telemetry::QuotaMeterStatus::Warning=>"agent.live.warning",
                litshop_plugins::agent_telemetry::QuotaMeterStatus::Exceeded=>"agent.live.exhausted",
                litshop_plugins::agent_telemetry::QuotaMeterStatus::Unknown=>"agent.live.unreported",
            })).unwrap_or(missing);
            rows.push(format!("{} · {}\n{}: {} · {}: {} · {}: {} · {}: {} {}\n{}: {} · {}: {}",
                approval_visible(m.label.as_deref().unwrap_or(&m.meter_id)),status,
                i18n::compact("agent.live.used"),percent,i18n::compact("agent.live.used"),number(m.used),
                i18n::compact("agent.live.limit"),number(m.limit),i18n::compact("agent.live.remaining"),number(m.remaining),
                m.unit.as_deref().map(approval_visible).unwrap_or_default(),i18n::compact("agent.live.period"),m.window.as_deref().map(approval_visible).unwrap_or_else(||missing.into()),
                i18n::compact("agent.live.reset"),m.resets_at.as_deref().map(approval_visible).unwrap_or_else(||missing.into())));
        }
    }
    rows
}
fn context_breakdown_rows(context:Option<&litshop_plugins::agent_telemetry::ContextUsage>)->Vec<(&'static str,Option<u64>)>{
    let breakdown=context.and_then(|c|c.breakdown.as_ref());
    vec![
        ("agent.context.tools",breakdown.and_then(|b|b.tools)),
        ("agent.context.conversation",breakdown.and_then(|b|b.conversation)),
        ("agent.context.system",breakdown.and_then(|b|b.system_prompt)),
        ("agent.context.mcp",breakdown.and_then(|b|b.mcp)),
        ("agent.context.unknown",context.map(|c|breakdown.map_or(c.used,|b|b.unclassified))),
    ]
}
fn usage_display(usage:&litshop_plugins::acp_sessions::SessionUsageSnapshot)->UsageDisplay{
    use litshop_plugins::agent_telemetry::CumulativeUsage;
    let context=usage.context.as_ref();
    let turn=usage.turn.as_ref();
    let model=usage.model_call.as_ref();
    let cost=context.and_then(|c|c.cost.as_ref()).map(|c|format!("{} {}",c.amount,approval_visible(&c.unit)));
    let mut display=UsageDisplay{
        context_used:context.map(|c|c.used),context_size:context.map(|c|c.size),
        turn_total:turn.map(|t|t.counts.total_tokens),model_total:model.map(|m|m.counts.total_tokens),
        cost,details:vec![],
        breakdown:context_breakdown_rows(context),
    };
    display.details.push(format!("{}: {} / {}",i18n::text("agent.live.context"),display_number(display.context_used),display_number(display.context_size)));
    display.details.push(token_line(i18n::text("agent.live.turn"),turn.map(|t|&t.counts)));
    let model_title=model.and_then(|m|m.model.as_ref()).map(|name|format!("{} · {}",i18n::text("agent.live.model-call"),approval_visible(name))).unwrap_or_else(||i18n::text("agent.live.model-call").into());
    display.details.push(token_line(&model_title,model.map(|m|&m.counts)));
    let cumulative=context.and_then(|c|match &c.cumulative{CumulativeUsage::Reported(counts)=>Some(counts),_=>None});
    display.details.push(token_line(i18n::text("agent.live.cumulative"),cumulative));
    display.details.push(format!("{}: {}",i18n::text("agent.live.cost"),display.cost.as_deref().unwrap_or_else(||i18n::text("agent.live.unreported"))));
    display
}
impl AgentWindow{
    pub(super) fn report_live_action(&mut self,id:&str,result:Result<()>,cx:&mut Context<Self>){
        if let Some(c)=self.conversations.get_mut(id){
            c.live_notice_until=result.is_err().then(||Instant::now()+Duration::from_secs(6));
        }
        cx.notify();
    }
    pub(super) fn render_live_session_usage(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Div{
        div().flex().items_center().gap_1().flex_shrink_0()
            .child(usage_display(&status.usage).render(compact,status.local_id.clone(),cx))
    }
    pub(super) fn render_live_quota_badge(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Option<Div>{
        let quota=(!status.quota_pending).then(||status.usage.account_quota.as_ref()).flatten();
        let primary=primary_quota_badge(quota);
        let label=if status.quota_pending{Some(i18n::compact("agent.live.updating").to_owned())}else{primary.as_ref().map(|b|b.value(true))};
        if label.is_none()&&!status.supports_account_quota{return None;}
        let detail_label=primary.as_ref().map(QuotaBadge::label).or_else(||label.clone()).unwrap_or_else(||i18n::text("agent.live.quota").into());
        let tip:SharedString=format!("{} · {}",i18n::text("agent.live.quota"),detail_label).into();
        let enabled=status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let session=status.local_id.clone();let refresh_id=session.clone();
        let details=quota_lines(quota);
        Some(div().flex().items_center().gap_1().flex_shrink_0()
            .children(label.map(|label|div().id("live-acp-quota").h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).flex().items_center().justify_center().gap_1().px_2().rounded(px(6.)).cursor_pointer().tab_index(0)
                .border_1().border_color(rgb(COMPOSER_CONTROL_BORDER)).bg(rgb(COMPOSER_CONTROL_BG))
                .text_xs().text_color(rgb(ds::INK)).hover(|s|s.bg(rgb(COMPOSER_CONTROL_HOVER))).active(|s|s.bg(rgb(COMPOSER_CONTROL_ACTIVE))).focus(|s|s.border_color(rgb(ds::ACCENT)))
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                .children(compact.then(||ds::icon("clock",ds::MUTED,16.)))
                .children((!compact).then(||format!("{} {}",i18n::compact("agent.live.quota"),label)))
                .on_click(cx.listener(move|this,_,window,cx|{
                    if this.active!=session{return;}
                    let details=details.clone();
                    let result=crate::owned_dialog::open(window,cx,crate::owned_dialog::DialogSpec::new(i18n::text("agent.live.quota"),520.,380.).min_size(420.,300.),
                        move|_,_,_|UsageDetails{title:"agent.live.quota",rows:details}).map(|_|());
                    this.report_live_action(&session,result,cx);
                }))))
            .children(status.supports_account_quota.then(||composer_action("live-acp-quota-refresh","refresh",i18n::action("agent.live.refresh-quota"),enabled,compact)
                .when(enabled,|el|el.on_click(cx.listener(move|this,_,_,cx|{
                    if this.active==refresh_id{let result=this.manager.refresh_account_quota(&refresh_id);this.report_live_action(&refresh_id,result,cx);}
                }))))))
    }
    pub(super) fn render_live_session_controls(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Div{
        let Some(negotiated)=status.negotiated.as_ref()else{return div()};
        let enabled=status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let mut indexed=negotiated.options.iter().enumerate().filter(|(_,o)|o.research_control_allowed()).collect::<Vec<_>>();
        indexed.sort_by_key(|(_,o)|option_priority(o.category.as_deref()));
        // Two narrow primary controls, with every additional option still
        // accessible via a single grouped menu. Wider composer has room for
        // context and speed when explicitly provided by the peer.
        let max_direct=2;
        let mut primary=Vec::new();let mut other=Vec::new();
        let mut categories=BTreeSet::new();
        for (i,option) in indexed{
            let priority=option_priority(option.category.as_deref());
            if priority<2&&primary.len()<max_direct&&categories.insert(priority){primary.push((i,option));}
            else{other.push(option.clone());}
        }
        let has_model=negotiated.options.iter().any(|o|o.category.as_deref()==Some("model"));
        let weak=cx.weak_entity();let id=status.local_id.clone();let revision=status.config_revision;
        div().flex().min_w_0().items_center().gap_1()
            .children((!has_model).then(||negotiated.current_model.as_ref().map(|v|readonly_current("agent","agent.settings.model",v,compact))).flatten())
            .children(primary.into_iter().map(|(i,o)|direct_control(o,i,status,enabled,compact,weak.clone(),cx)))
            .children((!other.is_empty()).then(||{
                let button=flat_dropdown(SharedString::from(format!("live-acp-more-{}",status.local_id)),"settings",i18n::compact("agent.settings.config-options"),i18n::text("agent.settings.config-options"),enabled,compact,cx);
                button.dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|mut menu,window,cx|{
                    for option in other.iter().cloned(){
                        let title=format!("{} · {}",preview(&option.label,28),preview_visible(&exact_current(&option),20));
                        let id=id.clone();let weak=weak.clone();
                        menu=menu.submenu(title,window,cx,move|menu,_,_|choice_items(menu,&option,&id,revision,&weak));
                    }
                    menu
                })
            }))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn context_meter_only_for_actual_nonzero_capacity(){
        assert_eq!(context_ratio(Some(50),Some(100)),Some(0.5));
        assert_eq!(context_ratio(Some(120),Some(100)),Some(1.));
        assert_eq!(context_ratio(Some(0),Some(100)),Some(0.));
        assert_eq!(context_ratio(Some(1),Some(0)),None);
        assert_eq!(context_ratio(Some(1),None),None);
        assert_eq!(context_ratio(None,Some(100)),None);
        assert_eq!(compact_number(1000),"1.0k");
        let empty=UsageDisplay::default();
        assert!(empty.tooltip().contains(i18n::text("agent.live.unreported")));
        assert!(!empty.tooltip().contains(i18n::text("agent.live.quota")));
        use litshop_plugins::agent_telemetry::{ContextUsage,CumulativeUsage,ModelCallUsage,TokenUsage,TurnUsage,TurnUsageSource,ReportedCost,AccountQuota};
        let counts=|total|TokenUsage{total_tokens:total,input_tokens:None,output_tokens:None,cached_read_tokens:None,cached_write_tokens:None,thought_tokens:None};
        let usage=litshop_plugins::acp_sessions::SessionUsageSnapshot{
            context:Some(ContextUsage{used:12,size:80,cost:Some(ReportedCost{amount:0.25,unit:"USD".into()}),cumulative:CumulativeUsage::Reported(counts(200)),breakdown:None}),
            model_call:Some(ModelCallUsage{model:Some("fixture".into()),counts:counts(21)}),
            turn:Some(TurnUsage{counts:counts(42),source:TurnUsageSource::LegacyAcp}),
            account_quota:Some(AccountQuota{pools:vec![]}),
        };
        let rendered=usage_display(&usage);
        assert_eq!((rendered.context_used,rendered.context_size,rendered.model_total,rendered.turn_total),(Some(12),Some(80),Some(21),Some(42)));
        assert_eq!(rendered.cost.as_deref(),Some("0.25 USD"));
        assert_eq!(rendered.breakdown.iter().map(|(_,v)|*v).collect::<Vec<_>>(),vec![None,None,None,None,Some(12)]);
        let mut breakdown=usage.clone();
        breakdown.context.as_mut().unwrap().breakdown=Some(litshop_plugins::agent_telemetry::ContextBreakdown{tools:Some(0),conversation:Some(5),system_prompt:Some(2),mcp:None,unclassified:5});
        assert_eq!(usage_display(&breakdown).breakdown.iter().map(|(_,v)|*v).collect::<Vec<_>>(),vec![Some(0),Some(5),Some(2),None,Some(5)]);
        assert!(!rendered.details.iter().any(|s|s.starts_with(i18n::text("agent.live.quota"))));
        assert!(rendered.details.iter().any(|s|s.contains("200")));
    }
    #[test]
    fn quota_badge_uses_actual_first_metric_without_inference(){
        use litshop_plugins::agent_telemetry::{AccountQuota,QuotaPool,QuotaMeter};
        let meter=|id:&str,percent,remaining,used,limit,unit:Option<&str>|QuotaMeter{
            meter_id:id.into(),label:None,used_percent:percent,used,limit,remaining,
            unit:unit.map(str::to_owned),window:None,resets_at:None,status:None,
        };
        let quota=|meters|AccountQuota{pools:vec![QuotaPool{pool_id:"fixture".into(),label:None,state:None,meters}]};
        assert!(primary_quota_badge(None).is_none());
        assert!(primary_quota_badge(Some(&quota(vec![meter("no-unit",None,None,Some(2.),Some(10.),None)]))).is_none());
        let q=quota(vec![meter("first",Some(42.),None,None,None,None),meter("credits",None,Some(12.25),None,None,Some("credits"))]);
        let first=primary_quota_badge(Some(&q)).unwrap();
        assert_eq!(first.metric,ReportedQuotaMetric::UsedPercent(42.));
        assert!(first.value(true).contains("42%"));assert!(!first.value(true).contains("58"));
        let q=quota(vec![meter("credits",None,Some(-1.25),Some(20.),Some(100.),Some("credits"))]);
        let remaining=primary_quota_badge(Some(&q)).unwrap();
        assert_eq!(remaining.metric,ReportedQuotaMetric::Remaining{amount:-1.25,unit:"credits".into()});
        assert!(remaining.value(true).contains("-1.25 credits"));
        let q=quota(vec![meter("only-used",None,None,Some(3.),Some(10.),Some("requests"))]);
        assert_eq!(primary_quota_badge(Some(&q)).unwrap().metric,ReportedQuotaMetric::Used{amount:3.,unit:"requests".into()});
    }
    #[test]
    fn provider_categories_do_not_invent_values(){
        assert_eq!(option_icon(Some("thought_level")),"research");
        assert_eq!(option_priority(Some("speed")),4);
        assert_eq!(option_priority(Some("unrecognized")),6);
        assert_eq!(option_icon(Some("model_config")),"filter");
        assert_eq!(option_priority(Some("model_config")),2);
        assert_eq!(preview("abcdef",3),"abc…");
        assert!(composer_is_compact(800.,true,false,false));
        assert!(!composer_is_compact(1280.,true,false,false));
        assert!(composer_is_compact(500.,false,true,true));
        assert!(!composer_is_compact(800.,false,false,true));
    }
}
