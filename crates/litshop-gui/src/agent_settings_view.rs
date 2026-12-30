//! Native GPUI Agent profiles and capability editor. All process launches flow
//! through the existing exact review path; capability data is a live probe,
//! not a library grant or optimistic model/provider catalog.
use super::*;
use gpui::IntoElement;

fn section(title:&'static str,icon:&'static str,body:Div)->Div{
    div().flex().flex_col().min_w_0().border_1().border_color(rgb(ds::LINE)).rounded_md().bg(rgb(ds::SURFACE))
        .child(div().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE)).bg(rgb(0xF8F9FA))
            .child(ds::icon(icon,ds::MUTED,16.)).child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_sm().child(i18n::text(title))))
        .child(body)
}
fn row(title:&'static str,value:impl IntoElement,compact:bool)->Div{
    div().flex().min_w_0().gap_2().px_3().py_2().border_b_1().border_color(rgb(0xEEEEF0))
        .when(compact,|d|d.flex_col()).when(!compact,|d|d.items_center())
        .child(div().when(!compact,|d|d.w(px(126.)).flex_shrink_0()).text_sm().text_color(rgb(ds::INK)).child(i18n::text(title)))
        .child(div().flex_1().min_w_0().child(value))
}
fn input_row(title:&'static str,value:&Entity<InputState>,compact:bool)->Div{row(title,Input::new(value),compact)}
fn status_chip(key:&'static str)->Div{
    div().flex().items_center().gap_1().text_xs().rounded_md().bg(rgb(0xE9EDF3)).text_color(rgb(0x475569)).px_2().py_1().child(i18n::compact(key))
}
fn onoff(id:impl Into<ElementId>,value:bool)->gpui::Stateful<Div>{
    let a=i18n::selected(i18n::action(if value{"agent.settings.on"}else{"agent.settings.off"}),value);
    ds::action(id,if value{"check"}else{"close"},a,true).w(px(86.)).border_1().border_color(rgb(if value{0xBDD1F5}else{ds::LINE})).bg(rgb(if value{0xE3ECFC}else{0xFFFFFF}))
}
fn access_key(a:ResearchAccess)->&'static str{match a{ResearchAccess::Off=>"agent.settings.off",ResearchAccess::Read=>"agent.settings.read",ResearchAccess::ReadWrite=>"agent.settings.read-write"}}
fn transport_key(a:ResearchTransport)->&'static str{match a{ResearchTransport::Both=>"agent.settings.both",ResearchTransport::Native=>"agent.settings.native",ResearchTransport::Xml=>"agent.settings.xml"}}
fn template_key(t:ResearchTemplate)->&'static str{match t{
    ResearchTemplate::None=>"agent.settings.none",ResearchTemplate::DeepRead=>"agent.settings.deep-read",ResearchTemplate::Review=>"agent.settings.review-template",
    ResearchTemplate::Evidence=>"agent.settings.evidence",ResearchTemplate::Methods=>"agent.settings.methods",ResearchTemplate::Gaps=>"agent.settings.gaps",
    ResearchTemplate::Verify=>"agent.settings.verify",ResearchTemplate::Synthesis=>"agent.settings.synthesis",ResearchTemplate::Reproduce=>"agent.settings.reproduce"}}
const PROFILE_ROLE_OPTIONS:[AgentRoleKind;3]=[AgentRoleKind::Coordinator,AgentRoleKind::Executor,AgentRoleKind::Reviewer];
fn role_checkbox_key(role:AgentRoleKind)->&'static str{match role{
    AgentRoleKind::Coordinator=>"study.agent.coordinator",AgentRoleKind::Executor=>"study.agent.executor",AgentRoleKind::Reviewer=>"study.agent.reviewer",
}}
fn role_checkbox_checked(roles:&AgentRoles,role:AgentRoleKind)->bool{match role{
    AgentRoleKind::Coordinator=>roles.coordinator,AgentRoleKind::Executor=>roles.executor,AgentRoleKind::Reviewer=>roles.reviewer,
}}
/// Role-local checkbox uses Litshop's embedded SVG rather than the
/// component's unavailable bundled check asset. Both checked and unchecked
/// states are visible, and the entire labelled control is keyboard/clickable.
fn role_checkbox_view(index:usize,role:AgentRoleKind,checked:bool)->gpui::Stateful<Div>{
    let key=role_checkbox_key(role);let tip=i18n::action(key).full;
    div().id(("agent-profile-role",index)).tab_index(0).h(px(24.)).flex().flex_shrink_0().items_center().gap_1().rounded_sm().px_1().cursor_pointer()
        .hover(|s|s.bg(rgb(ds::HOVER))).focus(|s|s.border_1().border_color(rgb(ds::ACCENT)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(div().size(px(16.)).flex_shrink_0().rounded_sm().border_1().border_color(rgb(if checked{ds::ACCENT}else{0x9299A3})).bg(rgb(if checked{ds::ACCENT}else{ds::SURFACE}))
            .flex().items_center().justify_center().children(checked.then(||ds::icon("check",0xFFFFFF,13.))))
        .child(div().text_sm().child(i18n::compact(key)))
}
fn set_role_checkbox(roles:&mut AgentRoles,role:AgentRoleKind,value:bool){match role{
    AgentRoleKind::Coordinator=>roles.coordinator=value,AgentRoleKind::Executor=>roles.executor=value,AgentRoleKind::Reviewer=>roles.reviewer=value,
}}
fn config_label(value:&ConfigValue)->String{match value{
    ConfigValue::Select(s)=>approval_visible(s),ConfigValue::Boolean(b)=>i18n::compact(if *b{"agent.settings.on"}else{"agent.settings.off"}).into()}}
impl AgentWindow{
    fn current_probe(&self)->Option<&ProfileProbe>{
        let (id,revision)=self.form.edit.as_ref()?;
        self.profile_probes.get(id).filter(|p|p.revision==*revision)
    }
    fn probe_key(&self)->&'static str{
        match self.current_probe().map(|p|p.phase){
            Some(SessionPhase::Ready)=>"agent.settings.tested",
            Some(SessionPhase::Failed)=>"agent.test-failed",
            Some(SessionPhase::Closed)=>"agent.closed",
            _=>"agent.settings.not-tested",
        }
    }
    pub(super) fn render_config(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let is_compact=compact||self.floating;
        let search=self.profile_search.read(cx).value().trim().to_lowercase();
        let edited=self.form.edit.as_ref().map(|(id,_)|id.clone());
        let dirty=self.settings_dirty(cx);
        let title=self.form.name.read(cx).value().trim().to_owned();
        let title=if title.is_empty(){i18n::text("agent.settings.new-profile").to_owned()}else{approval_visible(&title)};
        let mut rows=self.registry.profiles.iter().enumerate().filter(|(_,p)|search.is_empty()||p.name.to_lowercase().contains(&search)).collect::<Vec<_>>();
        rows.sort_by_key(|(_,p)|self.registry.default_id.as_ref()!=Some(&p.id));
        let profile_list=div().w(px(if is_compact{142.}else{224.})).flex_shrink_0().min_h_0().flex().flex_col()
            .bg(rgb(0xF6F7F9)).border_r_1().border_color(rgb(ds::LINE)).p_2().gap_2()
            .child(div().flex().items_center().gap_1()
                .child(ds::action("agent-config-back","chevron-left",i18n::action("agent.back"),false).on_click(cx.listener(|this,_,_,cx|{
                    if this.confirm_discard_settings(cx){this.config_open=false;this.error=None;cx.notify();}
                })))
                .child(div().flex_1().min_w_0().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child("Agent"))
                .child(ds::action("agent-profile-new","add",i18n::action("agent.new"),false).on_click(cx.listener(|this,_,window,cx|{
                    let r=this.prepare_profile(None,window,cx);this.report(r,cx);
                }))))
            .child(Input::new(&self.profile_search))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.settings.local-profiles")))
            .child(div().id("agent-settings-profiles").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                .children(rows.into_iter().map(|(i,p)|{
                    let id=p.id.clone();let active=edited.as_ref()==Some(&id);let default=self.registry.default_id.as_ref()==Some(&id);
                    let tip=approval_visible(&p.name);
                    div().id(("agent-profile-select",i)).tab_index(0).min_w_0().flex().items_center().gap_2().rounded_md().p_2().cursor_pointer()
                        .when(active,|d|d.bg(rgb(0xE3ECFC))).hover(|s|s.bg(rgb(0xEDF0F5))).focus(|s|s.border_1().border_color(rgb(ds::ACCENT)))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                        .child(ds::icon("agent",if p.enabled{ds::ACCENT}else{ds::MUTED},20.))
                        .child(div().min_w_0().flex_1().flex().flex_col()
                            .child(div().truncate().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(approval_visible(&p.name)))
                            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::compact(if default{"agent.settings.default"}else if p.enabled{"agent.settings.on"}else{"agent.settings.off"}))))
                        .on_click(cx.listener(move|this,_,window,cx|{let r=this.prepare_profile(Some(id.clone()),window,cx);this.report(r,cx);}))
                }))
                .children((edited.is_none()).then(||div().flex().items_center().rounded_md().p_2().bg(rgb(0xE3ECFC))
                    .child(div().truncate().text_sm().child(i18n::compact("agent.settings.new-profile"))))))
            .child(div().flex().items_center().gap_1().child(ds::action("agent-profile-refresh","refresh",i18n::action("agent.refresh"),!is_compact)
                .on_click(cx.listener(|this,_,window,cx|{let r=this.cancel_settings(window,cx);this.report(r,cx);}))));
        let test_ready=!dirty&&edited.is_some()&&self.form.enabled;
        let has_saved=edited.is_some();
        let tabs=div().flex().flex_wrap().items_center().gap_1().min_w_0().px_2().py_1().border_b_1().border_color(rgb(ds::LINE))
            .children(SettingsPage::ALL.into_iter().enumerate().map(|(i,page)|{
                let active=page==self.settings_page;
                ds::action(("agent-config-tab",i),page.icon(),i18n::selected(i18n::action(page.key()),active),true)
                    .when(active,|d|d.bg(rgb(0xE3ECFC)).text_color(rgb(ds::ACCENT)))
                    .on_click(cx.listener(move|this,_,_,cx|{this.settings_page=page;cx.notify();}))
            }));
        let contents=match self.settings_page{
            SettingsPage::Connection=>self.render_connection(is_compact,cx),
            SettingsPage::Capabilities=>self.render_capabilities(is_compact,cx),
            SettingsPage::Tools=>self.render_tool_policy(is_compact,cx),
            SettingsPage::Prompt=>self.render_prompt_policy(is_compact,cx),
            SettingsPage::Advanced=>self.render_advanced(is_compact,cx),
            SettingsPage::Network=>self.render_agent_network(cx),
            SettingsPage::Logs=>self.render_probe_log(is_compact),
        };
        div().size_full().min_w_0().min_h_0().flex().bg(rgb(ds::SURFACE)).child(profile_list)
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col()
                .child(div().flex().flex_wrap().items_center().gap_2().min_w_0().px_4().pt_3().pb_2()
                    .child(div().size(px(40.)).rounded_lg().bg(rgb(0xE9F0FC)).flex().items_center().justify_center().flex_shrink_0().child(ds::icon("agent",ds::ACCENT,24.)))
                    .child(div().flex_1().min_w_0().flex().flex_col()
                        .child(div().truncate().text_size(px(19.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                        .child(div().flex().flex_wrap().items_center().gap_1().child(muted("ACP · stdio")).child(status_chip(self.probe_key()))))
                    .child(ds::action("agent-profile-test","plug",i18n::action("agent.test"),!is_compact)
                        .when(!test_ready,|d|d.opacity(0.45))
                        .on_click(cx.listener(|this,_,window,cx|{
                            let r=(||{anyhow::ensure!(!this.settings_dirty(cx),i18n::text("agent.settings.save-first"));
                                let id=this.form.edit.as_ref().context(i18n::text("agent.settings.unsaved"))?.0.clone();
                                anyhow::ensure!(this.form.enabled,i18n::text("agent.settings.disabled"));
                                this.test_connection(&id,window,cx)})();this.report(r,cx);
                        })))
                    .child(ds::action("agent-profile-duplicate","copy",i18n::action("agent.settings.copy"),false).on_click(cx.listener(|this,_,window,cx|{let r=this.duplicate_profile(window,cx);this.report(r,cx);})))
                    .children(has_saved.then(||ds::action("agent-profile-remove","trash",i18n::action("agent.remove"),false).on_click(cx.listener(|this,_,window,cx|{let r=this.remove_profile(window,cx);this.report(r,cx);})))))
                .child(tabs)
                .child(div().id("agent-config").flex_1().min_h_0().min_w_0().overflow_y_scroll().p_3().flex().flex_col().gap_3()
                    .children(self.registry_error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
                    .child(contents))
                .child(div().flex().flex_wrap().items_center().gap_2().px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                    .child(div().flex_1().min_w_0().child(muted(if dirty{i18n::text("agent.settings.unsaved").to_owned()}else{self.settings_notice.clone().unwrap_or_default()})))
                    .child(ds::action("agent-profile-cancel","close",i18n::action("agent.cancel"),true).on_click(cx.listener(|this,_,window,cx|{let r=this.cancel_settings(window,cx);this.report(r,cx);})))
                    .child(ds::action("agent-save-profile","check",i18n::action("agent.save"),true).bg(rgb(0xE3ECFC)).on_click(cx.listener(|this,_,_,cx|{let r=this.save_profile(cx);this.report(r,cx);}))))
            )
    }

    fn render_connection(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let args=div().flex().flex_col().min_w_0().gap_1().px_3().py_2()
            .children(self.form.args.iter().enumerate().map(|(i,field)|{
                div().flex().min_w_0().items_center().gap_1()
                    .child(div().w(px(24.)).text_xs().text_color(rgb(ds::MUTED)).child(format!("{}",i+1)))
                    .child(div().flex_1().min_w_0().child(Input::new(field)))
                    .child(ds::action(("agent-arg-remove",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                        if i<this.form.args.len(){this.form.args.remove(i);this.form.observe(cx);}cx.notify();
                    })))
            }))
            .child(div().flex().justify_end().child(ds::action("agent-arg-add","add",i18n::action("agent.settings.add-arg"),true).on_click(cx.listener(|this,_,window,cx|{
                if this.form.args.len()<128{this.form.args.push(input(window,cx,1,""));this.form.observe(cx);}cx.notify();
            }))));
        let agy_program=self.form.program.read(cx).value().to_string();
        let is_agy=self.form.managed_pin.as_ref().is_some_and(|p|p.kind==litshop_plugins::agent_catalog::AgentKind::Antigravity)
            || std::path::Path::new(&agy_program).file_stem().and_then(|v|v.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("agy")||s.eq_ignore_ascii_case("antigravity"));
        let pinned_process=self.form.args.iter().any(|f|f.read(cx).value().as_str()=="--process-per-session");
        let show_agy=is_agy || !self.form.agy.is_default() || !self.form.agy_agent.read(cx).value().trim().is_empty();
        let env=div().flex().flex_col().min_w_0().gap_1().px_3().py_2()
            .children(self.form.env_refs.iter().enumerate().map(|(i,field)|{
                div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(field)))
                    .child(status_chip("agent.settings.env-reference"))
                    .child(ds::action(("agent-env-remove",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                        if i<this.form.env_refs.len(){this.form.env_refs.remove(i);this.form.observe(cx);}cx.notify();
                    })))
            }))
            .child(div().flex().justify_end().child(ds::action("agent-env-add","add",i18n::action("agent.settings.add-env"),true).on_click(cx.listener(|this,_,window,cx|{
                if this.form.env_refs.len()<32{this.form.env_refs.push(input_hint(window,cx,1,"",i18n::text("agent.settings.env-example")));this.form.observe(cx);}cx.notify();
            }))));
        div().flex().flex_col().gap_3().min_w_0()
            .child(self.render_agent_catalog(cx))
            .child(section("agent.settings.basic","agent",div().flex().flex_col()
                .child(input_row("agent.profile-name",&self.form.name,compact))
                .child(row("agent.settings.enabled",onoff("agent-profile-enabled",self.form.enabled).on_click(cx.listener(|this,_,_,cx|{
                    this.form.enabled=!this.form.enabled;if !this.form.enabled{this.form.default_requested=false;}cx.notify();
                })),compact))
                .child(row("agent.settings.default",onoff("agent-profile-default",self.form.default_requested).on_click(cx.listener(|this,_,_,cx|{
                    if this.form.enabled{this.form.default_requested=!this.form.default_requested;}cx.notify();
                })),compact))
                .child(row("study.agent.role",div().flex().flex_wrap().items_center().gap_3()
                    .children(PROFILE_ROLE_OPTIONS.into_iter().enumerate().map(|(index,role)|{
                        role_checkbox_view(index,role,role_checkbox_checked(&self.form.roles,role))
                            .on_click(cx.listener(move|this,_,_,cx|{
                                let next=!role_checkbox_checked(&this.form.roles,role);
                                set_role_checkbox(&mut this.form.roles,role,next);cx.notify();
                            }))
                    })),compact))
                .child(row("agent.settings.protocol",div().flex().child(status_chip("agent.settings.stdio")),compact))))
            .child(section("agent.settings.launch","plug",div().flex().flex_col()
                .children(self.form.managed_pin.as_ref().map(|pin|div().flex().flex_col().gap_1().px_3().py_2()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} · {}",i18n::text("agent.catalog.managed"),approval_visible(&pin.version))))
                    .child(muted(i18n::text("agent.catalog.managed-hint")))))
                .child(row("agent.program",div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.form.program)))
                    .child(ds::action("agent-pick-program","folder",i18n::action("agent.browse"),false).on_click(cx.listener(|this,_,window,cx|{
                        let field=this.form.program.entity_id();
                        let original=this.form.program.read(cx).value().to_string();
                        let result=this.pick_agent_path(crate::file_picker::Request::file(),window,cx,move|this,path,window,cx|{
                            anyhow::ensure!(this.form.program.entity_id()==field&&this.form.program.read(cx).value().to_string()==original,"File picker selection expired; retry");
                            let value=crate::path_display::visible_text(path.to_str().context("Selected path is not valid UTF-8")?);
                            this.form.program_path=Some(path);
                            this.form.program.update(cx,|s,cx|s.set_value(value,window,cx));Ok(())
                        });
                        if let Err(error)=result{this.report(Err(error),cx);}
                    }))),compact))
                .child(row("agent.cwd",div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.form.cwd)))
                    .child(ds::action("agent-pick-cwd","folder",i18n::action("agent.browse-folder"),false).on_click(cx.listener(|this,_,window,cx|{
                        let field=this.form.cwd.entity_id();
                        let original=this.form.cwd.read(cx).value().to_string();
                        let result=this.pick_agent_path(crate::file_picker::Request::folder(),window,cx,move|this,path,window,cx|{
                            anyhow::ensure!(this.form.cwd.entity_id()==field&&this.form.cwd.read(cx).value().to_string()==original,"File picker selection expired; retry");
                            let value=crate::path_display::visible_text(path.to_str().context("Selected path is not valid UTF-8")?);
                            this.form.cwd_path=Some(path);
                            this.form.cwd.update(cx,|s,cx|s.set_value(value,window,cx));Ok(())
                        });
                        if let Err(error)=result{this.report(Err(error),cx);}
                    })))
                    .child(ds::action("agent-clear-cwd","close",i18n::action("agent.clear"),false).on_click(cx.listener(|this,_,window,cx|{
                        this.form.cwd_path=None;this.form.cwd.update(cx,|s,cx|s.set_value("",window,cx));cx.notify();
                    }))),compact))))
            .children(show_agy.then(||{
                let mut body=div().flex().flex_col().child(input_row("agent.agy.agent",&self.form.agy_agent,compact));
                for (idx,key,on) in [(0usize,"agent.agy.isolate",pinned_process||self.form.agy.isolate_sessions),
                    (1,"agent.agy.sandbox",self.form.agy.sandbox),(2,"agent.agy.telemetry",self.form.agy.disable_telemetry)]{
                    let locked=idx==0&&pinned_process;
                    let btn=Button::new(("agy-switch",idx)).small().ghost().label(i18n::compact(if on{"agent.settings.on"}else{"agent.settings.off"})).disabled(locked)
                        .on_click(cx.listener(move|this,_,_,cx|{if !locked{let a=&mut this.form.agy;match idx{0=>a.isolate_sessions=!a.isolate_sessions,1=>a.sandbox=!a.sandbox,_=>a.disable_telemetry=!a.disable_telemetry}cx.notify();}}));
                    body=body.child(row(key,btn,compact));
                }
                section("agent.agy.heading","plug",body)
            }))
            .child(section("agent.settings.argv","list",args))
            .child(section("agent.settings.env","shield",env))
    }

    fn render_capabilities(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let snapshot=self.current_probe().and_then(|p|p.capabilities.as_deref());
        let mut body=div().flex().flex_col().min_w_0();
        let no_probe=snapshot.is_none();
        if let Some(view)=snapshot{
            let cap=|yes:bool|status_chip(if yes{"agent.settings.supported"}else{"agent.settings.unsupported"});
            body=body.child(row("agent.settings.protocol",muted(format!("ACP v{}",view.protocol_version)),compact))
                .child(row("agent.settings.native-capability",cap(view.native_research),compact))
                .child(row("agent.settings.system-prompt",cap(view.system_prompt),compact))
                .child(row("agent.settings.load-capability",cap(view.load),compact))
                .child(row("agent.settings.resume-capability",cap(view.resume),compact))
                .child(row("agent.settings.auth-methods",muted(view.auth_method_count.to_string()),compact));
            if let Some(model)=&view.current_model{body=body.child(row("agent.settings.model",muted(approval_visible(model)),compact));}
        }else{body=body.child(div().p_3().child(muted(i18n::text("agent.settings.probe-hint"))));}
        let mut defaults=div().flex().flex_col().min_w_0();
        let advertised=snapshot;
        if let Some(view)=snapshot{
            for (i,option) in view.options.iter().enumerate().filter(|(_,o)|o.research_control_allowed()){
                let chosen=self.form.choices.iter().find(|c|c.id==option.id).map(|c|config_label(&c.value));
                let current=config_label(&option.current);
                let id=option.id.clone();let values=option.values.clone();
                let edit=self.form.edit.clone();let weak=cx.weak_entity();
                let label=chosen.clone().unwrap_or_else(||current.clone());
                let menu=Button::new(("agent-option",i)).small().ghost().label(label).dropdown_menu(move|menu,_,_|{
                    let mut menu=menu;let reset_id=id.clone();let reset_edit=edit.clone();let reset_weak=weak.clone();
                    menu=menu.item(PopupMenuItem::new(i18n::text("agent.settings.agent-default")).on_click(move|_,_,cx|{
                        let _=reset_weak.update(cx,|this,cx|{
                            if this.form.edit==reset_edit{this.form.choices.retain(|c|c.id!=reset_id);cx.notify();}
                        });
                    }));
                    for (value,name) in values.clone(){
                        let edit=edit.clone();let option_id=id.clone();let weak=weak.clone();
                        let name=match &value{ConfigValue::Boolean(_)=>config_label(&value),ConfigValue::Select(_)=>approval_visible(&name)};
                        menu=menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{
                            let _=weak.update(cx,|this,cx|{
                                if this.form.edit==edit&&this.current_probe().and_then(|p|p.capabilities.as_ref()).is_some_and(|v|v.options.iter().any(|o|o.legacy.is_none()&&o.research_control_allowed()&&o.id==option_id&&o.values.iter().any(|(val,_)|val==&value))){
                                    this.form.choices.retain(|c|c.id!=option_id);this.form.choices.push(ProfileChoice{id:option_id.clone(),value:value.clone()});cx.notify();
                                }
                            });
                        }));
                    }
                    menu
                });
                defaults=defaults.child(div().flex().flex_col().min_w_0().gap_1().px_3().py_2().border_b_1().border_color(rgb(0xEEEEF0))
                    .child(div().text_sm().child(approval_visible(&option.label)))
                    .child(div().flex().flex_wrap().items_center().gap_1().child(muted(format!("{}: {}",i18n::compact("agent.settings.current"),current)))
                        .children((advertised.is_some()&&option.legacy.is_none()).then_some(menu))));
            }
        }
        // Saved but no longer advertised overrides are removable, never
        // silently reinterpreted as supported. Backend revalidates fresh preflight.
        for (i,choice) in self.form.choices.iter().enumerate(){
            if advertised.is_some_and(|v|v.options.iter().any(|o|o.legacy.is_none()&&o.research_control_allowed()&&o.id==choice.id&&o.values.iter().any(|(v,_)|v==&choice.value))){continue}
            let id=choice.id.clone();
            defaults=defaults.child(div().flex().min_w_0().items_center().gap_2().px_3().py_2()
                // Stale/blocked options can only be removed. Do not expose
                // provider permission/plan/execution names as controls.
                .child(div().flex_1().min_w_0().text_sm().child(format!("{} #{}",i18n::text("agent.settings.unverified"),i+1)))
                .child(status_chip("agent.settings.unverified"))
                .child(ds::action(("agent-option-clear",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                    this.form.choices.retain(|c|c.id!=id);cx.notify();
                }))));
        }
        if snapshot.is_none_or(|s|!s.options.iter().any(|o|o.research_control_allowed()))&&self.form.choices.is_empty(){defaults=defaults.child(div().p_3().child(muted(i18n::text(if no_probe{"agent.settings.probe-hint"}else{"agent.settings.options-none"}))));}
        if snapshot.is_some_and(|s|s.options.iter().any(|o|o.research_control_allowed()&&o.legacy.is_some())){defaults=defaults.child(div().p_3().child(muted(i18n::text("agent.settings.options-readonly"))));}
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.budget.heading","layout",div().flex().flex_col()
                .child(input_row("agent.budget.label",&self.form.context_budget,compact))
                .child(div().px_3().py_1().child(muted(i18n::text("agent.budget.note"))))))
            .child(section("agent.settings.negotiated","plug",body))
            .child(section("agent.settings.config-options","layout",defaults))
    }

    fn render_tool_policy(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let weak=cx.weak_entity();let transport_weak=weak.clone();
        let access=Button::new("agent-settings-access").small().ghost().label(i18n::compact(access_key(self.form.access))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for access in [ResearchAccess::Off,ResearchAccess::Read,ResearchAccess::ReadWrite]{
                let weak=weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(access_key(access))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.access=access;cx.notify();});}));
            }menu
        });
        let transport=Button::new("agent-settings-transport").small().ghost().label(i18n::compact(transport_key(self.form.transport))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for t in [ResearchTransport::Both,ResearchTransport::Native,ResearchTransport::Xml]{
                let weak=transport_weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(transport_key(t))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.transport=t;cx.notify();});}));
            }menu
        });
        let mut catalogue=div().flex().flex_col().gap_2();
        let mut read=litshop_research::research_tool_catalog(false,true).into_iter().filter_map(|v|v["name"].as_str().map(str::to_owned)).collect::<BTreeSet<_>>();
        read.extend(litshop_plugins::agent_profiles::PROJECT_READ_TOOLS.iter().map(|n|n.to_string()));
        read.extend(litshop_plugins::agent_profiles::TODO_READ_TOOLS.iter().map(|n|n.to_string()));
        read.extend(litshop_plugins::agent_profiles::REFERENCE_READ_TOOLS.iter().map(|n|n.to_string()));
        read.extend(litshop_plugins::agent_profiles::WORKSPACE_READ_TOOLS.iter().map(|n|n.to_string()));
        read.extend(litshop_plugins::agent_profiles::BROWSER_READ_TOOLS.iter().map(|n|n.to_string()));
        read.insert(litshop_research::public_search::TOOL_NAME.to_owned());
        read.insert(litshop_research::outbound_mcp::READ_RESOURCE.to_owned());
        // This is a presentation-only grouping. The backend permission
        // ceiling and transport/access/scope tests remain the boundary.
        for group in tool_presentation::ToolGroup::ALL{
            let tools=tool_presentation::TOOLS.iter().filter(|t|t.group==group).collect::<Vec<_>>();
            let selected_count=tools.iter().filter(|t|self.form.tools.contains(t.name)).count();
            let mut body=div().flex().flex_col();
            for item in &tools{
                let name=item.name;let label=item.label;
                let readonly=read.contains(name);
                let allowed=litshop_plugins::agent_profiles::known_research_tool(name)
                    &&self.form.access!=ResearchAccess::Off&&(readonly||self.form.access==ResearchAccess::ReadWrite)
                    &&(name!="add_item"||self.form.whole_library)
                    &&(self.form.transport!=ResearchTransport::Xml||litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(&name));
                let selected=self.form.tools.contains(name);
                // Always permit removing existing ceilings; never enable
                // an unavailable tool merely by clicking a group heading.
                let toggle=onoff(gpui::SharedString::from(format!("agent-tool-ceiling-{name}")),selected).when(!allowed&&!selected,|d|d.opacity(0.45));
                let control=if allowed||selected{
                    toggle.on_click(cx.listener(move|this,_,_,cx|{
                        if !this.form.tools.remove(name)&&allowed{this.form.tools.insert(name.into());}
                        cx.notify();
                    }))
                }else{toggle};
                let external=matches!(group,tool_presentation::ToolGroup::Network|tool_presentation::ToolGroup::External);
                let status=if !allowed{"agent.settings.tool-blocked"}else if external||!readonly{"agent.settings.confirm"}else{"agent.settings.read"};
                body=body.child(div().flex().items_center().gap_2().min_w_0().px_3().py_2().border_b_1().border_color(rgb(0xEEEEF0))
                    .child(ds::icon(item.icon,if selected{ds::ACCENT}else{ds::MUTED},18.))
                    .child(div().id(gpui::SharedString::from(format!("agent-tool-label-{name}"))).flex_1().min_w_0().truncate().text_sm().child(i18n::text(label))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(format!("{} · {}",i18n::text(label),name)).build(window,cx)))
                    .child(status_chip(status)).child(control));
            }
            let body=body.child(div().px_3().py_1().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} / {}",selected_count,tools.len())));
            catalogue=catalogue.child(section(group.key(),group.icon(),body));
        }
        catalogue=catalogue.child(div().px_3().py_2().child(muted(i18n::text("agent.settings.tool-note"))));
        // Read-only build state, intentionally not a selectable Agent tool.
        // Merely finding bwrap/PSEC on the host is not runtime acceptance.
        use litshop_research::execution_availability::{ExecutionAvailability,ExecutionBlock};
        let execution=ExecutionAvailability::current_build();
        let execution_key=match execution.block{
            ExecutionBlock::NotPackaged=>"agent.settings.mxc-not-packaged",
            ExecutionBlock::WindowsPsecSecurityHold=>"agent.settings.mxc-security-hold",
            ExecutionBlock::UnsupportedPlatform=>"agent.settings.mxc-unsupported",
        };
        let execution_status=div().id("mxc-execution-status").child(status_chip(execution_key))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(execution_key)).build(window,cx));
        let network_status=div().id("mxc-network-status").child(status_chip("agent.settings.mxc-network-blocked"))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("agent.settings.mxc-network-blocked")).build(window,cx));
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.policy","shield",div().flex().flex_col()
                .child(row("agent.settings.access",access,compact))
                .child(row("agent.settings.transport",transport,compact))
                .child(row("agent.settings.whole-library",onoff("agent-settings-whole-library",self.form.whole_library).on_click(cx.listener(|this,_,_,cx|{this.form.whole_library=!this.form.whole_library;cx.notify();})),compact))
                .child(row("agent.settings.write-approval",status_chip("agent.settings.confirm"),compact))
                .child(row("agent.settings.mxc-execution",execution_status,compact))
                .child(row("agent.settings.mxc-network",network_status,compact))
                .child(div().px_3().py_2().child(muted(i18n::text("agent.settings.permission-note"))))))
            .child(section("agent.settings.catalogue","book",catalogue))
    }
    fn render_prompt_policy(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let weak=cx.weak_entity();let current=self.form.template;
        let selector=Button::new("agent-prompt-template").small().ghost().label(i18n::compact(template_key(current))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for t in [ResearchTemplate::None,ResearchTemplate::DeepRead,ResearchTemplate::Review,ResearchTemplate::Evidence,ResearchTemplate::Methods,ResearchTemplate::Gaps,ResearchTemplate::Verify,ResearchTemplate::Synthesis,ResearchTemplate::Reproduce]{
                let weak=weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(template_key(t))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.template=t;cx.notify();});}));
            }menu
        });
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.template","note",div().flex().flex_col()
                .child(row("agent.settings.template",selector,compact))
                .children(current.instruction().map(|t|div().px_3().py_2().child(muted(if current==ResearchTemplate::Reproduce{i18n::text("agent.settings.reproduce-preview")}else{t}))))))
            .child(section("agent.settings.custom-prompt","compose",div().flex().flex_col().min_w_0().p_3()
                .child(Input::new(&self.form.custom_prompt))
                .child(div().pt_2().child(muted(i18n::text("agent.settings.prompt-hint"))))))
            .child(section("agent.settings.prompt-delivery","plug",div().flex().flex_col()
                .child(row("agent.settings.system-prompt",status_chip(match self.current_probe().and_then(|p|p.capabilities.as_ref()).map(|n|n.system_prompt){
                    Some(true)=>"agent.settings.append",Some(false)=>"agent.settings.first-send",None=>"agent.settings.not-tested"}),compact))))
    }
    fn render_advanced(&self,compact:bool,_cx:&mut Context<Self>)->Div{
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.process","settings",div().flex().flex_col().child(input_row("agent.timeout",&self.form.timeout,compact))
                .child(row("agent.settings.workspace",status_chip(if self.form.cwd.read(_cx).value().is_empty(){"agent.settings.temp"}else{"agent.settings.fixed"}),compact))))
            .child(section("agent.settings.security","shield",div().flex().flex_col()
                .child(row("agent.settings.launch-consent",status_chip("agent.settings.confirm"),compact))
                .child(row("agent.catalog.auth-home",onoff("agent-settings-auth-home",self.form.persistent_auth_home).on_click(_cx.listener(|this,_,_,cx|{
                    this.form.persistent_auth_home=!this.form.persistent_auth_home;cx.notify();
                })),compact))
                .child(div().px_3().py_2().child(muted(i18n::text("agent.catalog.auth-home-hint"))))
                .child(row("agent.settings.secret-storage",status_chip("agent.settings.env-reference"),compact))
                .child(row("agent.settings.reconnect",status_chip("agent.settings.explicit"),compact))))
    }
    fn render_probe_log(&self,compact:bool)->Div{
        let mut body=div().flex().flex_col().min_w_0();
        if let Some(probe)=self.current_probe(){
            body=body.child(row("agent.settings.status",status_chip(self.probe_key()),compact))
                .child(row("agent.review-revision",muted(probe.revision.to_string()),compact));
            if let Some(caps)=&probe.capabilities{body=body.child(row("agent.settings.protocol",muted(format!("ACP v{}",caps.protocol_version)),compact));}
        }else{body=body.child(div().p_3().child(muted(i18n::text("agent.settings.no-log"))));}
        div().flex().flex_col().gap_3().min_w_0().child(section("agent.settings.test-log","history",body))
    }
}


#[cfg(test)]
mod role_checkbox_tests{
    use super::*;
    #[test]
    fn independent_role_checkboxes_preserve_other_bits(){
        let mut roles=AgentRoles::default();
        assert!(PROFILE_ROLE_OPTIONS.iter().all(|&r|role_checkbox_checked(&roles,r)));
        set_role_checkbox(&mut roles,AgentRoleKind::Executor,false);
        assert!(roles.coordinator&&!roles.executor&&roles.reviewer);
        set_role_checkbox(&mut roles,AgentRoleKind::Coordinator,false);
        assert!(!roles.coordinator&&!roles.executor&&roles.reviewer);
        set_role_checkbox(&mut roles,AgentRoleKind::Executor,true);
        assert!(!roles.coordinator&&roles.executor&&roles.reviewer);
    }
}
