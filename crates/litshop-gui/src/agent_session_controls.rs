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
fn direct_control(option:&AgentOptionView,index:usize,status:&SessionStatus,enabled:bool,compact:bool,weak:WeakEntity<AgentWindow>)->impl IntoElement{
    let current=exact_current(option);
    let exact=match &option.current{ConfigValue::Boolean(v)=>v.to_string(),ConfigValue::Select(v)=>approval_visible(v)};
    let tip=format!("{} · {}\n{} = {}{}",approval_visible(&option.label),current,approval_visible(&option.id),exact,option.description.as_ref().map(|v|format!("\n{}",approval_visible(v))).unwrap_or_default());
    let id=status.local_id.clone();let revision=status.config_revision;
    let icon=option_icon(option.category.as_deref());let option=option.clone();
    Button::new(SharedString::from(format!("live-acp-option-{}-{index}",status.local_id))).small().ghost()
        .icon(gpui_component::Icon::empty().path(format!("lit/icons/{icon}.svg")))
        .label(preview_visible(&current,if compact{10}else{15})).tooltip(tip).disabled(!enabled)
        .dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|menu,_,_|choice_items(menu,&option,&id,revision,&weak))
}
fn readonly_current(icon:&'static str,label:&'static str,value:&str,compact:bool)->gpui::Stateful<Div>{
    let tip:SharedString=format!("{} · {}",i18n::text(label),approval_visible(value)).into();
    div().id(SharedString::from(format!("live-acp-readonly-{icon}"))).min_w_0().flex().items_center().gap_1()
        .px_1().text_xs().text_color(rgb(ds::MUTED))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(ds::icon(icon,ds::MUTED,15.)).child(preview(value,if compact{10}else{15}))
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
#[derive(Default)]
struct UsageDisplay{
    context_used:Option<u64>,context_size:Option<u64>,
    turn_total:Option<u64>,model_total:Option<u64>,
    cost:Option<String>,quota_count:Option<usize>,quota_pending:bool,details:Vec<String>,
}
impl UsageDisplay{
    fn tooltip(&self)->String{
        let missing=i18n::text("agent.live.unreported");
        [
            format!("{}: {} / {}",i18n::text("agent.live.context"),display_number(self.context_used),display_number(self.context_size)),
            format!("{}: {}",i18n::text("agent.live.turn"),display_number(self.turn_total)),
            format!("{}: {}",i18n::text("agent.live.model-call"),display_number(self.model_total)),
            format!("{}: {}",i18n::text("agent.live.cost"),self.cost.as_deref().unwrap_or(missing)),
            format!("{}: {}",i18n::text("agent.live.quota"),if self.quota_pending{i18n::text("agent.live.updating").into()}else{match self.quota_count{Some(0)=>i18n::text("agent.live.unavailable").into(),Some(n)=>format!("{n} {}",i18n::text("agent.live.pools")),None=>missing.into()}}),
        ].join("\n")
    }
    fn render(&self,compact:bool,session:String,cx:&mut Context<AgentWindow>)->gpui::Stateful<Div>{
        let ratio=context_ratio(self.context_used,self.context_size);
        let (icon,color)=match ratio{
            Some(r) if r>=0.9=>("document",0xB45309),
            Some(_)=>("document",ds::ACCENT),
            None=>("info",ds::MUTED),
        };
        let tip:SharedString=self.tooltip().into();
        let details=self.details.clone();
        div().id("live-acp-usage").min_w_0().flex().items_center().gap_1().px_1()
            .text_xs().text_color(rgb(color)).cursor_pointer().tab_index(0).rounded_md()
            .hover(|s|s.bg(rgb(ds::ACCENT_HOVER)))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
            .child(ds::icon(icon,color,15.))
            .children(ratio.map(|r|div().w(px(if compact{24.}else{38.})).h(px(5.)).rounded_full()
                .bg(rgb(0xE4E7EC)).overflow_hidden()
                .child(div().w(px(if compact{24.*r}else{38.*r})).h_full().rounded_full().bg(rgb(color)))))
            .children((!compact).then(||self.context_used.zip(self.context_size).filter(|(_,size)|*size>0)
                .map(|(used,size)|format!("{}/{}",compact_number(used),compact_number(size)))).flatten())
            .children(self.turn_total.map(|total|("agent.live.turn",total)).or_else(||self.model_total.map(|total|("agent.live.model-call",total))).map(|(key,total)|format!("{} {}T",i18n::compact(key),compact_number(total))))
            .children((!compact).then(||self.cost.as_ref().map(|c|preview_visible(c,14))).flatten())
            .on_click(cx.listener(move|this,_,window,cx|{
                if this.active!=session{return;}
                let details=details.clone();
                let result=crate::owned_dialog::open(window,cx,crate::owned_dialog::DialogSpec::new(i18n::text("agent.live.usage"),620.,520.).min_size(480.,380.),
                    move|_,_,_|UsageDetails{rows:details}).map(|_|());
                this.report_live_action(&session,result,cx);
            }))
    }
}
struct UsageDetails{rows:Vec<String>}
impl Render for UsageDetails{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().min_h_0().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_2().child(ds::icon("info",ds::ACCENT,20.)).child(heading(i18n::text("agent.live.usage"))))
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
fn usage_display(usage:&litshop_plugins::acp_sessions::SessionUsageSnapshot,quota_pending:bool)->UsageDisplay{
    use litshop_plugins::agent_telemetry::CumulativeUsage;
    let context=usage.context.as_ref();
    let turn=usage.turn.as_ref();
    let model=usage.model_call.as_ref();
    let cost=context.and_then(|c|c.cost.as_ref()).map(|c|format!("{} {}",c.amount,approval_visible(&c.unit)));
    let quota=(!quota_pending).then(||usage.account_quota.as_ref()).flatten();
    let mut display=UsageDisplay{
        context_used:context.map(|c|c.used),context_size:context.map(|c|c.size),
        turn_total:turn.map(|t|t.counts.total_tokens),model_total:model.map(|m|m.counts.total_tokens),
        cost,quota_count:quota.map(|q|q.pools.len()),quota_pending,details:vec![],
    };
    display.details.push(format!("{}: {} / {}",i18n::text("agent.live.context"),display_number(display.context_used),display_number(display.context_size)));
    display.details.push(token_line(i18n::text("agent.live.turn"),turn.map(|t|&t.counts)));
    let model_title=model.and_then(|m|m.model.as_ref()).map(|name|format!("{} · {}",i18n::text("agent.live.model-call"),approval_visible(name))).unwrap_or_else(||i18n::text("agent.live.model-call").into());
    display.details.push(token_line(&model_title,model.map(|m|&m.counts)));
    let cumulative=context.and_then(|c|match &c.cumulative{CumulativeUsage::Reported(counts)=>Some(counts),_=>None});
    display.details.push(token_line(i18n::text("agent.live.cumulative"),cumulative));
    display.details.push(format!("{}: {}",i18n::text("agent.live.cost"),display.cost.as_deref().unwrap_or_else(||i18n::text("agent.live.unreported"))));
    if quota_pending{display.details.push(format!("{}: {}",i18n::text("agent.live.quota"),i18n::text("agent.live.updating")));}
    else{display.details.extend(quota_lines(quota));}
    display
}
impl AgentWindow{
    fn recognized_agy_manual_quota(&self,status:&SessionStatus)->bool{
        !status.supports_account_quota&&!status.quota_pending&&status.usage.account_quota.is_none()
            &&self.registry.profiles.iter().any(|p|p.id==status.binding.profile_id&&p.revision==status.binding.profile_revision
                &&self.catalog.recognizes_kind(p,litshop_plugins::agent_catalog::AgentKind::Antigravity))
    }
    fn status_usage_display(&self,status:&SessionStatus)->UsageDisplay{
        let mut display=usage_display(&status.usage,status.quota_pending);
        if self.recognized_agy_manual_quota(status){display.details.push(i18n::text("agent.live.agy-manual-quota").into());}
        display
    }
    pub(super) fn report_live_action(&mut self,id:&str,result:Result<()>,cx:&mut Context<Self>){
        if let Some(c)=self.conversations.get_mut(id){
            c.live_notice_until=result.is_err().then(||Instant::now()+Duration::from_secs(6));
        }
        cx.notify();
    }
    pub(super) fn render_live_session_usage(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Div{
        div().flex().items_center().gap_1().flex_shrink_0()
            .child(self.status_usage_display(status).render(compact,status.local_id.clone(),cx))
    }
    pub(super) fn render_live_quota_badge(&self,status:&SessionStatus,cx:&mut Context<Self>)->Div{
        let quota=(!status.quota_pending).then(||status.usage.account_quota.as_ref()).flatten();
        let primary=primary_quota_badge(quota);
        let label=if status.quota_pending{i18n::compact("agent.live.updating").into()}else{
            primary.as_ref().map(|b|b.value(true)).unwrap_or_else(||{
                i18n::text(if quota.is_some_and(|q|q.pools.is_empty()){"agent.live.unavailable"}else{"agent.live.unreported"}).into()
            })
        };
        let detail_label=primary.as_ref().map(QuotaBadge::label).unwrap_or_else(||label.clone());
        let tip:SharedString=format!("{} · {}{}",i18n::text("agent.live.quota"),detail_label,
            if self.recognized_agy_manual_quota(status){format!("\n{}",i18n::text("agent.live.agy-manual-quota"))}else{String::new()}).into();
        let enabled=status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let session=status.local_id.clone();let refresh_id=session.clone();
        let details=self.status_usage_display(status).details;
        div().flex().items_center().gap_1().flex_shrink_0()
            .child(div().id("live-acp-quota").flex().items_center().gap_1().px_2().py_1().rounded_md().cursor_pointer().tab_index(0)
                .text_xs().text_color(rgb(ds::MUTED)).hover(|s|s.bg(rgb(ds::ACCENT_HOVER)))
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                .child(ds::icon("clock",ds::MUTED,14.)).child(i18n::compact("agent.live.quota")).child(label)
                .on_click(cx.listener(move|this,_,window,cx|{
                    if this.active!=session{return;}
                    let details=details.clone();
                    let result=crate::owned_dialog::open(window,cx,crate::owned_dialog::DialogSpec::new(i18n::text("agent.live.usage"),620.,520.).min_size(480.,380.),
                        move|_,_,_|UsageDetails{rows:details}).map(|_|());
                    this.report_live_action(&session,result,cx);
                })))
            .children(status.supports_account_quota.then(||ds::chat_action("live-acp-quota-refresh","refresh",i18n::action("agent.live.refresh-quota"),enabled)
                .when(enabled,|el|el.on_click(cx.listener(move|this,_,_,cx|{
                    if this.active==refresh_id{let result=this.manager.refresh_account_quota(&refresh_id);this.report_live_action(&refresh_id,result,cx);}
                })))))
    }
    pub(super) fn render_live_session_controls(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Div{
        let Some(negotiated)=status.negotiated.as_ref()else{return div()};
        let enabled=status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let mut indexed=negotiated.options.iter().enumerate().collect::<Vec<_>>();
        indexed.sort_by_key(|(_,o)|option_priority(o.category.as_deref()));
        // Two narrow primary controls, with every additional option still
        // accessible via a single grouped menu. Wider composer has room for
        // context and speed when explicitly provided by the peer.
        let max_direct=if compact{2}else{4};
        let mut primary=Vec::new();let mut other=Vec::new();
        let mut categories=BTreeSet::new();
        for (i,option) in indexed{
            let priority=option_priority(option.category.as_deref());
            if priority<6&&primary.len()<max_direct&&categories.insert(priority){primary.push((i,option));}
            else{other.push(option.clone());}
        }
        let has_model=negotiated.options.iter().any(|o|o.category.as_deref()==Some("model"));
        let has_mode=negotiated.options.iter().any(|o|o.category.as_deref()==Some("mode"));
        let weak=cx.weak_entity();let id=status.local_id.clone();let revision=status.config_revision;
        div().flex().min_w_0().items_center().gap_1()
            .children((!has_model).then(||negotiated.current_model.as_ref().map(|v|readonly_current("agent","agent.settings.model",v,compact))).flatten())
            .children((!has_mode&&!compact).then(||negotiated.current_mode.as_ref().map(|v|readonly_current("layout","agent.settings.mode",v,compact))).flatten())
            .children(primary.into_iter().map(|(i,o)|direct_control(o,i,status,enabled,compact,weak.clone())))
            .children((!other.is_empty()).then(||Button::new(SharedString::from(format!("live-acp-more-{}",status.local_id))).small().ghost()
                .icon(gpui_component::Icon::empty().path("lit/icons/settings.svg"))
                .tooltip(i18n::text("agent.settings.config-options")).disabled(!enabled)
                .dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|mut menu,window,cx|{
                    for option in other.iter().cloned(){
                        let title=format!("{} · {}",preview(&option.label,28),preview_visible(&exact_current(&option),20));
                        let id=id.clone();let weak=weak.clone();
                        menu=menu.submenu(title,window,cx,move|menu,_,_|choice_items(menu,&option,&id,revision,&weak));
                    }
                    menu
                })))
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
        assert!(empty.tooltip().contains(i18n::text("agent.live.quota")));
        use litshop_plugins::agent_telemetry::{ContextUsage,CumulativeUsage,ModelCallUsage,TokenUsage,TurnUsage,TurnUsageSource,ReportedCost,AccountQuota};
        let counts=|total|TokenUsage{total_tokens:total,input_tokens:None,output_tokens:None,cached_read_tokens:None,cached_write_tokens:None,thought_tokens:None};
        let usage=litshop_plugins::acp_sessions::SessionUsageSnapshot{
            context:Some(ContextUsage{used:12,size:80,cost:Some(ReportedCost{amount:0.25,unit:"USD".into()}),cumulative:CumulativeUsage::Reported(counts(200))}),
            model_call:Some(ModelCallUsage{model:Some("fixture".into()),counts:counts(21)}),
            turn:Some(TurnUsage{counts:counts(42),source:TurnUsageSource::LegacyAcp}),
            account_quota:Some(AccountQuota{pools:vec![]}),
        };
        let rendered=usage_display(&usage,false);
        assert_eq!((rendered.context_used,rendered.context_size,rendered.model_total,rendered.turn_total),(Some(12),Some(80),Some(21),Some(42)));
        assert_eq!(rendered.cost.as_deref(),Some("0.25 USD"));
        assert_eq!(rendered.quota_count,Some(0));
        let pending=usage_display(&usage,true);
        assert_eq!(pending.quota_count,None);assert!(pending.quota_pending);
        assert!(pending.tooltip().contains(i18n::text("agent.live.updating")));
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
    }
}
