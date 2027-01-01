//! One owner-side capability popover, separate from model and context metrics.
//! Only the exact live actor's frozen reviewed directory is projected. These
//! rows are not authorization, an extension policy editor or a tool loader.
use super::*;
use litshop_research::lazy_capabilities::{ComposerCapability,ComposerCapabilityKind as Kind,composer_subagents};

const TABS:[(Kind,&str);4]=[(Kind::Mcp,"MCP"),(Kind::Subagent,"Subagent"),(Kind::Skill,"Skills"),(Kind::Workflow,"Workflow")];
fn visible(value:&str)->String{
    let safe=approval_visible(value);
    let mut chars=safe.chars();
    let mut text=chars.by_ref().take(128).collect::<String>();
    if chars.next().is_some(){text.push('…');}
    text
}

impl AgentWindow{
    pub(super) fn composer_capabilities_button(&self,id:&'static str,read:impl Fn(&Self)->Option<Vec<ComposerCapability>>+'static,cx:&mut Context<Self>)->Div{
        let weak=cx.weak_entity();
        let selected=self.composer_capability_tab.clone();
        let palette=session_controls::composer_palette(cx);
        let trigger=Button::new(id).ghost().small().w(px(34.)).h(px(34.))
            .tooltip(i18n::text("agent.composer.capabilities")).child(ds::icon("grid",palette.ink,19.));
        div().child(gpui_component::popover::Popover::new(SharedString::from(format!("{id}-popover"))).trigger(trigger)
            .anchor(gpui::Corner::BottomLeft).appearance(false).overlay_closable(true)
            .content(move|_,window,pcx|{
                // Re-read exact owner state from the actual selected context;
                // an old overlay must not show another actor's rows.
                let (rows,guard)=weak.update(pcx,|this,_|(read(this),this.manager.result_guard())).ok().map(|(rows,guard)|(rows,Some(guard))).unwrap_or((None,None));
                let tab=selected.get();
                let available=rows.is_some();
                let rows=rows.unwrap_or_default().into_iter()
                    .filter(|row|guard.as_ref().is_some_and(|g|g.check_bytes(row.title.as_bytes()).is_ok()&&g.check_bytes(row.description.as_bytes()).is_ok()))
                    .collect::<Vec<_>>();
                let width=(f32::from(window.viewport_size().width)-32.).clamp(240.,324.);
                // Compute the same compact list height for every tab, based
                // on the largest actual group. Hover must not move the tab
                // strip out from under the pointer when a group has rows.
                let max_rows=TABS.iter().map(|(kind,_)|rows.iter().filter(|row|row.kind==*kind).count()).max().unwrap_or(0);
                let max_height=(f32::from(window.viewport_size().height)-170.).clamp(72.,180.);
                let height=((max_rows as f32*60.).max(60.)).min(max_height);
                let rows=rows.into_iter().filter(|row|row.kind==tab).collect::<Vec<_>>();
                div().w(px(width)).rounded_lg().border_1().border_color(rgb(palette.border)).bg(rgb(palette.input)).shadow_md().p_2().flex().flex_col().gap_1()
                    .child(div().flex().items_center().gap_1()
                        .children(TABS.into_iter().enumerate().map(|(index,(kind,label))|{
                            let hover=selected.clone();let click=selected.clone();
                            div().id(("composer-capabilities-tab",index)).flex_1().min_w_0().rounded_md().px_1().py_1().text_xs().text_center()
                                .text_color(rgb(if tab==kind{palette.ink}else{palette.muted}))
                                .when(tab==kind,|d|d.bg(rgb(palette.active)))
                                .hover(|d|d.bg(rgb(palette.hover))).cursor_pointer().tab_index(0)
                                .on_hover(pcx.listener(move|_,inside:&bool,_,cx|{if *inside&&hover.get()!=kind{hover.set(kind);cx.notify();}}))
                                .on_click(pcx.listener(move|_,_,_,cx|{click.set(kind);cx.notify();}))
                                .child(label)
                        })))
                    .children((!available).then(||div().text_xs().text_color(rgb(palette.muted)).px_1().py_1().child(i18n::text("agent.composer.capabilities-unavailable"))))
                    .child(div().id("composer-capabilities-rows").h(px(height)).overflow_y_scroll().flex().flex_col().gap_1()
                        .children((available&&rows.is_empty()).then(||div().px_1().py_2().text_xs().text_color(rgb(palette.muted)).child(i18n::text("agent.composer.capabilities-empty"))))
                        .children(rows.into_iter().enumerate().map(|(index,row)|{
                            div().w_full().rounded_md().px_1().py_1().flex().flex_col().gap_1()
                                .child(div().flex().items_center().gap_2()
                                    .child(ds::icon("check",palette.muted,12.))
                                    .child(div().flex_1().min_w_0().text_sm().truncate().child(visible(&row.title)))
                                    .child(div().id(("composer-capability-status",index)).text_xs().text_color(rgb(palette.muted))
                                        .tooltip(|w,cx|gpui_component::tooltip::Tooltip::new(i18n::text("agent.composer.capabilities-frozen")).build(w,cx))
                                        .child(i18n::compact(if row.loaded{"agent.composer.capabilities-loaded"}else{"agent.composer.capabilities-selected"}))))
                                .child(div().ml(px(20.)).min_w_0().text_xs().text_color(rgb(palette.muted)).child(visible(&row.description)))
                        })))
            }))
    }

    pub(super) fn render_composer_capabilities(&self,c:&Conversation,cx:&mut Context<Self>)->Div{
        let id=c.id.clone();let owner=c.owner_project.clone();let independent=c.independent;
        let epoch=self.manager.status(&id).map(|s|s.session_epoch);
        self.composer_capabilities_button("agent-composer-capabilities",move|this|{
            if this.config_open||(this.project_ui.is_open()&&!this.project_navigation_blocked())||this.active!=id{return None}
            let conversation=this.conversations.get(&id)?;
            if conversation.owner_project!=owner||conversation.independent!=independent||conversation.catalog_readonly||conversation.local_history.is_some()
                ||!conversation.chat_scope_current(this.project_ui.current_binding().as_ref()){return None}
            let status=this.manager.status(&id)?;
            if status.local_id!=id||epoch.as_ref()!=Some(&status.session_epoch)||!matches!(status.phase,SessionPhase::Ready|SessionPhase::Running){return None}
            if independent{
                let Some(children)=conversation.subagents.as_ref()else{return Some(vec![])};
                if !children.is_locally_live()||children.chat_id().to_string()!=id||!conversation.independent_lease.as_ref().is_some_and(|l|l.is_locally_live()){return None}
                return Some(composer_subagents(&children.directory()))
            }
            match (&conversation.lazy,&conversation.research_lease,&owner){
                (Some(surface),Some(lease),Some(project)) if lease.composer_scope_matches(&project.root,&project.id,project.generation,&id)=>
                    surface.composer_capabilities(uuid::Uuid::parse_str(&project.id).ok()?,uuid::Uuid::parse_str(&id).ok()?),
                (_,None,_) if conversation.research_mode==ResearchMode::None=>Some(vec![]),
                _=>None,
            }
        },cx)
    }
}
