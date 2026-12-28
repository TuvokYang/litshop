//! Native consent for declarative third-party menu registration and one-shot
//! invocation. A cached descriptor is never executable without a fresh review.
use super::*;
use litshop_plugin_host::{
    MenuCatalog, MenuReview, PluginManifest, PluginRegistry, RunOptions, UI_REGISTER,
};

#[derive(Clone)]
pub enum MenuConsent {
    Discover {
        root: PathBuf,
        id: String,
        version: String,
        name: String,
        authority: String,
    },
    Invoke(MenuReview),
}

#[derive(Clone)]
pub struct ProviderView {
    label:String,
    plugin:String,
    version:String,
    review_digest:String,
    values:litshop_plugin_host::UiBatchResult,
    units:Vec<litshop_plugin_host::MenuReviewUnit>,
}
impl Workbench {
    fn menu_selection(&self) -> Result<Vec<String>> {
        let ids = if self.batch_selected.is_empty() {
            self.selected.iter().cloned().collect::<Vec<_>>()
        } else {
            self.batch_selected.iter().cloned().collect::<Vec<_>>()
        };
        anyhow::ensure!(ids.len() <= 100, "最多明确授权 100 个文献");
        Ok(ids)
    }

    fn review_menu_discovery(
        &mut self,
        id: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理现有草稿或授权");
        self.plugin_menu_catalog = None;
        self.start_job(
            "静态核验插件菜单注册身份（尚未执行）",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let plugin = reg.get(&id, &version)?;
                anyhow::ensure!(
                    plugin.manifest.requested_permissions.contains(UI_REGISTER),
                    "插件未声明菜单注册权限"
                );
                let authority = plugin.authority_sha256();
                Ok(jobs::Outcome {
                    plugin_menu_review: Some(MenuConsent::Discover {
                        root: lib.root().to_path_buf(),
                        id,
                        version,
                        name: plugin.manifest.name,
                        authority,
                    }),
                    message: "已核验安装摘要；请明确批准严格沙箱菜单发现。尚未运行。".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }

    fn load_plugin_menu(
        &mut self,
        id: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理现有草稿或授权");
        self.plugin_menu_catalog = None;
        self.start_job(
            "读取已发现菜单（不运行代码）",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                let catalog = reg
                    .menu_catalog(lib, &id, &version)
                    .context("无可验证的已发现菜单；请先审阅严格沙箱发现")?;
                Ok(jobs::Outcome {
                    plugin_menu_catalog: Some(catalog),
                    message: "已载入设备本地菜单描述；尚未执行任何菜单".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }

    fn review_menu_action(
        &mut self,
        catalog: MenuCatalog,
        entry_id: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理现有草稿或授权");
        let selected = self.menu_selection()?;
        self.start_job(
            "核验菜单及选中文献确切修订（不运行代码）",
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                anyhow::ensure!(
                    reg.menu_catalog(lib, &catalog.plugin_id, &catalog.plugin_version)? == catalog,
                    "菜单目录已变化，请重新加载"
                );
                let review = reg.prepare_menu_action(
                    lib,
                    &catalog.plugin_id,
                    &catalog.plugin_version,
                    &entry_id,
                    selected,
                )?;
                Ok(jobs::Outcome {
                    plugin_menu_review: Some(MenuConsent::Invoke(review)),
                    message: "菜单命令待原生一次性明确授权；尚未运行。".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }

    fn confirm_plugin_menu(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "已有任务执行中");
        let review = self.plugin_menu_review.clone().context("没有待审阅菜单")?;
        match &review {
            MenuConsent::Discover { root, .. } => {
                anyhow::ensure!(self.lib()?.root() == root, "文献库已变化，请重新审阅")
            }
            MenuConsent::Invoke(r) => {
                anyhow::ensure!(
                    self.lib()?.root() == r.library_root,
                    "文献库已变化，请重新审阅"
                );
                anyhow::ensure!(
                    self.menu_selection()?
                        == r.units.iter().map(|u| u.id.clone()).collect::<Vec<_>>(),
                    "选中文献已变化，请重新审阅"
                );
            }
        }
        // Consume the native UI consent even upon strict sandbox failure. A
        // second action must always show a fresh review; never trusted fallback.
        self.plugin_menu_review = None;
        self.plugin_provider_result = None;
        let discover = matches!(review, MenuConsent::Discover { .. });
        if discover {
            self.plugin_menu_catalog = None;
        }
        self.start_job(
            if discover {
                "严格隔离发现菜单（无文献权限）"
            } else {
                "严格隔离运行已审阅的一次性菜单"
            },
            false,
            move |lib, _| {
                let reg = PluginRegistry::open(lib.root().join("device/plugins"))?;
                match review {
                    MenuConsent::Discover {
                        root,
                        id,
                        version,
                        authority,
                        ..
                    } => {
                        anyhow::ensure!(lib.root() == root, "文献库边界变化");
                        let mut opts = RunOptions::default();
                        opts.permissions =
                            std::collections::BTreeSet::from([UI_REGISTER.to_owned()]);
                        let c = reg
                            .discover_menu_reviewed(lib, &id, &version, &authority, &opts)
                            .context("严格沙箱发现失败；无新菜单发布，绝不回退至无隔离")?;
                        Ok(jobs::Outcome {
                            message: format!(
                                "严格沙箱成功发现 {} 个菜单；未读取文献、未执行菜单命令",
                                c.entries.len()
                            ),
                            plugin_menu_catalog: Some(c),
                            skip_refresh: true,
                            ..Default::default()
                        })
                    }
                    MenuConsent::Invoke(review) => {
                        let digest = review.review_sha256.clone();
                        let provider=review.entry.is_value_provider();
                        let frozen=review.clone();
                        let report = reg
                            .run_menu_reviewed(lib, review, &digest, RunOptions::default().node)
                            .context("菜单命令未成功；授权仅限一次，绝不回退至无隔离")?;
                        let provider_result=if provider{
                            let values:litshop_plugin_host::UiBatchResult=serde_json::from_value(report.startup_result.clone())?;
                            anyhow::ensure!(values.entry_id==frozen.entry.id && values.rows.len()==frozen.units.len(),"插件值结果绑定异常");
                            for(row,unit)in values.rows.iter().zip(&frozen.units){anyhow::ensure!(row.unit_id==unit.id&&row.revision==unit.revision,"插件值结果修订不匹配");}
                            Some(ProviderView{label:frozen.entry.label.clone(),plugin:frozen.plugin_id.clone(),version:frozen.plugin_version.clone(),review_digest:digest.clone(),values,units:frozen.units.clone()})
                        }else{None};
                        Ok(jobs::Outcome {
                            plugin_provider_result:provider_result,
                            message: "一次性严格沙箱菜单命令完成；授权已消费。".into(),
                            service_output: Some(serde_json::to_string_pretty(&report)?),
                            skip_refresh: true,
                            ..Default::default()
                        })
                    }
                }
            },
            cx,
        )
    }

    pub fn render_plugin_menu(&self, i: usize, p: &PluginManifest, cx: &mut Context<Self>) -> Div {
        let a = p.clone();
        let b = p.clone();
        let catalog = self
            .plugin_menu_catalog
            .as_ref()
            .filter(|c| c.plugin_id == p.id && c.plugin_version == p.version);
        card().child(heading(crate::i18n::text("ui.plugin-menu-ui.declarative-plugin-ui")))
            .child(muted(crate::i18n::text("ui.plugin-menu-ui.discover-plugin-ui-only-after-explicit-native-authorization-in-a-strict-")))
            .child(div().flex().flex_wrap().gap_2()
                .child(button(("plugin-menu-discover",i),crate::i18n::action("plugin-menu-discover")).on_click(cx.listener(move|this,_,_,cx|{
                    let r=this.review_menu_discovery(a.id.clone(),a.version.clone(),cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();
                })))
                .child(button(("plugin-menu-load",i),crate::i18n::action("plugin-menu-load")).on_click(cx.listener(move|this,_,_,cx|{
                    let r=this.load_plugin_menu(b.id.clone(),b.version.clone(),cx);this.report(r,crate::i18n::text("status.reading"));cx.notify();
                }))))
            .children(catalog.is_none().then(||muted(crate::i18n::text("ui.plugin-menu-ui.no-verified-catalog-loaded-if-strict-isolation-is-unavailable-discovery-"))))
            .children(catalog.map(|c|{
                let c=c.clone();
                div().flex().flex_col().gap_1()
                    .child(muted(crate::i18n::format_text("dynamic.plugin.catalog",&[("digest",format!("{}",c.installed_authority_sha256)),("count",format!("{}",c.entries.len()))])))
                    .children(c.entries.iter().enumerate().map(|(j,e)|{
                        let id=e.id.clone();let catalog=c.clone();
                        let label=display_untrusted(&e.label,256);
                        let groups=e.groups.iter().map(|g|display_untrusted(g,256)).collect::<Vec<_>>().join(" / ");
                        div().flex().flex_col().gap_1()
                            .child(muted(crate::i18n::format_text("dynamic.plugin.declaration",&[("target",format!("{}",e.target)),("groups",format!("{}",groups)),("id",format!("{}",e.id))])))
                            .child(button(SharedString::from(format!("plugin-menu-action-{i}-{j}")),crate::i18n::detail(if e.is_value_provider(){"plugin-review-provider"}else{"plugin-review-command"},label)).on_click(cx.listener(move|this,_,_,cx|{
                                let r=this.review_menu_action(catalog.clone(),id.clone(),cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();
                            })))
                    }).collect::<Vec<_>>())
            }))
    }

    pub fn render_provider_result(&self,cx:&mut Context<Self>)->Option<Div>{
        let p=self.plugin_provider_result.as_ref()?;
        Some(card().child(div().flex().items_center().justify_between()
            .child(heading(crate::i18n::format_text("dynamic.plugin.field",&[("label",format!("{}",display_untrusted(&p.label,120)))])))
            .child(crate::design_system::action("clear-provider-result","close",crate::i18n::action("clear-provider-result"),false).on_click(cx.listener(|this,_,_,cx|{this.plugin_provider_result=None;cx.notify();}))))
            .child(muted(crate::i18n::format_text("dynamic.plugin.field-snapshot",&[("plugin",format!("{}",display_untrusted(&p.plugin,100))),("version",format!("{}",display_untrusted(&p.version,60)))])))
            .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.plugin.single-grant",&[("digest",format!("{}",p.review_digest))]))))
            .children(p.values.rows.iter().zip(&p.units).map(|(row,unit)|{
                let value=row.value.as_str().map(|s|display_untrusted(s,512)).unwrap_or_else(||row.value.to_string());
                div().flex().items_center().gap_2().border_b_1().border_color(rgb(BORDER)).p_1()
                    .child(div().flex_1().text_sm().child(display_untrusted(&unit.title,160))).child(muted(crate::i18n::format_text("dynamic.common.revision",&[("revision",format!("{}",row.revision))]))).child(div().w(px(180.)).text_sm().child(value))
            })))
    }
    pub fn render_plugin_menu_review(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(review) = &self.plugin_menu_review else {
            return div().into_any_element();
        };
        let mut pane = div()
            .id("plugin-menu-review")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(crate::i18n::text("ui.plugin-menu-ui.review-declarative-plugin-ui-authorization")));
        pane=match review {
            MenuConsent::Discover{id,version,name,authority,..}=>pane.child(card()
                .child(heading(crate::i18n::text("ui.plugin-menu-ui.discovery-only-no-literature-read-access")))
                .child(muted(crate::i18n::format_text("dynamic.plugin.review-identity",&[("name",format!("{}",display_untrusted(name,128))),("id",format!("{}",display_untrusted(id,128))),("version",format!("{}",display_untrusted(version,64)))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.verified",&[("digest",format!("{authority}"))])))
                .child(muted(crate::i18n::text("ui.plugin-menu-ui.only-ui-register-is-granted-start-an-isolated-plugin-and-publish-a-bound")))),
            MenuConsent::Invoke(r)=>pane.child(card()
                .child(heading(crate::i18n::format_text("dynamic.plugin.command",&[("label",format!("{}",display_untrusted(&r.entry.label,256)))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.command-id",&[("id",format!("{}",display_untrusted(&r.plugin_id,128))),("version",format!("{}",display_untrusted(&r.plugin_version,64))),("command",format!("{}",r.entry.id)),("target",format!("{}",r.entry.target))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.catalog-digests",&[("install",format!("{}",r.installed_authority_sha256)),("catalog",format!("{}",r.catalog_sha256))])))
                .child(muted(crate::i18n::format_text("dynamic.plugin.grant-digest",&[("digest",format!("{}",r.review_sha256)),("expires",format!("{}",r.expires_unix)),("permissions",format!("{:?}",r.permissions))])))
                .child(muted(crate::i18n::text("ui.plugin-menu-ui.only-the-exact-listed-revisions-are-authorized-reverify-catalog-digest-s")))
                .child(heading(crate::i18n::format_text("dynamic.plugin.exact-items",&[("count",format!("{}",r.units.len()))])))
                .children(r.units.iter().map(|u|div().border_b_1().border_color(rgb(BORDER)).p_1()
                    .child(div().child(display_untrusted(&u.title,256)))
                    .child(muted(crate::i18n::format_text("dynamic.plugin.item-digest",&[("id",format!("{}",u.id)),("revision",format!("{}",u.revision)),("digest",format!("{}",u.manifest_sha256))]))))))
        };
        pane.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button("confirm-plugin-menu-consent", crate::i18n::action("confirm-plugin-menu-consent")).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Err(e) = this.confirm_plugin_menu(cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    button("cancel-plugin-menu-consent", crate::i18n::action("cancel-plugin-menu-consent")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.job.is_none() {
                                this.plugin_menu_review = None;
                                this.status = "已拒绝，未运行菜单代码".into();
                                this.error = false;
                            }
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
    }
}
