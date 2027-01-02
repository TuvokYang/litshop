//! Live, session-local ACP controls. The provider's exact advertised choices
//! are the only selectable values; labels and telemetry remain display data.
use super::*;
use gpui::WeakEntity;
use gpui_component::{menu::PopupMenu,Disableable,ActiveTheme};
use super::agent_composer_palette::ComposerPalette;
use litshop_plugins::acp_sessions::{AgentOptionView,SessionStatus,ModelCapacityControl};

fn composer_primary_kind(category:Option<&str>,id:&str)->Option<u8>{
    match category{
        Some("model")=>Some(0),Some("thought_level")=>Some(1),
        None=>{
            let id=id.chars().filter(|c|c.is_ascii_alphanumeric()).map(|c|c.to_ascii_lowercase()).collect::<String>();
            match id.as_str(){
                "model"|"modelid"|"modelselection"=>Some(0),
                "thoughtlevel"|"reasoningeffort"|"reasoning"|"reasoninglevel"=>Some(1),
                _=>None,
            }
        },
        _=>None,
    }
}
pub(super) fn capacity_choice_key(option:&AgentOptionView)->Option<&'static str>{
    match option.model_capacity_control()?{
        ModelCapacityControl::ContextWindow=>Some("agent.settings.acp-context-choice"),
        ModelCapacityControl::MaxOutput=>Some("agent.settings.acp-output-choice"),
    }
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
        ConfigValue::Select(_)=>approval_visible(name),
    }
}
fn choice_items(mut menu:PopupMenu,option:&AgentOptionView,id:&str,epoch:&str,revision:u64,weak:&WeakEntity<AgentWindow>,prefix:Option<&str>)->PopupMenu{
    for (value,name) in &option.values{
        let visible=value_name(value,name);
        // A user must be able to distinguish the offered choices without
        // raw protocol IDs. Ambiguous display labels stay in full settings.
        if option.values.iter().filter(|(v,n)|value_name(v,n)==visible).count()!=1{continue;}
        let value=value.clone();let oid=option.id.clone();let session=id.to_owned();let epoch=epoch.to_owned();let weak=weak.clone();
        let label=if let Some(prefix)=prefix{format!("{prefix} · {visible}")}else{visible};
        menu=menu.item(PopupMenuItem::new(label).checked(value==option.current)
            .on_click(move|_,_,cx|{
                let _=weak.update(cx,|this,cx|{
                    // A menu from another tab or older provider projection
                    // cannot mutate the currently selected session.
                    if this.active!=session||this.manager.status(&session).is_none_or(|s|s.session_epoch!=epoch||s.config_revision!=revision){return;}
                    let result=this.manager.set_config_option(&session,revision,&oid,value.clone());
                    this.report_live_action(&session,result.map(|_|()),cx);
                });
            }));
    }
    menu
}
// Toolbar controls have a transparent resting state; the composer shell is the only border.

const COMPOSER_CONTROL_SIZE:f32=34.;
const COMPOSER_FRAME_RADIUS:f32=17.;
const COMPOSER_INPUT_RADIUS:f32=14.;
const COMPOSER_AUTHORITY_HEIGHT:f32=28.;
pub(super) fn composer_palette(cx:&App)->ComposerPalette{ComposerPalette::for_dark(cx.theme().mode.is_dark())}
/// One native implementation of the confirmed WebView input hierarchy:
/// outer authority surface, inner editable input/action row, and metadata
/// toolbar. Keep the existing native hit target and measured policy inset.
pub(super) fn canonical_composer_frame(cx:&App)->Div{
    let p=composer_palette(cx);
    div().w_full().min_w_0().rounded(px(COMPOSER_FRAME_RADIUS)).border_1().border_color(rgb(p.border)).bg(rgb(p.frame))
        .p(px(research_column::FRAME_PADDING)).flex().flex_col().gap_1()
}
pub(super) fn canonical_composer_surface(cx:&App)->Div{
    let p=composer_palette(cx);
    div().w_full().min_w_0().rounded(px(COMPOSER_INPUT_RADIUS)).border_t_1().border_color(rgb(p.border)).bg(rgb(p.input))
        .px(px(10.)).pt(px(7.)).pb(px(1.)).flex().flex_col().gap_1()
}
pub(super) fn canonical_composer_authority()->Div{
    div().w_full().min_w_0().h(px(COMPOSER_AUTHORITY_HEIGHT)).flex_shrink_0().flex().items_center().gap_1()
}
pub(super) fn canonical_composer_action_row()->Div{
    div().w_full().min_w_0().h(px(COMPOSER_CONTROL_SIZE)).flex_shrink_0().flex().items_center().gap_1()
}
pub(super) fn canonical_composer_toolbar()->Div{
    div().w_full().min_w_0().h(px(COMPOSER_CONTROL_SIZE)).flex_shrink_0().flex().items_center().gap_1()
}
/// No actual research owner policy projection in this surface. The neutral
/// shield is display-only: it must not use the ordinary Agent's draft grant.
pub(super) fn study_composer_unknown_authority(cx:&App)->impl IntoElement+use<>{
    let p=composer_palette(cx);
    div().id("study-composer-authority-unknown").h(px(COMPOSER_AUTHORITY_HEIGHT)).flex().items_center().gap_1().px_2()
        .text_xs().text_color(rgb(p.muted)).child(ds::icon("shield",p.muted,14.))
        .child(format!("{} —",i18n::compact("agent.permission.label")))
}

fn flat_variant(cx:&App)->gpui_component::button::ButtonCustomVariant{
    let palette=composer_palette(cx);
    gpui_component::button::ButtonCustomVariant::new(cx)
        .color(gpui::rgba(0x00000000).into()).border(gpui::rgba(0x00000000).into())
        .foreground(rgb(palette.ink).into()).hover(rgb(palette.hover).into())
        .active(rgb(palette.active).into()).shadow(false)
}
pub(super) fn flat_dropdown(id:impl Into<gpui::ElementId>,icon:&'static str,label:&str,tip:impl Into<SharedString>,enabled:bool,compact:bool,cx:&App)->Button{
    let palette=composer_palette(cx);
    let button=Button::new(id).small().custom(flat_variant(cx)).rounded(px(6.))
        .h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).px_2()
        .tooltip(tip).disabled(!enabled);
    // Explicit child foreground avoids the component's generic red hover
    // text. Narrow and wide controls have exactly one presentation.
    if compact{
        button.w(px(COMPOSER_CONTROL_SIZE)).px_0().child(ds::icon(icon,if enabled{palette.ink}else{palette.muted},17.))
    }else{
        button.child(div().text_xs().text_color(rgb(if enabled{palette.ink}else{palette.muted})).child(label.to_owned()))
    }
}
pub(super) fn composer_primary(o:&AgentOptionView)->Option<u8>{
    o.research_control_allowed().then(||composer_primary_kind(o.category.as_deref(),&o.id)).flatten()
}
fn append_capacity_choices(mut menu:PopupMenu,choices:&[AgentOptionView],id:&str,epoch:&str,revision:u64,weak:&WeakEntity<AgentWindow>)->PopupMenu{
    for option in choices{
        let key=match option.model_capacity_control(){
            Some(ModelCapacityControl::ContextWindow)=>"agent.live.context-window-choice",
            Some(ModelCapacityControl::MaxOutput)=>"agent.live.max-output-choice",
            None=>continue,
        };
        // A flat menu must not force a choice between indistinguishable
        // labels. Leave ambiguous provider settings in full Agent config.
        let labels=option.values.iter().map(|(_,name)|approval_visible(name)).collect::<BTreeSet<_>>();
        if labels.len()!=option.values.len(){continue;}
        menu=choice_items(menu,option,id,epoch,revision,weak,Some(i18n::text(key)));
    }
    menu
}
fn model_hover(status:Option<&SessionStatus>,name:&str)->String{
    // Only live reported capacity, actual selected tiers and current
    // accepted input modalities. No catalog inference or internal option IDs.
    let observed=status.filter(|s|matches!(s.phase,SessionPhase::Ready|SessionPhase::Running));
    let window=observed.and_then(|s|s.usage.context.as_ref()).filter(|u|u.size>0).map(|u|compact_number(u.size)).unwrap_or_else(||"—".into());
    let choices=observed.and_then(|s|s.negotiated.as_ref()).map(|caps|capacity_groups(&caps.options)).unwrap_or_default();
    let context_tier=choices.iter().find(|o|o.model_capacity_control()==Some(ModelCapacityControl::ContextWindow)).map(exact_current);
    let output=choices.iter().find(|o|o.model_capacity_control()==Some(ModelCapacityControl::MaxOutput)).map(exact_current);
    let modes=observed.and_then(|s|s.negotiated.as_ref()).map(|caps|{
        let p=caps.prompt_capabilities;
        [("agent.model.text-input",p.text),("agent.model.image-input",p.image),("agent.model.audio-input",p.audio),("agent.model.embedded-context",p.embedded_resource)]
            .into_iter().filter_map(|(key,yes)|yes.then(||i18n::text(key))).collect::<Vec<_>>().join(" · ")
    }).filter(|s|!s.is_empty()).unwrap_or_else(||"—".into());
    let mut rows=vec![approval_visible(name),format!("{}: {window}",i18n::text("agent.live.context-window-choice"))];
    if let Some(tier)=context_tier{rows.push(format!("{}: {tier}",i18n::text("agent.live.context-tier")));}
    rows.push(match output{Some(tier)=>format!("{}: {tier}",i18n::text("agent.live.output-tier")),None=>format!("{}: —",i18n::text("agent.live.max-output-choice"))});
    rows.push(format!("{}: {modes}",i18n::text("agent.live.input-capabilities")));
    rows.join("\n")
}
fn direct_control(option:&AgentOptionView,index:usize,kind:u8,status:&SessionStatus,enabled:bool,compact:bool,weak:WeakEntity<AgentWindow>,cx:&App)->impl IntoElement{
    let current=exact_current(option);
    let tip=if kind==0{model_hover(Some(status),&current)}else{format!("{}: {}",approval_visible(&option.label),current)};
    let choices=if kind==0{status.negotiated.as_ref().map(|n|capacity_groups(&n.options)).unwrap_or_default()}else{vec![]};
    let id=status.local_id.clone();let epoch=status.session_epoch.clone();let revision=status.config_revision;
    let icon=if kind==0{"agent"}else{"research"};let option=option.clone();
    let text=preview_visible(&current,16);
    let button=flat_dropdown(SharedString::from(format!("live-acp-option-{}-{}-{}-{index}",status.local_id,status.session_epoch,status.config_revision)),icon,&text,tip,enabled,compact,cx);
    button.dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|menu,_,_|{
        let menu=choice_items(menu,&option,&id,&epoch,revision,&weak,None);
        append_capacity_choices(menu,&choices,&id,&epoch,revision,&weak)
    })
}
fn readonly_current(id:&'static str,icon:&'static str,tip:String,value:&str,compact:bool,palette:ComposerPalette)->gpui::Stateful<Div>{
    let tip:SharedString=tip.into();
    div().id(id).min_w_0().flex().items_center().gap_1()
        .h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).px_2().justify_center().rounded(px(6.))
        .text_xs().text_color(rgb(palette.muted))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .children(compact.then(||ds::icon(icon,palette.muted,15.)))
        .children((!compact).then(||preview(value,16)))
}
fn neutral_value(id:&'static str,icon:&'static str,key:&str,value:&str,compact:bool,cx:&App)->gpui::Stateful<Div>{
    readonly_current(id,icon,format!("{}: {}",i18n::text(key),i18n::text("agent.live.unreported")),value,compact,composer_palette(cx))
}
pub(super) fn composer_unknown_model(compact:bool,cx:&App)->gpui::Stateful<Div>{
    neutral_value("composer-model-unknown","document","agent.settings.model",&format!("{} —",i18n::compact("agent.settings.model")),compact,cx)
}
pub(super) fn composer_unknown_effort(compact:bool,cx:&App)->gpui::Stateful<Div>{
    neutral_value("composer-effort-unknown","research","agent.live.thought",&format!("{} —",i18n::compact("agent.live.thought")),compact,cx)
}
pub(super) fn composer_unknown_account(compact:bool,cx:&App)->Div{
    div().flex().items_center().gap_1().flex_shrink_0()
        .child(neutral_value("composer-quota-unknown","clock","agent.live.quota","—%",compact,cx))
        .child(neutral_value("composer-balance-unknown","document","agent.live.balance","—",compact,cx))
}
pub(super) fn composer_unknown_tps(cx:&App)->Div{
    div().min_w_0().h(px(COMPOSER_CONTROL_SIZE)).flex().items_center().px_1()
        .text_xs().text_color(rgb(composer_palette(cx).muted)).child("TPS —")
}
/// Research actors do not share the ordinary SessionManager. Until their
/// exact current projection reports capabilities, these controls are only
/// neutral placeholders; no attachment/voice action is invented.
pub(super) fn study_composer_unknown_agent(compact:bool,cx:&App)->gpui::Stateful<Div>{
    neutral_value("study-composer-agent-unknown","agent","agent.choose","Agent —",compact,cx)
}
pub(super) fn study_composer_source_slots(cx:&App)->Div{
    div().flex().items_center().gap_1().flex_shrink_0()
        .child(composer_action_themed("study-composer-context-unavailable","at-sign",i18n::action("agent.add-source"),false,true,cx))
        .child(composer_action_themed("study-composer-attachment-unavailable","add",i18n::action("agent.attachment.add"),false,true,cx))
}
pub(super) fn study_composer_voice_slot(cx:&App)->gpui::Stateful<Div>{
    composer_action_themed("study-composer-voice-unavailable","mic",i18n::action("agent.voice.start"),false,true,cx)
}
pub(super) fn study_composer_toolbar(agent:impl IntoElement,scope:&'static str,compact:bool,cx:&App)->Div{
    canonical_composer_toolbar()
        .child(div().id(SharedString::from(format!("study-composer-choices-{scope}"))).flex_1().min_w_0().flex().items_center().gap_1().overflow_x_scroll()
            .child(agent).child(composer_unknown_model(compact,cx)).child(composer_unknown_effort(compact,cx)))
        .child(composer_unknown_tps(cx)).child(composer_unknown_account(compact,cx))
        .child(study_composer_unknown_context(scope,cx))
}
/// Fill only the existing research composer slots with a host-private
/// exact actor projection. The unknown layout is the same; no setter,
/// account refresh, extra permission, or ordinary conversation manager.
pub(super) fn study_composer_toolbar_observed(agent:impl IntoElement,scope:&'static str,compact:bool,
    telemetry:Option<(&litshop_research::native_research_owner::NativeMainTelemetry,&str)>,cx:&App)->Div{
    let Some((view,epoch))=telemetry else{return study_composer_toolbar(agent,scope,compact,cx)};
    if view.config_pending{return study_composer_toolbar(agent,scope,compact,cx);}
    let palette=composer_palette(cx);
    let session=format!("native-{scope}-{epoch}-{}",view.config_revision);
    let model=view.model.as_deref().unwrap_or("—");
    let mut tip=vec![approval_visible(model),
        format!("{}: {}",i18n::text("agent.live.context-window-choice"),view.context.as_ref().map(|v|compact_number(v.size)).unwrap_or_else(||"—".into()))];
    if let Some(tier)=&view.context_tier{tip.push(format!("{}: {}",i18n::text("agent.live.context-tier"),approval_visible(tier)));}
    tip.push(match &view.output_tier{Some(tier)=>format!("{}: {}",i18n::text("agent.live.output-tier"),approval_visible(tier)),None=>format!("{}: —",i18n::text("agent.live.max-output-choice"))});
    let modes=view.capabilities.map(|p|[("agent.model.text-input",p.text),("agent.model.image-input",p.image),("agent.model.audio-input",p.audio),("agent.model.embedded-context",p.embedded_resource)]
        .into_iter().filter_map(|(key,yes)|yes.then(||i18n::text(key))).collect::<Vec<_>>().join(" · ")).filter(|s|!s.is_empty()).unwrap_or_else(||"—".into());
    tip.push(format!("{}: {modes}",i18n::text("agent.live.input-capabilities")));
    let model_control=readonly_current("study-model-observed","document",tip.join("\n"),
        &view.model.as_deref().map(str::to_owned).unwrap_or_else(||format!("{} —",i18n::compact("agent.settings.model"))),compact,palette);
    let effort_control=view.effort.as_ref().map(|value|readonly_current("study-effort-observed","research",approval_visible(value),value,compact,palette))
        .unwrap_or_else(||composer_unknown_effort(compact,cx));
    let display=view.context.as_ref().map(|v|{
        let breakdown=v.breakdown.as_ref().map(|b|[
            ("agent.context.tools",b.tools),("agent.context.conversation",b.conversation),
            ("agent.context.system",b.system_prompt),("agent.context.mcp",b.mcp),
        ].into_iter().filter_map(|(key,count)|count.map(|n|(key,n))).collect()).unwrap_or_default();
        UsageDisplay{context_used:Some(v.used),context_size:Some(v.size),breakdown,..Default::default()}
    }).unwrap_or_default();
    // Percent/rate allowance and actual currency/credit balance remain
    // distinct. Never treat used cost, a nonmoney remaining count or catalog
    // reference as a balance, or manufacture a percentage from used/limit.
    let quota=view.quota.as_ref();
    let mut allowances=reported_percentages(quota).into_iter().take(2).collect::<Vec<_>>();
    if allowances.is_empty(){
        if let Some(badge)=quota.and_then(|q|q.pools.iter().find_map(|pool|pool.meters.iter().find_map(|meter|{
            let unit=meter.unit.as_ref().filter(|u|!balance_unit(u)&&!u.is_empty())?;
            let metric=meter.remaining.filter(|n|n.is_finite()).map(|amount|ReportedQuotaMetric::Remaining{amount,unit:unit.clone()})
                .or_else(||meter.used.filter(|n|n.is_finite()&&*n>=0.).map(|amount|ReportedQuotaMetric::Used{amount,unit:unit.clone()}))?;
            Some(meter_badge(pool,meter,metric))
        }))){allowances.push(badge);}
    }
    let balance=reported_balance(quota).filter(|b|matches!(&b.metric,ReportedQuotaMetric::Remaining{unit,..} if balance_unit(unit)));
    let details=quota_lines(quota);
    let allowance=if let Some(label)=quota_badge_text(&allowances){
        let trigger=flat_dropdown("study-quota-observed","clock",&label,allowances.iter().map(QuotaBadge::label).collect::<Vec<_>>().join("\n"),true,compact,cx);
        let details_id=SharedString::from(format!("{session}-quota-details"));
        gpui_component::popover::Popover::new(SharedString::from(format!("{session}-quota"))).trigger(trigger)
            .anchor(gpui::Corner::BottomRight).appearance(true).overlay_closable(true)
            .content(move|_,_,_|div().id(details_id.clone()).w(px(320.)).max_h(px(320.)).overflow_y_scroll().flex().flex_col().gap_1()
                .children(details.iter().map(|line|div().text_xs().child(line.clone())))).into_any_element()
    }else{neutral_value("study-quota-neutral","clock","agent.live.quota","—%",compact,cx).into_any_element()};
    let balance=balance.as_ref().map(|badge|readonly_current("study-balance-observed","document",badge.label(),&badge.value(true),compact,palette))
        .unwrap_or_else(||neutral_value("study-balance-neutral","document","agent.live.balance","—",compact,cx));
    let tps=view.average_wall_tps.map(|value|{
        let tip=format!("{}: {value:.2} TPS",i18n::text("agent.metrics.latest-turn-tps"));
        div().id("study-tps-observed").min_w_0().h(px(COMPOSER_CONTROL_SIZE)).flex().items_center().px_1().text_xs().text_color(rgb(palette.muted))
            .tooltip(move|w,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(w,cx)).child(format!("{value:.2} TPS")).into_any_element()
    }).unwrap_or_else(||composer_unknown_tps(cx).into_any_element());
    canonical_composer_toolbar()
        .child(div().id(SharedString::from(format!("study-composer-choices-{scope}"))).flex_1().min_w_0().flex().items_center().gap_1().overflow_x_scroll()
            .child(agent).child(model_control).child(effort_control))
        .child(tps).child(div().flex().items_center().gap_1().flex_shrink_0().child(allowance).child(balance))
        .child(display.render_scoped("study-composer-context-ring",session,view.cache_warning,cx))
}
/// Narrow uses only icons; wide uses only compact localized text. The
/// sidebar and shell dimensions are subtracted before the composer width cap.
pub(super) fn composer_is_compact(viewport:f32,embedded:bool,floating:bool,sidebar_collapsed:bool)->bool{
    let sidebar=if sidebar_collapsed{0.}else if floating{142.}else{228.};
    (viewport-if embedded{64.}else{0.}-sidebar-48.).min(super::CHAT_COLUMN_WIDTH)<600.
}
pub(super) fn composer_action(id:impl Into<gpui::ElementId>,icon:&'static str,label:i18n::ActionText,enabled:bool,compact:bool)->gpui::Stateful<Div>{
    action_with_palette(id,icon,label,enabled,compact,ComposerPalette::for_dark(false))
}
pub(super) fn composer_action_themed(id:impl Into<gpui::ElementId>,icon:&'static str,label:i18n::ActionText,enabled:bool,compact:bool,cx:&App)->gpui::Stateful<Div>{
    action_with_palette(id,icon,label,enabled,compact,composer_palette(cx))
}
fn action_with_palette(id:impl Into<gpui::ElementId>,icon:&'static str,label:i18n::ActionText,enabled:bool,compact:bool,palette:ComposerPalette)->gpui::Stateful<Div>{
    let tip=label.full;
    let control=div().id(id).h(px(COMPOSER_CONTROL_SIZE)).min_w(px(COMPOSER_CONTROL_SIZE)).flex_shrink_0().px_2().flex().items_center().justify_center().rounded(px(6.))

        .text_xs().text_color(rgb(if enabled{palette.ink}else{palette.muted}))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .children(compact.then(||ds::icon(icon,if enabled{palette.ink}else{palette.muted},17.)))
        .children((!compact).then_some(label.label));
    if enabled{control.cursor_pointer().tab_index(0).hover(move|s|s.bg(rgb(palette.hover))).active(move|s|s.bg(rgb(palette.active))).focus(move|s|s.bg(rgb(palette.hover)))}else{control}
}
pub(super) fn composer_profile(name:&str,local:&str,status:Option<&SessionStatus>,disconnect:bool,compact:bool,cx:&mut Context<AgentWindow>)->gpui::AnyElement{
    let has_model=status.and_then(|s|s.negotiated.as_ref()).is_some_and(|n|n.options.iter().any(|o|composer_primary(o)==Some(0)));
    let tip=if has_model{approval_visible(name)}else{model_hover(status,name)};
    if !disconnect{return readonly_current("live-acp-profile","agent",tip,name,compact,composer_palette(cx)).into_any_element();}
    // If the provider does not report a model selector, this existing Agent
    // configuration selection retains the same actual flat capacity choices.
    // No additional selector, unknown config or nested menu is introduced.
    let editable=status.is_some_and(|s|s.phase==SessionPhase::Ready&&s.active_turn.is_none()&&!s.config_pending&&!s.quota_pending);
    let choices=if !has_model&&editable{status.and_then(|s|s.negotiated.as_ref()).map(|n|capacity_groups(&n.options)).unwrap_or_default()}else{vec![]};
    let epoch=status.map(|s|s.session_epoch.clone());let revision=status.map(|s|s.config_revision);
    let local=local.to_owned();let weak=cx.weak_entity();
    flat_dropdown("live-acp-profile","agent",&preview(name,16),tip,true,compact,cx)
        .dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|menu,_,_|{
            let menu=match (&epoch,revision){
                (Some(epoch),Some(revision))=>append_capacity_choices(menu,&choices,&local,epoch,revision,&weak),
                _=>menu,
            };
            let weak=weak.clone();let local=local.clone();let epoch=epoch.clone();
            menu.item(PopupMenuItem::new(i18n::text("agent.disconnect")).on_click(move|_,_,cx|{
                let _=weak.update(cx,|agent,cx|{
                    if agent.active!=local||agent.manager.status(&local).map(|s|s.session_epoch)!=epoch{return;}
                    let result=agent.disconnect();agent.report(result,cx);
                });
            }))
        }).into_any_element()
}
fn context_ratio(used:Option<u64>,size:Option<u64>)->Option<f32>{
    match (used,size){(Some(used),Some(size)) if size>0=>Some((used as f64/size as f64).clamp(0.,1.) as f32),_=>None}
}
fn compact_number(value:u64)->String{
    litshop_plugins::agent_telemetry::format_token_count(value)
}
/// A quota badge is one actual meter value. Its units and optional window
/// are supplied by the provider, never inferred from token consumption.
#[derive(Clone,Debug,PartialEq)]
enum ReportedQuotaMetric{
    UsedPercent(f64),
    Remaining{amount:f64,unit:String},
    Used{amount:f64,unit:String},
}
#[derive(Clone,Debug,PartialEq)]
struct QuotaBadge{pool:String,meter:String,window:Option<String>,metric:ReportedQuotaMetric}
fn reported_amount(amount:f64,unit:&str,compact:bool)->String{
    let symbol=if unit.eq_ignore_ascii_case("CNY"){Some("￥")}else if unit.eq_ignore_ascii_case("USD"){Some("$")}else{None};
    if let Some(symbol)=symbol{
        let sign=if amount.is_sign_negative()&&amount!=0.0{"-"}else{""};
        return format!("{sign}{symbol}{:.2}",amount.abs());
    }
    let label=if compact{preview(unit,8)}else{approval_visible(unit)};
    format!("{amount:.2} {label}")
}
impl QuotaBadge{
    fn value(&self,compact:bool)->String{
        match &self.metric{
            ReportedQuotaMetric::UsedPercent(p)=>format!("{p:.0}%"),
            ReportedQuotaMetric::Remaining{amount,unit}|ReportedQuotaMetric::Used{amount,unit}=>reported_amount(*amount,unit,compact),
        }
    }
    fn label(&self)->String{
        let mut value=format!("{} · {}",approval_visible(&self.pool),approval_visible(&self.meter));
        if let Some(window)=self.window.as_deref(){value.push_str(" · ");value.push_str(&approval_visible(window));}
        format!("{value} · {}",self.value(false))
    }
}
fn meter_badge(pool:&litshop_plugins::agent_telemetry::QuotaPool,meter:&litshop_plugins::agent_telemetry::QuotaMeter,metric:ReportedQuotaMetric)->QuotaBadge{
    QuotaBadge{pool:pool.label.clone().unwrap_or_else(||pool.pool_id.clone()),meter:meter.label.clone().unwrap_or_else(||meter.meter_id.clone()),
        window:meter.window.clone(),metric}
}
fn reported_percentages(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Vec<QuotaBadge>{
    let Some(quota)=quota else{return vec![]};
    quota.pools.iter().flat_map(|pool|pool.meters.iter().filter_map(move|meter|
        meter.used_percent.filter(|v|v.is_finite()&&*v>=0.).map(|p|meter_badge(pool,meter,ReportedQuotaMetric::UsedPercent(p))))).collect()
}
/// Explicitly named units, not inferred from a meter ID, distinguish money
/// or credits from remaining requests/tokens. Other actual remaining units
/// may still be displayed as such, not represented as a currency.
fn balance_unit(unit:&str)->bool{
    matches!(unit,"credits"|"credit"|"USD"|"EUR"|"CNY"|"GBP"|"JPY"|"CAD"|"AUD"|"NZD"|"CHF"|"HKD"|"SGD"|"INR"|"KRW")
}
fn reported_balance(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Option<QuotaBadge>{
    let mut other=None;
    for pool in &quota?.pools{
        for meter in &pool.meters{
            if let Some((amount,unit))=meter.remaining.filter(|v|v.is_finite()).zip(meter.unit.as_ref().filter(|u|!u.is_empty())){
                let badge=meter_badge(pool,meter,ReportedQuotaMetric::Remaining{amount,unit:unit.clone()});
                if balance_unit(unit){return Some(badge)}
                if other.is_none(){other=Some(badge);}
            }
        }
    }
    other
}
fn primary_quota_badge(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Option<QuotaBadge>{
    // Percent quota and remaining balance are selected independently of
    // provider meter order. A balance-first response must not mask a later
    // rate window, nor manufacture a percentage from used/limit.
    if let Some(badge)=reported_percentages(quota).into_iter().next(){return Some(badge)}
    if let Some(badge)=reported_balance(quota){return Some(badge)}
    for pool in &quota?.pools{
        for meter in &pool.meters{
            if let Some((amount,unit))=meter.used.filter(|v|v.is_finite()&&*v>=0.).zip(meter.unit.as_ref().filter(|u|!u.is_empty())){
                return Some(meter_badge(pool,meter,ReportedQuotaMetric::Used{amount,unit:unit.clone()}))
            }
        }
    }
    None
}
fn short_quota_window(window:&str)->String{
    // Only losslessly abbreviate a reported, simple ISO duration. Compound
    // periods remain provider text (full exact value in the quota details).
    for (prefix,suffix,label) in [("PT","H","h"),("PT","M","m"),("PT","S","s"),("P","D","d"),("P","W","w")]{
        if let Some(number)=window.strip_prefix(prefix).and_then(|v|v.strip_suffix(suffix)).filter(|v|!v.is_empty()&&v.bytes().all(|b|b.is_ascii_digit())){
            return preview(&format!("{number}{label}"),8);
        }
    }
    preview(window,8)
}
fn quota_badges(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Vec<QuotaBadge>{
    // At most two visible rate windows, plus one balance, keep the
    // composer compact. All reported windows remain in quota_lines().
    let mut badges=reported_percentages(quota).into_iter().take(2).collect::<Vec<_>>();
    if let Some(balance)=reported_balance(quota){badges.push(balance);}
    if badges.is_empty(){badges.extend(primary_quota_badge(quota));}
    badges
}
fn quota_badge_text(badges:&[QuotaBadge])->Option<String>{
    if badges.is_empty(){return None}
    let multiple=badges.iter().filter(|b|matches!(b.metric,ReportedQuotaMetric::UsedPercent(_))).count()>1;
    Some(badges.iter().map(|b|{
        if matches!(b.metric,ReportedQuotaMetric::UsedPercent(_)){
            if let Some(window)=b.window.as_deref(){return format!("{} {}",short_quota_window(window),b.value(true));}
            if multiple{return format!("{} {}",preview(&b.meter,8),b.value(true));}
        }
        b.value(true)
    }).collect::<Vec<_>>().join(" · "))
}
#[derive(Clone,Default)]
struct UsageDisplay{
    context_used:Option<u64>,context_size:Option<u64>,
    legacy_reported:bool,
    cost:Option<String>,details:Vec<String>,
    breakdown:Vec<(&'static str,u64)>,
}
impl UsageDisplay{
    fn context_summary(&self)->Option<String>{
        let (used,size)=self.context_used.zip(self.context_size)?;
        Some(format!("{} / {}",compact_number(used),compact_number(size)))
    }
    fn has_details(&self)->bool{!self.breakdown.is_empty()||!self.details.is_empty()}
    fn tooltip(&self)->String{
        format!("{}: {}",i18n::text("agent.live.context"),self.context_summary().unwrap_or_else(||"— / —".into()))
    }
    fn render(&self,status:Option<&SessionStatus>,local:&str,cx:&mut Context<AgentWindow>)->impl IntoElement+use<>{
        let warning=status.is_some_and(|s|s.cache_reuse_warning_revision.is_some());
        let session=status.map(|s|format!("{}-{}-{}",s.local_id,s.session_epoch,s.config_revision)).unwrap_or_else(||format!("draft-{local}"));
        self.render_scoped("live-acp-usage",session,warning,cx)
    }
    fn render_scoped(&self,trigger_id:&'static str,session:String,warning:bool,cx:&App)->impl IntoElement+use<>{
        let ratio=context_ratio(self.context_used,self.context_size);
        let detail=self.clone();let palette=composer_palette(cx);
        let mut tip=self.tooltip();
        if warning{tip.push('\n');tip.push_str(i18n::text("agent.live.cache-reuse-warning-label"));}
        let trigger=Button::new(trigger_id).small().custom(flat_variant(cx)).rounded(px(COMPOSER_CONTROL_SIZE/2.))
            .size(px(COMPOSER_CONTROL_SIZE)).px_0().tooltip(tip).child(context_ring_badged(ratio,22.,warning,palette));
        // Context usage only. Configuration belongs to the existing model
        // or Agent configuration selection, never this read-only ring.
        gpui_component::popover::Popover::new(SharedString::from(format!("live-acp-context-{session}")))
            .anchor(gpui::Corner::BottomRight).trigger(trigger).appearance(true).overlay_closable(true)
            .content(move|_,_,_|context_detail(&detail,palette,warning))
    }

}
/// This is an explicitly unreported future/current research context, not
/// AgentWindow's ordinary SessionManager. All four category rows stay —.
pub(super) fn study_composer_unknown_context(scope:&'static str,cx:&App)->impl IntoElement+use<>{
    UsageDisplay::default().render_scoped("study-composer-context-ring",format!("study-{scope}"),false,cx)
}
/// A neutral full circle when capacity is unknown. A reported zero is an
/// empty track; a reported usage above capacity is visually full but its
/// exact numeric overrun remains visible in the details.
fn context_ring(ratio:Option<f32>,size:f32,palette:ComposerPalette)->impl IntoElement{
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
        draw(window,1.,if ratio.is_none(){palette.unknown}else{palette.track});
        if let Some(r)=ratio{draw(window,r,if r>=0.9{palette.warning}else{palette.ink});}
    }).size(px(size)).flex_shrink_0()
}
/// Small read-only actual usage ring for the owner-local quick assistant.
/// Unknown usage/capacity uses the existing neutral track, not zero.
pub(super) fn quick_assistant_ring(used:Option<u64>,size:Option<u64>,cx:&App)->gpui::AnyElement{
    let ratio=context_ratio(used,size);
    let exact=used.zip(size).map(|(a,b)|format!("{} / {}",compact_number(a),compact_number(b))).unwrap_or_else(||"— / —".into());
    let tip=format!("{}: {}",i18n::text("agent.live.context"),exact);
    div().id("quick-assistant-context").flex_shrink_0().size(px(24.)).flex().items_center().justify_center()
        .child(context_ring(ratio,20.,composer_palette(cx)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)).into_any_element()
}
fn context_ring_badged(ratio:Option<f32>,size:f32,warning:bool,palette:ComposerPalette)->impl IntoElement{
    div().relative().size(px(size)).flex_shrink_0().child(context_ring(ratio,size,palette))
        .children(warning.then(||div().absolute().top(px(0.)).right(px(0.)).size(px(5.)).rounded_full().bg(rgb(palette.warning))))
}
fn unique_capacity_groups<T>(options:&[T],control:impl Fn(&T)->Option<ModelCapacityControl>)->Vec<&T>{
    // Do not guess between two independently advertised options with the
    // same meaning. The full provider configuration remains in Agent settings.
    [ModelCapacityControl::ContextWindow,ModelCapacityControl::MaxOutput].into_iter().filter_map(|kind|{
        let mut found=options.iter().filter(|o|control(o)==Some(kind));
        let first=found.next()?;
        found.next().is_none().then_some(first)
    }).collect()
}
fn capacity_groups(options:&[AgentOptionView])->Vec<AgentOptionView>{
    unique_capacity_groups(options,AgentOptionView::model_capacity_control).into_iter().cloned().collect()
}
fn displayed_context_breakdown(d:&UsageDisplay)->Vec<(&'static str,Option<u64>)>{
    ["agent.context.tools","agent.context.conversation","agent.context.system","agent.context.mcp"]
        .into_iter().map(|key|(key,d.breakdown.iter().find(|(k,_)|*k==key).map(|(_,n)|*n))).collect()
    // The actual remainder stays in the telemetry receipt; the ring
    // intentionally presents only the four requested categories.
}
fn context_detail(d:&UsageDisplay,palette:ComposerPalette,warning:bool)->Div{
    let ratio=context_ratio(d.context_used,d.context_size);
    // Always disclose unknown values as unknown; never compute categories
    // from selected tiers or copy the aggregate into missing category rows.
    div().w(px(350.)).max_h(px(400.)).flex().flex_col().gap_2()
        .child(div().flex().items_center().gap_3().child(context_ring_badged(ratio,44.,warning,palette))
            .child(div().flex().flex_col().gap_1()
                .child(div().text_sm().child(i18n::text("agent.live.context")))
                .child(div().text_lg().child(d.context_summary().unwrap_or_else(||"— / —".into())))))
        .child(div().id("live-acp-context-detail").max_h(px(330.)).overflow_y_scroll().flex().flex_col().gap_1()
            .children(displayed_context_breakdown(d).into_iter().enumerate().map(|(index,(key,value))|{
                let exact=value.map(|v|v.to_string()).unwrap_or_else(||"—".into());
                div().id(("agent-context-category",index)).flex().items_center().gap_2().px_2().py_1()
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(exact.clone()).build(window,cx))
                    .child(div().flex_1().text_sm().child(i18n::text(key)))
                    .child(div().text_sm().text_color(rgb(if value.is_some(){palette.ink}else{palette.muted})).child(value.map(compact_number).unwrap_or_else(||"—".into())))
            }))
            .children(warning.then(||div().text_xs().px_2().py_1().text_color(rgb(palette.warning)).child(i18n::text("agent.live.cache-reuse-warning-label")))))
}
fn token_line(title:&str,counts:&litshop_plugins::agent_telemetry::TokenUsage)->String{
    let rows=[
        ("agent.live.total",Some(counts.total_tokens)),("agent.live.input",counts.input_tokens),
        ("agent.live.output",counts.output_tokens),("agent.live.cache-read",counts.cached_read_tokens),
        ("agent.live.cache-write",counts.cached_write_tokens),("agent.live.thought",counts.thought_tokens),
    ];
    format!("{title}\n{}",rows.into_iter().filter_map(|(key,value)|value.map(|v|format!("{}: {}",i18n::compact(key),compact_number(v)))).collect::<Vec<_>>().join(" · "))
}
fn quota_lines(quota:Option<&litshop_plugins::agent_telemetry::AccountQuota>)->Vec<String>{
    use litshop_plugins::agent_telemetry::{QuotaPoolState,QuotaMeterStatus};
    let Some(quota)=quota else{return vec![]};
    let mut rows=vec![];
    for pool in &quota.pools{
        let mut meters=vec![];
        for m in &pool.meters{
            let mut values=vec![];
            if let Some(percent)=m.used_percent.filter(|v|v.is_finite()&&*v>=0.){
                values.push(format!("{}: {percent:.0}%",i18n::compact("agent.live.used")));
            }
            for (key,value) in [("agent.live.used",m.used),("agent.live.limit",m.limit),("agent.live.remaining",m.remaining)]{
                if let Some(value)=value.filter(|v|v.is_finite()){
                    let unit=m.unit.as_deref().filter(|u|!u.is_empty()).map(|u|format!(" {}",approval_visible(u))).unwrap_or_default();
                    values.push(format!("{}: {value:.2}{unit}",i18n::compact(key)));
                }
            }
            for (key,value) in [("agent.live.period",m.window.as_deref()),("agent.live.reset",m.resets_at.as_deref())]{
                if let Some(value)=value.filter(|v|!v.is_empty()){
                    values.push(format!("{}: {}",i18n::compact(key),approval_visible(value)));
                }
            }
            let status=match m.status{
                Some(QuotaMeterStatus::Ok)=>Some("agent.live.available"),
                Some(QuotaMeterStatus::Warning)=>Some("agent.live.warning"),
                Some(QuotaMeterStatus::Exceeded)=>Some("agent.live.exhausted"),
                _=>None,
            };
            if values.is_empty()&&status.is_none(){continue}
            let mut label=approval_visible(m.label.as_deref().unwrap_or(&m.meter_id));
            if let Some(key)=status{label.push_str(" · ");label.push_str(i18n::compact(key));}
            if !values.is_empty(){label.push('\n');label.push_str(&values.join(" · "));}
            meters.push(label);
        }
        let state=pool.state.map(|state|i18n::compact(match state{
            QuotaPoolState::Available=>"agent.live.available",
            QuotaPoolState::Exhausted=>"agent.live.exhausted",
            QuotaPoolState::Unavailable=>"agent.live.unavailable",
        }));
        if meters.is_empty()&&state.is_none(){continue}
        let mut label=approval_visible(pool.label.as_deref().unwrap_or(&pool.pool_id));
        if let Some(state)=state{label.push_str(" · ");label.push_str(state);}
        rows.push(label);
        rows.extend(meters);
    }
    rows
}
fn context_breakdown_rows(context:Option<&litshop_plugins::agent_telemetry::ContextUsage>)->Vec<(&'static str,u64)>{
    let Some(context)=context else{return vec![]};
    let Some(breakdown)=context.breakdown.as_ref() else{return vec![]};
    let mut rows=vec![
        ("agent.context.tools",breakdown.tools),
        ("agent.context.conversation",breakdown.conversation),
        ("agent.context.system",breakdown.system_prompt),
        ("agent.context.mcp",breakdown.mcp),
    ].into_iter().filter_map(|(key,value)|value.map(|n|(key,n))).collect::<Vec<_>>();
    // The negotiated breakdown carries a verified disjoint remainder, not
    // an estimate or substitute for absent categories. Avoid repeating the
    // aggregate usage if every known category is zero or there are no rows.
    if !rows.is_empty()&&breakdown.unclassified>0&&breakdown.unclassified<context.used{
        rows.push(("agent.context.unknown",breakdown.unclassified));
    }
    rows
}
fn usage_display(usage:&litshop_plugins::acp_sessions::SessionUsageSnapshot)->UsageDisplay{
    use litshop_plugins::agent_telemetry::CumulativeUsage;
    let context=usage.context.as_ref();
    let turn=usage.turn.as_ref();
    let model=usage.model_call.as_ref();
    let cost=context.and_then(|c|c.cost.as_ref()).map(|c|reported_amount(c.amount,&c.unit,false));
    let mut display=UsageDisplay{
        context_used:context.map(|c|c.used),context_size:context.map(|c|c.size),
        legacy_reported:turn.is_some_and(|t|t.source==litshop_plugins::agent_telemetry::TurnUsageSource::LegacyAcp),
        cost,details:vec![],
        breakdown:context_breakdown_rows(context),
    };
    if let Some(turn)=turn{
        display.details.push(token_line(i18n::text(if display.legacy_reported{"agent.metrics.reported-response"}else{"agent.live.turn"}),&turn.counts));
    }
    if let Some(model)=model{
        let title=model.model.as_ref().filter(|name|!name.is_empty()).map(|name|format!("{} · {}",i18n::text("agent.live.model-call"),approval_visible(name))).unwrap_or_else(||i18n::text("agent.live.model-call").into());
        display.details.push(token_line(&title,&model.counts));
    }
    if let Some(CumulativeUsage::Reported(counts))=context.map(|c|&c.cumulative){
        display.details.push(token_line(i18n::text("agent.live.cumulative"),counts));
    }
    if let Some(cost)=&display.cost{display.details.push(format!("{}: {cost}",i18n::text("agent.live.cost")));}
    display
}
fn append_turn_statistics(display:&mut UsageDisplay,stats:&litshop_plugins::turn_telemetry::TurnStatistics){
    let tokens=&stats.tokens;
    let token_rows=[
        ("agent.metrics.read",tokens.read),("agent.metrics.write",tokens.write),
        ("agent.metrics.read-cache",tokens.read_cache),("agent.metrics.write-cache",tokens.write_cache),
        ("agent.metrics.input-total",tokens.input_total),
    ];
    display.details.extend(token_rows.into_iter().filter_map(|(key,value)|value.map(|v|format!("{}: {}",i18n::text(key),compact_number(v)))));
    for (key,value) in [("agent.metrics.avg-tps",stats.average_tps),("agent.metrics.max-tps",stats.max_tps),("agent.metrics.rpm",stats.rpm)]{
        if let Some(value)=value.filter(|v|v.is_finite()){display.details.push(format!("{}: {value:.2}",i18n::text(key)));}
    }
    if let Some(hit)=stats.cache_hit_percent.filter(|v|v.is_finite()){
        display.details.push(format!("{}: {hit:.2}%",i18n::text("agent.metrics.cache-hit")));
    }
    if let Some(rounds)=stats.tools.rounds{
        display.details.push(format!("{}: {}",i18n::text("agent.metrics.rounds"),rounds));
    }
    // Locally observed counts have a zero default even when the provider has
    // not supplied any observation. Do not advertise those as provider usage.
    if stats.observed_model_calls>0{
        display.details.push(format!("{}: {}",i18n::text("agent.metrics.model-calls"),stats.observed_model_calls));
    }
    for (key,counts) in [("agent.metrics.provider-tools",&stats.tools.provider),("agent.metrics.native-tools",&stats.tools.native)]{
        if [counts.started,counts.completed,counts.failed,counts.denied,counts.unresolved].iter().any(|v|*v>0){
            display.details.push(format!("{}: {} / {} / {} / {} / {}",i18n::text(key),counts.started,counts.completed,counts.failed,counts.denied,counts.unresolved));
        }
    }
}
/// Compact footer summary; the total is an exact locally known count of
/// admitted conversation rounds, not a sum of one turn's tool invocations.
/// TPS is measured for the current/latest single turn, never a lifetime mean.
fn turn_summary(total:Option<u64>,tools:Option<u64>,turn_tps:Option<f64>,running:bool)->Option<(String,String)>{
    let mut values=vec![];
    let mut tips=vec![];
    if let Some(total)=total.filter(|n|*n>0){
        values.push(format!("{} {total}",i18n::compact("agent.metrics.started-turns")));
        tips.push(format!("{}: {total}",i18n::text("agent.metrics.started-turns")));
    }
    if let Some(tools)=tools.filter(|n|*n>0){
        values.push(format!("{} {tools}",i18n::compact("agent.metrics.cumulative-tools")));
        tips.push(format!("{}: {tools}",i18n::text("agent.metrics.cumulative-tools")));
    }
    if let Some(tps)=turn_tps.filter(|n|n.is_finite()&&*n>=0.){
        values.push(format!("{} {tps:.2} TPS",i18n::compact("agent.metrics.speed-label")));
        tips.push(format!("{}: {tps:.2} TPS",i18n::text(if running{"agent.metrics.current-turn-tps"}else{"agent.metrics.latest-turn-tps"})));
    }
    (!values.is_empty()).then(||(values.join(" · "),tips.join("\n")))
}
pub(super) fn composer_turn_summary(status:&SessionStatus,compact:bool,cx:&App)->Option<gpui::Stateful<Div>>{
    let tps=status.turn_statistics.as_ref().and_then(|s|s.average_tps);
    let (label,tip)=turn_summary(status.started_turn_count,status.cumulative_tool_calls,tps,status.active_turn.is_some())?;
    let palette=composer_palette(cx);
    Some(div().id("agent-composer-turn-summary").min_w_0().max_w(px(if compact{205.}else{290.}))
        .when(!compact,|el|el.flex_shrink_0())
        .h(px(COMPOSER_CONTROL_SIZE)).flex().items_center().justify_center().px_1()
        .text_xs().text_color(rgb(palette.muted))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(div().min_w_0().truncate().child(label)))
}
#[cfg(test)]
fn has_current_usage(usage:&litshop_plugins::acp_sessions::SessionUsageSnapshot)->bool{
    // Context and model-call counters are cleared by the actor on a
    // model/config selection change. Historical last-turn counts alone
    // are not a current-model context meter.
    usage.context.is_some()||usage.model_call.is_some()
}
impl AgentWindow{
    pub(super) fn report_live_action(&mut self,id:&str,result:Result<()>,cx:&mut Context<Self>){
        if let Some(c)=self.conversations.get_mut(id){
            c.live_notice_until=result.is_err().then(||Instant::now()+Duration::from_secs(6));
        }
        cx.notify();
    }
    pub(super) fn render_live_session_usage(&self,status:Option<&SessionStatus>,cx:&mut Context<Self>)->Div{
        let display=status.map(|s|usage_display(&s.usage)).unwrap_or_default();
        div().flex().items_center().gap_1().flex_shrink_0()
            .child(display.render(status,&self.active,cx))
    }
    pub(super) fn render_live_quota_badge(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Option<Div>{
        let quota=(!status.quota_pending).then(||status.usage.account_quota.as_ref()).flatten();
        let badges=quota_badges(quota);
        let visible_badge=quota_badge_text(&badges);
        if visible_badge.is_none()&&!status.supports_account_quota{return None;}
        let tip=if status.quota_pending{i18n::text("agent.live.updating").to_owned()}
            else if badges.is_empty(){i18n::text("agent.live.refresh-quota").into()}
            else{badges.iter().map(QuotaBadge::label).collect::<Vec<_>>().join("\n")};
        let supported=status.supports_account_quota;
        let enabled=supported&&status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let session=status.local_id.clone();let epoch=status.session_epoch.clone();let revision=status.config_revision;
        let weak=cx.weak_entity();
        let details=if status.quota_pending{vec![i18n::text("agent.live.updating").into()]}else{quota_lines(quota)};
        // Wide displays actual percentages/balance. Narrow shows one icon;
        // no invented account quota or balance derived from session spend.
        let trigger=flat_dropdown("live-acp-quota","clock",visible_badge.as_deref().unwrap_or(""),tip,true,compact||visible_badge.is_none(),cx);
        Some(div().flex().items_center().flex_shrink_0()
            .child(gpui_component::popover::Popover::new(SharedString::from(format!("live-acp-quota-{session}-{epoch}-{revision}")))
                .anchor(gpui::Corner::BottomRight).trigger(trigger).appearance(true).overlay_closable(true)
                .content(move|_,_,_|{
                    let weak=weak.clone();let id=session.clone();let epoch=epoch.clone();
                    div().w(px(340.)).max_h(px(350.)).flex().flex_col().gap_2()
                        .child(div().flex().items_center().justify_between()
                            .child(heading(i18n::text("agent.live.quota")))
                            .children(supported.then(||composer_action("live-acp-quota-refresh","refresh",i18n::action("agent.live.refresh-quota"),enabled,false)
                                .when(enabled,|el|el.on_click(move|_,_,cx|{
                                    let _=weak.update(cx,|agent,cx|{
                                        if agent.active!=id||agent.manager.status(&id).is_none_or(|s|s.session_epoch!=epoch||s.config_revision!=revision){return;}
                                        let result=agent.manager.refresh_account_quota(&id);
                                        agent.report_live_action(&id,result,cx);
                                    });
                                })))))
                        .children((!details.is_empty()).then(||div().id("live-acp-usage-detail").max_h(px(285.)).overflow_y_scroll().flex().flex_col()
                            .children(details.iter().cloned().map(|row|div().text_sm().px_2().py_2().border_b_1().border_color(rgb(ds::LINE)).child(row)))))
                })))
    }
    /// Existing settings entry for archived conversation headers; the
    /// composer never adds a duplicate gear or options menu. Agent settings
    /// remains reachable from the Workbench Tools menu for live/default config.
    pub(super) fn render_conversation_settings(&self,_status:Option<&SessionStatus>,cx:&mut Context<Self>)->gpui::AnyElement{
        composer_action_themed("agent-config-open","settings",i18n::action("agent.config"),true,true,cx).on_click(cx.listener(|this,_,window,cx|{
            let result=this.open_settings(window,cx);this.report(result,cx);
        })).into_any_element()
    }
    pub(super) fn render_live_session_controls(&self,status:&SessionStatus,compact:bool,cx:&mut Context<Self>)->Div{
        let Some(negotiated)=status.negotiated.as_ref()else{return div()};
        let enabled=status.phase==SessionPhase::Ready&&status.active_turn.is_none()&&!status.config_pending&&!status.quota_pending;
        let mut primary=negotiated.options.iter().enumerate().filter_map(|(i,o)|composer_primary(o).map(|kind|(kind,i,o))).collect::<Vec<_>>();
        // Prefer an explicit category over the supported categoryless alias;
        // keep exactly one actual model and one actual thinking selector.
        primary.sort_by_key(|(kind,_,o)|(*kind,o.category.is_none()));
        primary.dedup_by_key(|(kind,_,_)|*kind);
        let has_model=primary.iter().any(|(kind,_,_)|*kind==0);
        let has_effort=primary.iter().any(|(kind,_,_)|*kind==1);
        let weak=cx.weak_entity();
        div().flex().min_w_0().items_center().gap_1()
            .children((!has_model).then(||negotiated.current_model.as_ref().map(|v|readonly_current("live-acp-readonly-model","agent",model_hover(Some(status),v),v,compact,composer_palette(cx)))).flatten())
            .children((!has_model&&negotiated.current_model.is_none()).then(||composer_unknown_model(compact,cx)))
            .children(primary.into_iter().map(|(kind,i,o)|direct_control(o,i,kind,status,enabled,compact,weak.clone(),cx)))
            .children((!has_effort).then(||composer_unknown_effort(compact,cx)))
    }

}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn canonical_composer_native_measure_and_neutral_context(){
        assert_eq!((super::super::CHAT_COLUMN_WIDTH,super::super::COMPOSER_MIN_ROWS,super::super::COMPOSER_MAX_ROWS),(780.,3,6));
        assert_eq!((COMPOSER_FRAME_RADIUS,COMPOSER_INPUT_RADIUS,COMPOSER_AUTHORITY_HEIGHT),(17.,14.,28.));
        assert!(COMPOSER_CONTROL_SIZE>=32.);
        let unknown=UsageDisplay::default();assert_eq!(unknown.context_summary(),None);
        assert!(displayed_context_breakdown(&unknown).iter().all(|(_,v)|v.is_none()));
    }
    #[test]
    fn capacity_only_peer_uses_existing_model_config_not_extra_primary_selector(){
        assert_eq!(composer_primary_kind(Some("context_window"),"contextWindow"),None);
        assert_eq!(composer_primary_kind(Some("max_output_tokens"),"maxOutputTokens"),None);
        assert_eq!(composer_primary_kind(None,"contextWindow"),None);
        assert_eq!(composer_primary_kind(Some("model_config"),"context"),None);
        assert_eq!(composer_primary_kind(Some("model"),"model"),Some(0));
        assert_eq!(composer_primary_kind(Some("thought_level"),"effort"),Some(1));
        assert_eq!(composer_primary_kind(None,"modelId"),Some(0));
        assert_eq!(composer_primary_kind(None,"reasoningEffort"),Some(1));
        assert_eq!(composer_primary_kind(None,"speed"),None);
        assert_eq!(composer_primary_kind(Some("mode"),"model"),None);
    }
    #[test]
    fn model_config_keeps_two_flat_unambiguous_provider_groups(){
        use ModelCapacityControl::{ContextWindow,MaxOutput};
        let actual=[("output",Some(MaxOutput)),("speed",None),("context",Some(ContextWindow)),("model",None)];
        assert_eq!(unique_capacity_groups(&actual,|o|o.1).into_iter().map(|o|o.0).collect::<Vec<_>>(),vec!["context","output"]);
        let ambiguous=[("context",Some(ContextWindow)),("other-context",Some(ContextWindow)),("output",Some(MaxOutput))];
        assert_eq!(unique_capacity_groups(&ambiguous,|o|o.1).into_iter().map(|o|o.0).collect::<Vec<_>>(),vec!["output"]);
        assert!(unique_capacity_groups(&[("model",None)],|o|o.1).is_empty());
    }
    #[test]
    fn model_hover_unknown_capacity_and_capabilities_are_not_inferred(){
        let hover=model_hover(None,"Fixture");
        assert!(hover.contains(&format!("{}: —",i18n::text("agent.live.context-window-choice"))));
        assert!(hover.contains(&format!("{}: —",i18n::text("agent.live.max-output-choice"))));
        assert!(hover.contains(&format!("{}: —",i18n::text("agent.live.input-capabilities"))));
        assert!(!hover.contains("ACP"));
    }
    #[test]
    fn unknown_context_rows_remain_unknown_and_zero_remains_observed(){
        let mut d=UsageDisplay::default();
        let rows=displayed_context_breakdown(&d);
        assert_eq!(rows.len(),4);assert!(rows.iter().all(|(_,n)|n.is_none()));
        assert!(d.tooltip().contains("— / —"));
        d.breakdown=vec![("agent.context.tools",0),("agent.context.mcp",2),("agent.context.unknown",5)];
        assert_eq!(displayed_context_breakdown(&d),vec![
            ("agent.context.tools",Some(0)),("agent.context.conversation",None),
            ("agent.context.system",None),("agent.context.mcp",Some(2))]);
    }
    #[test]
    fn selected_session_uses_only_its_current_reported_usage(){
        use litshop_plugins::agent_telemetry::{ContextUsage,CumulativeUsage,AccountQuota};
        use litshop_plugins::acp_sessions::SessionUsageSnapshot;
        let a=SessionUsageSnapshot{context:Some(ContextUsage{used:53_000,size:200_000,breakdown:None,cost:None,cumulative:CumulativeUsage::Unchanged}),model_call:None,turn:None,account_quota:None};
        let b=SessionUsageSnapshot::default();
        assert!(has_current_usage(&a));let shown=usage_display(&a);assert_eq!(shown.context_used,Some(53_000));assert_eq!(shown.context_size,Some(200_000));
        assert_eq!(shown.context_summary().as_deref(),Some("53.00k / 200.00k"));assert!(!shown.has_details());
        assert!(!shown.tooltip().contains(i18n::text("agent.live.unreported")));
        assert!(!has_current_usage(&b));assert!(primary_quota_badge(a.account_quota.as_ref()).is_none());
        let after_change=SessionUsageSnapshot{account_quota:Some(AccountQuota{pools:vec![]}),..Default::default()};
        assert!(!has_current_usage(&after_change));assert!(primary_quota_badge(after_change.account_quota.as_ref()).is_none());
    }
    #[test]
    fn context_meter_only_for_actual_nonzero_capacity(){
        assert_eq!(context_ratio(Some(50),Some(100)),Some(0.5));
        assert_eq!(context_ratio(Some(120),Some(100)),Some(1.));
        assert_eq!(context_ratio(Some(0),Some(100)),Some(0.));
        assert_eq!(context_ratio(Some(1),Some(0)),None);
        assert_eq!(context_ratio(Some(1),None),None);
        assert_eq!(context_ratio(None,Some(100)),None);
        assert_eq!(compact_number(1000),"1.00k");
        let empty=UsageDisplay::default();
        assert!(empty.tooltip().contains("— / —"));
        assert!(!empty.has_details());assert!(empty.context_summary().is_none());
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
        assert_eq!((rendered.context_used,rendered.context_size),(Some(12),Some(80)));
        assert!(rendered.details.iter().any(|row|row.contains("0.02k")));assert!(rendered.details.iter().any(|row|row.contains("0.04k")));
        assert!(rendered.details.iter().all(|row|!row.contains(i18n::text("agent.live.unreported"))));
        assert_eq!(rendered.cost.as_deref(),Some("$0.25"));
        assert!(rendered.legacy_reported);
        assert!(rendered.details.iter().any(|s|s.starts_with(i18n::text("agent.metrics.reported-response"))));
        assert!(rendered.breakdown.is_empty());
        let mut breakdown=usage.clone();
        breakdown.context.as_mut().unwrap().breakdown=Some(litshop_plugins::agent_telemetry::ContextBreakdown{tools:Some(0),conversation:Some(5),system_prompt:Some(2),mcp:None,unclassified:5});
        assert_eq!(usage_display(&breakdown).breakdown,vec![("agent.context.tools",0),("agent.context.conversation",5),("agent.context.system",2),("agent.context.unknown",5)]);
        assert!(!rendered.details.iter().any(|s|s.starts_with(i18n::text("agent.live.quota"))));
        assert!(rendered.details.iter().any(|s|s.contains("0.20k")));
        assert_eq!(compact_number(600),"0.60k");
    }
    #[test]
    fn sparse_context_keeps_explicit_zero_and_never_repeats_aggregate(){
        use litshop_plugins::agent_telemetry::{ContextBreakdown,ContextUsage,CumulativeUsage,ModelCallUsage,TokenUsage};
        use litshop_plugins::acp_sessions::SessionUsageSnapshot;
        let mut context=ContextUsage{used:53_000,size:200_000,breakdown:Some(ContextBreakdown{
            tools:None,conversation:None,system_prompt:None,mcp:None,unclassified:53_000,
        }),cost:None,cumulative:CumulativeUsage::Clear};
        assert!(context_breakdown_rows(Some(&context)).is_empty());
        context.breakdown.as_mut().unwrap().tools=Some(0);
        assert_eq!(context_breakdown_rows(Some(&context)),vec![("agent.context.tools",0)]);
        context.breakdown.as_mut().unwrap().mcp=Some(200);
        context.breakdown.as_mut().unwrap().unclassified=52_800;
        assert_eq!(context_breakdown_rows(Some(&context)),vec![("agent.context.tools",0),("agent.context.mcp",200),("agent.context.unknown",52_800)]);
        let model_only=SessionUsageSnapshot{model_call:Some(ModelCallUsage{model:None,counts:TokenUsage{
            total_tokens:0,input_tokens:Some(0),output_tokens:None,cached_read_tokens:None,cached_write_tokens:None,thought_tokens:None,
        }}),..Default::default()};
        let shown=usage_display(&model_only);
        assert!(shown.context_summary().is_none());assert_eq!(shown.details.len(),1);assert!(shown.has_details());
        assert!(shown.details[0].contains(&format!("{}: 0",i18n::compact("agent.live.input"))));
        assert!(!shown.details[0].contains(i18n::compact("agent.live.output")));
        assert!(!shown.details[0].contains(i18n::text("agent.live.unreported")));
    }
    #[test]
    fn absent_statistics_and_quota_have_no_render_rows(){
        use litshop_plugins::agent_telemetry::{CanonicalTokens,AccountQuota,QuotaPool,QuotaMeter,QuotaMeterStatus};
        use litshop_plugins::turn_telemetry::{TurnStatistics,TokenBasis,ToolObservation};
        let mut stats=TurnStatistics{tokens:CanonicalTokens::default(),token_basis:TokenBasis::Unreported,
            observed_model_calls:0,tools:ToolObservation::default(),elapsed_ms:12,
            average_tps:None,max_tps:None,rpm:None,cache_hit_percent:None};
        let mut shown=UsageDisplay::default();
        append_turn_statistics(&mut shown,&stats);assert!(!shown.has_details());
        stats.tokens.read_cache=Some(0);stats.average_tps=Some(0.);stats.tools.rounds=Some(0);
        append_turn_statistics(&mut shown,&stats);assert_eq!(shown.details.len(),3);
        assert!(shown.details.iter().all(|row|!row.contains(i18n::text("agent.live.unreported"))));
        assert!(quota_lines(None).is_empty());
        let mut quota=AccountQuota{pools:vec![QuotaPool{pool_id:"partial".into(),label:None,state:None,meters:vec![
            QuotaMeter{meter_id:"meter".into(),label:None,used_percent:None,used:None,limit:None,remaining:None,
                unit:None,window:None,resets_at:None,status:Some(QuotaMeterStatus::Unknown)}
        ]}]};
        assert!(quota_lines(Some(&quota)).is_empty());
        quota.pools[0].meters[0].used_percent=Some(0.);
        let rows=quota_lines(Some(&quota));
        assert_eq!(rows.len(),2);assert!(rows[1].contains("0%"));
        assert!(!rows[1].contains(i18n::text("agent.live.unreported")));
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
    fn quota_window_and_balance_are_independent_of_report_order(){
        use litshop_plugins::agent_telemetry::parse_account_quota;
        let snapshot=parse_account_quota(&serde_json::json!({"pools":[
            {"poolId":"balance","meters":[{"meterId":"remaining","unit":"credits","remaining":12.25}]},
            {"poolId":"subscription","meters":[
                {"meterId":"primary","usedPercent":42.4,"window":"PT5H"},
                {"meterId":"secondary","usedPercent":65.6,"window":"P7D"},
                {"meterId":"third","usedPercent":20.0,"window":"P1D"},
                {"meterId":"requests","remaining":200,"unit":"requests"}
            ]}
        ]})).unwrap();
        let badges=quota_badges(Some(&snapshot));assert_eq!(badges.len(),3);
        assert_eq!(quota_badge_text(&badges).as_deref(),Some("5h 42% · 7d 66% · 12.25 credits"));
        assert_eq!(primary_quota_badge(Some(&snapshot)).unwrap().metric,ReportedQuotaMetric::UsedPercent(42.4));
        assert!(quota_lines(Some(&snapshot)).iter().any(|row|row.contains("P1D")));
        let reverse=parse_account_quota(&serde_json::json!({"pools":[
            {"poolId":"quota","meters":[{"meterId":"r","unit":"requests","remaining":60,"usedPercent":5}]},
            {"poolId":"balance","meters":[{"meterId":"b","unit":"USD","remaining":0.0}]}
        ]})).unwrap();
        assert_eq!(quota_badge_text(&quota_badges(Some(&reverse))).as_deref(),Some("5% · $0.00"));
        let only_amount=parse_account_quota(&serde_json::json!({"pools":[{"poolId":"balance","meters":[{"meterId":"b","unit":"USD","remaining":1.2}]}]})).unwrap();
        assert_eq!(quota_badge_text(&quota_badges(Some(&only_amount))).as_deref(),Some("$1.20"));
        assert_eq!(quota_badge_text(&quota_badges(None)),None);
    }
    #[test]
    fn currency_amounts_use_known_symbols_without_reinterpreting_credits(){
        assert_eq!(reported_amount(12.34,"CNY",true),"￥12.34");
        assert_eq!(reported_amount(12.3,"USD",false),"$12.30");
        assert_eq!(reported_amount(-1.5,"CNY",false),"-￥1.50");
        assert_eq!(reported_amount(0.0,"USD",true),"$0.00");
        assert_eq!(reported_amount(12.3,"credits",true),"12.30 credits");
    }
    #[test]
    fn compact_turn_summary_uses_actual_count_and_single_turn_speed(){
        let rounds=i18n::compact("agent.metrics.started-turns");
        let tools=i18n::compact("agent.metrics.cumulative-tools");
        let speed=i18n::compact("agent.metrics.speed-label");
        assert_eq!(turn_summary(Some(8),Some(12),Some(42.1234),true).unwrap().0,format!("{rounds} 8 · {tools} 12 · {speed} 42.12 TPS"));
        assert_eq!(turn_summary(Some(8),None,None,false).unwrap().0,format!("{rounds} 8"));
        assert_eq!(turn_summary(None,None,Some(0.0),false).unwrap().0,format!("{speed} 0.00 TPS"));
        assert!(turn_summary(Some(0),Some(0),None,false).is_none());
        assert!(turn_summary(None,None,Some(f64::NAN),true).is_none());
        assert!(turn_summary(Some(2),Some(3),Some(11.0),true).unwrap().1.contains(i18n::text("agent.metrics.current-turn-tps")));
        assert!(turn_summary(None,None,Some(11.0),false).unwrap().1.contains(i18n::text("agent.metrics.latest-turn-tps")));
        assert!(!turn_summary(Some(8),None,Some(5.0),true).unwrap().0.contains(tools));
    }
    #[test]
    fn provider_categories_do_not_invent_values(){
        assert_eq!(composer_primary_kind(Some("thought_level"),"effort"),Some(1));
        assert_eq!(composer_primary_kind(Some("speed"),"fast"),None);
        assert_eq!(composer_primary_kind(Some("unrecognized"),"foo"),None);
        assert_eq!(composer_primary_kind(Some("model_config"),"context"),None);
        assert_eq!(preview("abcdef",3),"abc…");
        assert!(composer_is_compact(800.,true,false,false));
        assert!(!composer_is_compact(1280.,true,false,false));
        assert!(composer_is_compact(500.,false,true,true));
        assert!(!composer_is_compact(800.,false,false,true));
    }
}
