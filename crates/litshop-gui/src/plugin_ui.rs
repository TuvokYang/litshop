use super::*;
use litshop_plugin_host::{PluginManifest, PluginRegistry, RunOptions, RuntimePolicy};
#[derive(Clone)]
pub struct ReviewedPlugin {
    path: PathBuf,
    inspection: litshop_plugin_host::PackageInspection,
}

#[derive(Clone)]
pub struct PluginRunReview {
    root: PathBuf,
    id: String,
    version: String,
    name: String,
    digest: String,
    units: Vec<(String, u64, String)>,
    selection: Vec<String>,
    collection: Option<String>,
    tabs: Vec<litshop_plugin_host::PluginUiTab>,
    selected_tab: Option<String>,
    ui_context: bool,
    export_citations: bool,
}

impl Workbench {
    pub fn plugins_refresh(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.plugin_menu_catalog = None;
        self.start_job(
            "读取本机插件清单",
            false,
            |lib, _| {
                let plugins = PluginRegistry::open(lib.root().join("device/plugins"))?.list()?;
                Ok(jobs::Outcome {
                    plugins: Some(plugins),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn plugin_install(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            "静态检查本机 XPI（不执行）",
            false,
            move |_, _| {
                let inspection = litshop_plugin_host::inspect_package(&path)?;
                Ok(jobs::Outcome {
                    plugin_review: Some(ReviewedPlugin { path, inspection }),
                    message: "静态检查完成，请审阅摘要、权限与配额后确认安装。".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn confirm_plugin_install(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let reviewed = self.plugin_review.clone().context("尚未检查插件包")?;
        let p = &reviewed.inspection;
        let mut quota = litshop_plugin_host::PackageQuota::default();
        quota.max_expanded = quota.max_expanded.max(p.expanded_bytes);
        quota.max_member = quota.max_member.max(p.largest_member);
        anyhow::ensure!(
            quota.max_expanded <= 256 * 1024 * 1024 && quota.max_member <= 64 * 1024 * 1024,
            "扩展配额超出安全上限"
        );
        self.start_job(
            "按已批准摘要与配额安装插件",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let installed =
                    reg.install_xpi_with_quota(&reviewed.path, &reviewed.inspection.sha256, quota)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.plugin.installed",&[("name",format!("{}",installed.manifest.name))]),
                    plugins: Some(reg.list()?),
                    clear_plugin_review: true,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn preview_plugin_run(
        &mut self,
        id: String,
        version: String,
        ui_context: bool,
        export_citations: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        use litshop_plugin_host::{PluginUiTab, PluginUiTarget};
        use sha2::{Digest, Sha256};
        anyhow::ensure!(self.guard_switch(cx), "先处理未提交草稿");
        anyhow::ensure!(self.plugin_run_review.is_none(), "先取消上次插件运行审阅");
        let selection = if self.batch_selected.is_empty() {
            vec![self.selected_id()?]
        } else {
            anyhow::ensure!(
                self.batch_selected.len() <= 100,
                "最多明确授权100个已选文献；请缩小选择"
            );
            self.batch_selected.iter().cloned().collect::<Vec<_>>()
        };
        let mut tabs = Vec::new();
        let mut selected_tab = None;
        if ui_context {
            self.remember_reader_tab();
            for loc in &self.tabs.items {
                let reader_tabs::Cursor::Pdf { page, delta, .. } = &loc.cursor else {
                    continue;
                };
                if delta.is_some() {
                    continue;
                }
                let id = format!("{:x}", Sha256::digest(loc.key().as_bytes()));
                if self.tabs.active.as_ref() == Some(&loc.key()) {
                    selected_tab = Some(id.clone())
                }
                tabs.push(PluginUiTab {
                    id,
                    unit_id: loc.unit.clone(),
                    target: PluginUiTarget::Reader {
                        attachment_id: loc.attachment.clone(),
                        version: loc.version,
                        page: *page,
                    },
                });
            }
            if let Some(note) = self.rich_note.as_ref().and_then(|e| e.plugin_tab()) {
                if self.rich_visible {
                    selected_tab = Some(note.id.clone())
                }
                tabs.push(note);
            }
            anyhow::ensure!(
                tabs.len() <= 32,
                "最多明确授权32个已保存标签；请关闭不需要的标签"
            );
        }
        let scope = selection
            .iter()
            .chain(tabs.iter().map(|t| &t.unit_id))
            .cloned()
            .collect::<BTreeSet<_>>();
        let collection = ui_context
            .then(|| self.stable_org.active_collection.clone())
            .flatten();
        self.start_job(
            "核验所选文献与已安装插件的确切一次性授权范围",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let installed = reg.get(&id, &version)?;
                let digest = installed.authority_sha256();
                let mut expected = vec![];
                for unit in scope {
                    let m = lib.load(&unit)?;
                    anyhow::ensure!(!m.deleted, "所选文献已删除");
                    expected.push((unit, m.revision, m.title));
                }
                let mut opts = RunOptions::default();
                if ui_context {
                    opts.permissions.insert(litshop_plugin_host::UI_CONTEXT.into());
                }
                if export_citations {
                    opts.permissions
                        .insert(litshop_plugin_host::CITATION_EXPORT.into());
                }
                anyhow::ensure!(
                    opts.permissions
                        .is_subset(&installed.manifest.requested_permissions),
                    "插件未声明此授权能力"
                );
                Ok(jobs::Outcome {
                    plugin_run_review: Some(PluginRunReview {
                        root: lib.root().to_path_buf(),
                        id,
                        version,
                        name: installed.manifest.name,
                        digest,
                        units: expected,
                        selection,
                        collection,
                        tabs,
                        selected_tab,
                        ui_context,
                        export_citations,
                    }),
                    skip_refresh: true,
                    message: "确切一次性插件读取范围待明确审阅；尚未执行。".into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn confirm_plugin_run(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self
            .plugin_run_review
            .clone()
            .context("先审阅插件运行授权")?;
        anyhow::ensure!(self.lib()?.root() == review.root, "文献库已变化，请重新审阅");
        let selected = if self.batch_selected.is_empty() {
            vec![self.selected_id()?]
        } else {
            self.batch_selected.iter().cloned().collect::<Vec<_>>()
        };
        anyhow::ensure!(selected == review.selection, "文献选择已变化，请重新审阅");
        self.start_job(
            "严格沙箱：仅从已批准文献建立本次插件上下文",
            false,
            move |lib, _| {
                anyhow::ensure!(lib.root() == review.root, "文献库边界已变化");
                for (unit, revision, title) in &review.units {
                    let m = lib.load(unit)?;
                    anyhow::ensure!(
                        !m.deleted && m.revision == *revision && m.title == *title,
                        "已审阅文献修订或身份变化；拒绝运行"
                    );
                }
                let mut opts = RunOptions::default();
                if review.ui_context {
                    opts.permissions.insert(litshop_plugin_host::UI_CONTEXT.into());
                }
                if review.export_citations {
                    opts.permissions
                        .insert(litshop_plugin_host::CITATION_EXPORT.into());
                }
                // Start scoped before alias generation or any unrelated manifest discovery.
                let mut bridge = litshop_plugin_host::LibraryBridge::readonly_scoped(
                    lib.root(),
                    review.units.iter().map(|x| x.0.clone()).collect(),
                )?
                .with_selection(review.selection, review.collection)?
                .with_ui_tabs(review.tabs, review.selected_tab, vec![])?;
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let report = reg.run_reviewed(
                    &review.id,
                    &review.version,
                    &review.digest,
                    &mut bridge,
                    &opts,
                )?;
                Ok(jobs::Outcome {
                    clear_plugin_run_review: true,
                    message: "已完成严格沙箱一次性选定文献范围运行；无持续访问。".into(),
                    service_output: Some(serde_json::to_string_pretty(&report)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn render_plugin_run_review(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(r) = self.plugin_run_review.as_ref() else {
            return div().into_any_element();
        };
        let busy = self.job.is_some();
        div().id("review-plugin-run").flex_1().min_w_0().h_full().p_4().flex().flex_col().gap_3()
            .child(heading(crate::i18n::text("ui.plugin-ui.review-one-time-plugin-authorization")))
            .child(card().child(heading(format!("{} {}",display_untrusted(&r.name,128),display_untrusted(&r.version,64))))
                .child(muted(crate::i18n::format_text("dynamic.plugin.identity",&[("id",format!("{}",display_untrusted(&r.id,128))),("digest",format!("{}",r.digest))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.scope-count",&[("count",format!("{}",r.units.len())),("selected",format!("{}",r.selection.len())),("tabs",format!("{}",r.tabs.len()))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.scope-permissions",&[("context",format!("{}",if r.ui_context{crate::i18n::text("dynamic-label.plugin-context")}else{""})),("citations",format!("{}",if r.export_citations{crate::i18n::text("dynamic-label.plugin-citations")}else{""}))])))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("approve-reviewed-plugin-run",crate::i18n::action("approve-reviewed-plugin-run")).on_click(cx.listener(|this,_,_,cx|{
                        if let Err(e)=this.confirm_plugin_run(cx){this.report(Err(e),"");}cx.notify();
                    })))
                    .child(button("cancel-reviewed-plugin-run",crate::i18n::action("cancel-reviewed-plugin-run")).on_click(cx.listener(move|this,_,_,cx|{
                        if !busy&&this.job.is_none(){this.plugin_run_review=None;}cx.notify();
                    })))))
            .child(heading(crate::i18n::text("ui.plugin-ui.exact-literature-items-allowed-for-reading")))
            .child(uniform_list("plugin-scoped-units",r.units.len(),cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,_|{
                range.filter_map(|i|{let (id,rev,title)=this.plugin_run_review.as_ref()?.units.get(i)?;Some(div().h(px(64.)).overflow_hidden().border_b_1().border_color(rgb(BORDER)).flex().flex_col().child(display_untrusted(title,180)).child(muted(crate::i18n::format_text("dynamic.plugin.revision",&[("id",format!("{id}")),("revision",format!("{rev}"))]))) )}).collect::<Vec<_>>()
            })).flex_1().min_h_0()).into_any_element()
    }
    fn plugin_run(
        &mut self,
        id: String,
        version: String,
        trust: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !trust {
            return self.preview_plugin_run(id, version, false, false, cx);
        }
        if MessageDialog::new().set_title(crate::i18n::text("dialog.plugin-ui.explicitly-authorize-execution-of-the-trusted-plugin-code")).set_description(crate::i18n::format_text("dynamic.plugin.trusted-confirm",&[("id",format!("{id}")),("version",format!("{version}"))])).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            "执行只读插件",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let mut opts = RunOptions::default();
                if trust {
                    opts.policy = RuntimePolicy::TrustedUnsandboxed;
                }
                let report = reg.run_readonly(&id, &version, lib.root(), &opts)?;
                Ok(jobs::Outcome {
                    message: "插件执行完毕".into(),
                    service_output: Some(serde_json::to_string_pretty(&report)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn plugin_uninstall(
        &mut self,
        id: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.plugin-ui.uninstall-this-local-plugin-version"))
            .set_description(format!("{id} {version}"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        self.plugin_menu_catalog = None;
        self.start_job(
            "移除本机插件",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                reg.uninstall(&id, &version)?;
                Ok(jobs::Outcome {
                    plugins: Some(reg.list()?),
                    message: "已移除插件".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn render_plugins(&self, cx: &mut Context<Self>) -> Div {
        card().child(heading(crate::i18n::text("ui.plugin-ui.plugin-management")))
            
            .child(div().flex().flex_wrap().gap_2()
                .child(button("list-plugins",crate::i18n::action("list-plugins")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.plugins_refresh(cx){this.report(Err(e),"");}cx.notify();})))
                .child(button("install-plugin",crate::i18n::action("install-plugin")).on_click(cx.listener(|this,_,window,cx|{let request=crate::file_picker::Request::file().title(crate::i18n::text("dialog.plugin-ui.choose-a-local-plugin-package-installation-does-not-run-it")).filter("XPI",&["xpi"]);if let Err(e)=this.pick_path(request,window,cx,|this,path,_,cx|this.plugin_install(path,cx)){this.report(Err(e),"");}cx.notify();}))))
            .children(self.plugin_review.as_ref().map(|p|{
                let i=&p.inspection;
                card().child(heading(crate::i18n::format_text("dynamic.plugin.static-review",&[("name",format!("{}",i.manifest.name)),("version",format!("{}",i.manifest.version))])))
                    .child(muted(crate::i18n::format_text("dynamic.plugin.package-report",&[("id",format!("{}",i.manifest.id)),("digest",format!("{}",i.sha256)),("permissions",format!("{:?}",i.manifest.requested_permissions)),("bytes",format!("{}",i.expanded_bytes)),("largest",format!("{}",i.largest_member)),("files",format!("{}",i.entry_count))])))
                    .children((!i.default_quota_fits).then(||muted(crate::i18n::text("ui.plugin-ui.default-quota-exceeded-explicit-extended-quota-approval-still-requires-s"))))
                    .child(muted(crate::i18n::text("ui.plugin-ui.confirmation-installs-only-the-exact-reviewed-digest-it-does-not-execute"))).child(button("confirm-install-plugin",crate::i18n::action("confirm-install-plugin")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.confirm_plugin_install(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(button("cancel-review-plugin",crate::i18n::action("cancel-review-plugin")).on_click(cx.listener(|this,_,_,cx|{this.plugin_review=None;cx.notify();})))
            }))
            .children(self.plugins.iter().enumerate().map(|(i,p):(_, &PluginManifest)|{
                let (a,b,c,d,e)=(p.clone(),p.clone(),p.clone(),p.clone(),p.clone());
                div().flex().flex_col().gap_1().child(heading(format!("{} {}",p.name,p.version))).child(muted(format!("{} · {:?} · {}",p.id,p.requested_permissions,p.compatibility)))
                .child(div().flex().flex_wrap().gap_1()
                    .child(button(("plugin-run",i),crate::i18n::action("plugin-run")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.plugin_run(a.id.clone(),a.version.clone(),false,cx){this.report(Err(e),"");}cx.notify();})))
                    .child(button(("plugin-trust",i),crate::i18n::action("plugin-trust")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.plugin_run(b.id.clone(),b.version.clone(),true,cx){this.report(Err(e),"");}cx.notify();})))
                    .children(p.requested_permissions.contains("ui:context").then(||button(("plugin-ui-context",i),crate::i18n::action("plugin-ui-context")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.preview_plugin_run(d.id.clone(),d.version.clone(),true,false,cx){this.report(Err(e),"");}cx.notify();}))))
                    .children((p.requested_permissions.contains("ui:context")&&p.requested_permissions.contains("citation:export")).then(||button(("plugin-citations",i),crate::i18n::action("plugin-citations")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.preview_plugin_run(e.id.clone(),e.version.clone(),true,true,cx){this.report(Err(e),"");}cx.notify();}))))
                    .child(button(("plugin-uninstall",i),crate::i18n::action("plugin-uninstall")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.plugin_uninstall(c.id.clone(),c.version.clone(),cx){this.report(Err(e),"");}cx.notify();}))))
                .children(p.requested_permissions.contains(litshop_plugin_host::UI_REGISTER).then(||self.render_plugin_menu(i,p,cx)))
            }))
    }
}
