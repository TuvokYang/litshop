//! Native GPUI Agent profiles and capability editor. All process launches flow
//! through the existing exact review path; capability data is a live probe,
//! not a library grant or optimistic model/provider catalog.
use super::*;
use gpui_component::Disableable;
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
fn config_label(value:&ConfigValue)->String{match value{
    ConfigValue::Select(s)=>approval_visible(s),ConfigValue::Boolean(b)=>i18n::compact(if *b{"agent.settings.on"}else{"agent.settings.off"}).into()}}
fn role_label(role:AgentRoleKind)->&'static str{
    i18n::compact(match role{AgentRoleKind::Coordinator=>"study.agent.coordinator",AgentRoleKind::Executor=>"study.agent.executor",AgentRoleKind::Verifier=>"study.agent.verifier",AgentRoleKind::Writer=>"study.agent.writer",AgentRoleKind::Reviewer=>"study.agent.reviewer"})
}
fn profile_option_display(profile:&AgentProfile,caps:Option<&NegotiatedCapabilities>,category:&str)->String{
    let Some(caps)=caps else{
        use litshop_plugins::agent_settings_projection::{saved_model_choice,saved_thinking_choice};
        let (configured,label)=if category=="model"{saved_model_choice(profile)}else{saved_thinking_choice(profile)};
        return label.unwrap_or_else(||i18n::compact(if configured{"agent.settings.saved-choice"}else{"agent.settings.not-tested"}).to_owned());
    };
    if let Some(option)=caps.options.iter().find(|o|o.category.as_deref()==Some(category)&&o.research_control_allowed()){
        let selected=profile.config_choices.iter().find(|c|c.id==option.id).and_then(|c|option.values.iter().find(|(v,_)|v==&c.value));
        let current=option.values.iter().find(|(v,_)|v==&option.current);
        if let Some((_,label))=selected.or(current){return approval_visible(label);}
        return config_label(&option.current);
    }
    if category=="model"{if let Some(model)=&caps.current_model{return approval_visible(model)}}
    i18n::compact("agent.settings.unsupported").to_owned()
}
impl AgentWindow{
    fn current_probe(&self)->Option<&ProfileProbe>{
        let (id,revision)=self.form.edit.as_ref()?;
        self.profile_probes.get(id).filter(|p|p.revision==*revision)
    }
    fn probe_key(&self)->&'static str{
        match self.current_probe().map(|p|p.phase){
            Some(SessionPhase::Ready)=>"agent.settings.tested",
            Some(SessionPhase::Failed)=>self.current_probe().and_then(|p|p.failure).map(connection_failure_key).unwrap_or("agent.test-failed"),
            Some(SessionPhase::Closed)=>"agent.closed",
            _=>"agent.settings.not-tested",
        }
    }
    pub(super) fn render_config(&self,compact:bool,cx:&mut Context<Self>)->Div{
        if let Some((id,rev,busy))=self.pending_delete.as_ref(){
            let id=id.clone();let rev=*rev;let busy=*busy;
            let name=self.registry.profiles.iter().find(|p|p.id==id&&p.revision==rev).map(|p|approval_visible(&p.name)).unwrap_or_default();
            return div().size_full().flex().items_center().justify_center().bg(rgb(ds::SURFACE))
                .child(div().min_w_0().flex().flex_col().gap_3().p_4()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} · {}",i18n::text("agent.remove"),name)))
                    .child(muted(i18n::text("agent.delete.keep-history")))
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("agent-delete-cancel").small().disabled(busy).label(i18n::compact("agent.cancel")).on_click(cx.listener(|this,_,_,cx|{
                            if this.pending_delete.as_ref().is_some_and(|p|!p.2){this.pending_delete=None;cx.notify();}
                        })))
                        .child(Button::new("agent-delete-confirm").small().disabled(busy).label(i18n::compact("agent.remove")).on_click(cx.listener(move|this,_,window,cx|{
                            let result=this.confirm_profile_delete(id.clone(),rev,window,cx);this.report(result,cx);
                        })))));
        }
        let is_compact=compact||self.floating;
        let category=self.settings_category;
        let navigation=div().w(px(if is_compact{128.}else{146.})).flex_shrink_0().min_h_0().flex().flex_col()
            .bg(rgb(ds::SIDEBAR)).border_r_1().border_color(rgb(ds::LINE)).py_2().px_1().gap_1()
            .children(SettingsCategory::ALL.into_iter().enumerate().map(|(i,page)|{
                let active=category==page;
                div().id(("agent-settings-category",i)).tab_index(0).w_full().h(px(36.)).px_3()
                    .flex().items_center().gap_2().rounded_sm().cursor_pointer()
                    .when(active,|d|d.bg(rgb(ds::SELECTED))).hover(|d|d.bg(rgb(ds::HOVER)))
                    .child(div().min_w_0().text_sm().child(i18n::compact(page.key())))
                    .on_click(cx.listener(move|this,_,window,cx|{let result=this.select_settings_category(page,window,cx);this.report(result,cx);}))
            }));
        let body=match category{
            SettingsCategory::Models|SettingsCategory::Rules=>self.render_profile_list(category==SettingsCategory::Rules,is_compact,cx),
            SettingsCategory::Mcp=>self.render_mcp_category(cx),
            SettingsCategory::Skills|SettingsCategory::Workflows=>self.render_global_extensions(cx),
        };
        div().size_full().min_w_0().min_h_0().flex().bg(rgb(ds::SURFACE)).child(navigation)
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(body))
    }

    fn render_profile_list(&self,rules_only:bool,compact:bool,cx:&mut Context<Self>)->Div{
        let search=self.profile_search.read(cx).value().trim().to_lowercase();
        let edited=self.form.edit.as_ref().map(|(id,_)|id.clone());
        let draft=self.profile_expanded&&edited.is_none()&&!self.form.empty(cx);
        let mut rows=div().id("agent-settings-profiles").flex_1().min_h_0().min_w_0().overflow_y_scroll().px_3().py_2().flex().flex_col().gap_2();
        if let Some(error)=&self.registry_error{rows=rows.child(div().text_sm().text_color(rgb(ds::DANGER)).child(error.clone()));}
        let mut visible=0usize;
        for (i,profile) in self.registry.profiles.iter().enumerate(){
            let active=self.profile_expanded&&edited.as_ref()==Some(&profile.id);
            if !active&&!search.is_empty()&&!profile.name.to_lowercase().contains(&search){continue;}
            visible+=1;
            let id=profile.id.clone();
            let role_labels=AgentRoles::ALL.into_iter().filter(|role|profile.roles.allows(*role)).map(role_label).collect::<Vec<_>>().join(" / ");
            let caps=self.profile_probes.get(&profile.id).filter(|p|p.revision==profile.revision).and_then(|p|p.capabilities.as_deref());
            let model=profile_option_display(profile,caps,"model");
            let thinking=profile_option_display(profile,caps,"thought_level");
            let mut card=div().flex_shrink_0().min_w_0().flex().flex_col().border_1().border_color(rgb(ds::LINE)).rounded_md().bg(rgb(ds::SURFACE));
            card=card.child(div().id(("agent-profile-select",i)).tab_index(0).w_full().min_h(px(68.)).px_3().py_2().flex().items_center().gap_2().cursor_pointer()
                .hover(|s|s.bg(rgb(ds::HOVER)))
                .child(ds::icon(if active{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                    .child(div().flex().items_center().gap_2().child(div().text_sm().min_w_0().truncate().child(approval_visible(&profile.name)))
                        .children((!profile.enabled).then(||muted(i18n::compact("agent.settings.off")))))
                    .child(div().text_xs().text_color(rgb(ds::MUTED)).child(if role_labels.is_empty(){i18n::compact("agent.settings.none").to_owned()}else{role_labels}))
                    .child(div().flex().flex_wrap().gap_2().text_xs().text_color(rgb(ds::MUTED))
                        .child(format!("{}: {}",i18n::compact("agent.settings.model"),model))
                        .child(format!("{}: {}",i18n::compact("agent.settings.thinking"),thinking))))
                .children(caps.map(|c|div().flex().flex_col().items_end().gap_1().text_xs().text_color(rgb(ds::MUTED))
                    .child(format!("ACP v{}",c.protocol_version))
                    .child(div().flex().items_center().gap_2().children([
                        ("region",c.prompt_capabilities.image),("document",c.prompt_capabilities.embedded_resource),("mic",c.prompt_capabilities.audio),("plug",c.native_research)
                    ].into_iter().filter(|(_,on)|*on).map(|(name,_)|ds::icon(name,ds::MUTED,14.))))))
                .on_click(cx.listener(move|this,_,window,cx|{let result=this.toggle_settings_profile(id.clone(),window,cx);this.report(result,cx);})));
            if active{card=card.child(self.render_profile_detail(rules_only,compact,cx));}
            rows=rows.child(card);
        }
        if draft{rows=rows.child(div().flex_shrink_0().min_w_0().flex().flex_col().border_1().border_color(rgb(ds::LINE)).rounded_md()
            .child(div().px_3().py_2().text_sm().child(i18n::text("agent.settings.new-profile")))
            .child(self.render_profile_detail(rules_only,compact,cx)));}
        if visible==0&&!draft{rows=rows.child(div().px_2().py_3().child(muted(i18n::text(if self.registry.profiles.is_empty(){"agent.picker.empty"}else{"agent.settings.no-matches"}))));}
        div().size_full().flex().flex_col().min_w_0().min_h_0()
            .child(div().flex().items_center().gap_2().px_3().py_2().flex_shrink_0()
                .child(div().min_w_0().flex_1().child(Input::new(&self.profile_search)))
                .children((!rules_only).then(||Button::new("agent-secret-manager").small().ghost().label(i18n::compact("secret.manager")).on_click(cx.listener(|this,_,w,cx|{let r=this.open_secret_manager(w,cx);this.report(r,cx);}))))
            )
            .children(rules_only.then(||div().px_3().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.settings.profile-rules"))))
            .child(rows)
            .children((!rules_only).then(||div().flex_shrink_0().flex().justify_center().px_3().pb_2()
                .child(ds::action("agent-profile-new","add",i18n::action("agent.new"),false).w_full()
                    .on_click(cx.listener(|this,_,window,cx|{let r=open_agent_add_owned(this.library_root.clone(),window,cx);this.report(r,cx);})))) )
    }
    fn render_profile_detail(&self,rules_only:bool,is_compact:bool,cx:&mut Context<Self>)->Div{
        let edited=self.form.edit.as_ref().map(|(id,_)|id.clone());
        let dirty=self.settings_dirty(cx);
        let test_ready=!dirty&&edited.is_some()&&self.form.enabled&&self.test_return.is_none()&&self.launch_review_job.is_none();
        let has_saved=edited.is_some();
        let tabs=div().flex().flex_wrap().items_center().gap_1().min_w_0().px_2().py_1().border_b_1().border_color(rgb(ds::LINE))
            .children(SettingsPage::ALL.into_iter().enumerate().map(|(i,page)|{
                let active=page==self.settings_page;
                ds::action(("agent-config-tab",i),page.icon(),i18n::selected(i18n::action(page.key()),active),true)
                    .when(active,|d|d.bg(rgb(ds::SELECTED)))
                    .on_click(cx.listener(move|this,_,_,cx|{this.settings_page=page;if page==SettingsPage::Network{this.catalog.open_network();}cx.notify();}))
            }));
        let contents=match if rules_only{SettingsPage::Prompt}else{self.settings_page}{
            SettingsPage::Connection=>self.render_connection(is_compact,cx),
            SettingsPage::Capabilities=>self.render_capabilities(is_compact,cx),
            SettingsPage::Tools=>self.render_tool_policy(is_compact,cx),
            SettingsPage::Prompt=>self.render_prompt_policy(is_compact,cx),
            SettingsPage::Advanced=>self.render_advanced(is_compact,cx),
            SettingsPage::Network=>self.render_agent_network(cx),
            SettingsPage::Logs=>self.render_probe_log(is_compact),
        };
        div().min_w_0().flex().flex_col().border_t_1().border_color(rgb(ds::LINE))
                .child(div().flex().flex_wrap().items_center().gap_2().min_w_0().px_3().py_1()
                    .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().gap_1().child(muted("ACP · stdio"))
                        .child({let key=self.probe_key();div().id("agent-profile-test-status").tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(key)).build(window,cx)).child(status_chip(key))}))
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
                .children((!rules_only).then_some(tabs))
                .child(div().id("agent-config").min_w_0().p_3().flex().flex_col().gap_3()
                    .children(self.registry_error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
                    .child(contents))
                .child(div().flex().flex_wrap().items_center().gap_2().px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                    .child(div().flex_1().min_w_0().child(muted(if dirty{i18n::text("agent.settings.unsaved").to_owned()}else{self.settings_notice.clone().unwrap_or_default()})))
                    .child(ds::action("agent-profile-cancel","close",i18n::action("agent.cancel"),true).on_click(cx.listener(|this,_,window,cx|{let r=this.cancel_settings(window,cx);this.report(r,cx);})))
                    .child(ds::action("agent-save-profile","check",i18n::action("agent.save"),true).bg(rgb(0xE3ECFC)).on_click(cx.listener(|this,_,_,cx|{let r=this.save_profile(cx);this.report(r,cx);}))))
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
            .child(section("agent.settings.basic","agent",div().flex().flex_col()
                .child(input_row("agent.profile-name",&self.form.name,compact))
                .child(row("agent.settings.enabled",onoff("agent-profile-enabled",self.form.enabled).on_click(cx.listener(|this,_,_,cx|{
                    this.form.enabled=!this.form.enabled;cx.notify();
                })),compact))
                .child(row("agent.settings.roles",div().flex().flex_wrap().items_center().gap_2().children(AgentRoles::ALL.into_iter().enumerate().map(|(index,role)|{
                    let label=match role{AgentRoleKind::Coordinator=>"study.agent.coordinator",AgentRoleKind::Executor=>"study.agent.executor",AgentRoleKind::Verifier=>"study.agent.verifier",AgentRoleKind::Writer=>"study.agent.writer",AgentRoleKind::Reviewer=>"study.agent.reviewer"};
                    let checked=self.form.roles.allows(role);
                    div().id(("profile-role",index)).tab_index(0).flex().items_center().gap_1().px_1().h(px(28.)).rounded_sm().cursor_pointer().hover(|style|style.bg(rgb(ds::HOVER)))
                        .child(div().size(px(15.)).border_1().rounded_sm().border_color(rgb(if checked{ds::ACCENT}else{ds::LINE})).bg(rgb(if checked{ds::ACCENT}else{ds::SURFACE}))
                            .flex().items_center().justify_center().children(checked.then(||ds::icon("check",0xFFFFFF,12.))))
                        .child(ds::icon(super::study_agent_roles_ui::profile_role_icon_name(role),ds::MUTED,22.))
                        .child(div().text_xs().child(i18n::compact(label)))
                        .on_click(cx.listener(move|this,_,_,cx|{let next=!this.form.roles.allows(role);this.form.roles.set(role,next);cx.notify();}))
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
        use litshop_plugins::agent_profiles::{PermissionClass,permission_class,readonly_ceiling_tool};
        let mut catalogue=div().flex().flex_col().gap_1();
        // Exact tool ceilings survive migration unchanged. A click is an
        // explicit edit of one finite known category, never a wildcard grant
        // or a change to the scope of an already running session.
        for class in PermissionClass::ALL{
            let key=match class{PermissionClass::ScopedRead=>"agent.permissions.read",PermissionClass::Edit=>"agent.permissions.edit",PermissionClass::Delete=>"agent.permissions.delete",PermissionClass::Execute=>"agent.permissions.execute",PermissionClass::External=>"agent.permissions.external"};
            let all=tool_presentation::TOOLS.iter().filter(|t|permission_class(t.name)==Some(class)).collect::<Vec<_>>();
            let available=all.iter().filter(|t|self.form.access!=ResearchAccess::Off
                &&(readonly_ceiling_tool(t.name)||self.form.access==ResearchAccess::ReadWrite)
                &&(t.name!="add_item"||self.form.whole_library)
                &&(self.form.transport!=ResearchTransport::Xml||litshop_plugins::research_xml::is_xml_research_tool(t.name)))
                .map(|t|t.name).collect::<Vec<_>>();
            let existing=all.iter().filter(|t|self.form.tools.contains(t.name)).map(|t|t.name).collect::<Vec<_>>();
            let selected=!available.is_empty()&&available.iter().all(|n|self.form.tools.contains(*n));
            let selected_count=existing.len();
            let any=!existing.is_empty();
            let enabled=!available.is_empty()||any;
            let icon=match class{PermissionClass::ScopedRead=>"document",PermissionClass::Edit=>"compose",PermissionClass::Delete=>"trash",PermissionClass::Execute=>"play",PermissionClass::External=>"plug"};
            let details=self.tools_group_open==Some(class);
            let count=format!("{selected_count} / {}",all.len());
            let toggle=onoff(gpui::SharedString::from(format!("agent-permission-{key}")),selected).when(!enabled,|d|d.opacity(0.45));
            let control=if enabled{
                let all_names=all.iter().map(|t|t.name).collect::<Vec<_>>();
                toggle.on_click(cx.listener(move|this,_,_,cx|{
                    if selected||available.is_empty(){for n in &all_names{this.form.tools.remove(*n);}}
                    else{for n in &available{this.form.tools.insert((*n).to_owned());}}
                    cx.notify();
                }))
            }else{toggle};
            use litshop_plugins::approval_policy::ApprovalMode;
            let mode_key=|mode:ApprovalMode|match mode{ApprovalMode::Manual=>"agent.approval.manual",ApprovalMode::ScopedAuto=>"agent.approval.auto",ApprovalMode::Reviewer=>"agent.approval.reviewer"};
            let policy_mode=self.form.approval_policies.mode(class);
            let policy=cx.weak_entity();
            let mode_picker=Button::new(gpui::SharedString::from(format!("agent-approval-{key}"))).small().ghost()
                .label(i18n::compact(mode_key(policy_mode))).dropdown_menu(move|mut menu,_,_|{
                    for mode in [ApprovalMode::Manual,ApprovalMode::ScopedAuto,ApprovalMode::Reviewer]{
                        let weak=policy.clone();menu=menu.item(PopupMenuItem::new(i18n::text(mode_key(mode))).on_click(move|_,_,cx|{
                            let _=weak.update(cx,|this,cx|{this.form.approval_policies.set(class,mode);cx.notify();});
                        }));
                    }menu
                });
            catalogue=catalogue.child(div().w_full().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE))
                .child(ds::icon(icon,ds::MUTED,16.))
                .child(div().id(gpui::SharedString::from(format!("agent-permission-detail-{key}"))).min_w_0().flex_1().flex().items_center().gap_1().cursor_pointer()
                    .child(div().text_sm().child(i18n::compact(key)))
                    .child(ds::icon(if details{"chevron-down"}else{"chevron-right"},ds::MUTED,12.))
                    .on_click(cx.listener(move|this,_,_,cx|{this.tools_group_open=if this.tools_group_open==Some(class){None}else{Some(class)};cx.notify();})))
                .children((class!=PermissionClass::ScopedRead).then_some(mode_picker))
                .children((class!=PermissionClass::Execute).then(||div().flex().items_center().gap_1().child(muted(count)).child(control))));
            if details{
                // Read-only exact ceiling details, including partial legacy
                // selections. No individual tool checkbox or lifecycle switch.
                for t in all{
                    let present=self.form.tools.contains(t.name);
                    catalogue=catalogue.child(div().px_4().py_1().flex().items_center().gap_2()
                        .child(ds::icon(if present{"check"}else{"close"},ds::MUTED,12.))
                        .child(div().text_xs().child(i18n::text(t.label))));
                }
            }
        }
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
                .child(row("agent.permissions.execute",execution_status,compact))
                .child(row("agent.settings.mxc-network",network_status,compact))
                ))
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
                .child(row("agent.settings.require-os-isolation",onoff("agent-settings-require-isolation",self.form.require_os_isolation).on_click(_cx.listener(|this,_,_,cx|{
                    this.form.require_os_isolation=!this.form.require_os_isolation;cx.notify();
                })),compact))
                .child(div().px_3().py_2().child(muted(i18n::text(if self.form.require_os_isolation{"agent.settings.strict-unavailable"}else{"agent.settings.trusted-unconfined"}))))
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
            if let Some(failure)=probe.failure{body=body.child(div().px_3().py_2().child(muted(i18n::text(connection_failure_key(failure)))));}
            if let Some(caps)=&probe.capabilities{body=body.child(row("agent.settings.protocol",muted(format!("ACP v{}",caps.protocol_version)),compact));}
        }else{body=body.child(div().p_3().child(muted(i18n::text("agent.settings.no-log"))));}
        div().flex().flex_col().gap_3().min_w_0().child(section("agent.settings.test-log","history",body))
    }
}
