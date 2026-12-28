//! Explicit native path workflows. A file chooser is optional, not the only
//! route, and selection/confirmation never silently writes to a different unit.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Clone, PartialEq, Eq)]
pub enum PackageMode {
    Import,
    Zotero,
    Export { unit_id: String, title: String },
    RecoverDirectory,
}
pub struct PackagePanel {
    mode: Option<PackageMode>,
    path: Entity<InputState>,
    generation: u64,
    browsing: bool,
}
impl PackagePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        Self {
            mode: None,
            generation: 0,
            browsing: false,
            path: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.package-ui.enter-a-complete-file-or-directory-path"))),
        }
    }
}
#[derive(Clone)]
pub struct RevisionPreview {
    unit: String,
    current: u64,
    current_digest: [u8; 32],
    revision: u64,
    revision_digest: [u8; 32],
    title: String,
    attachments: usize,
    notes: usize,
    annotations: usize,
}
impl Workbench {
    pub fn open_package_panel(
        &mut self,
        mode: PackageMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.lib()?;
        if matches!(mode, PackageMode::Import | PackageMode::Zotero | PackageMode::RecoverDirectory)
            && !self.guard_switch(cx)
        {
            return Ok(());
        }
        self.package_panel.generation = self.package_panel.generation.wrapping_add(1);
        self.package_panel.mode = Some(mode);
        self.package_panel
            .path
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
        Ok(())
    }
    pub fn open_export_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let item = self.item.as_ref().context("请先选择要导出的文献")?;
        self.open_package_panel(
            PackageMode::Export {
                unit_id: item.id.clone(),
                title: item.title.clone(),
            },
            window,
            cx,
        )
    }
    fn browse_package_path(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(!self.package_panel.browsing, "File picker already open");
        let mode = self.package_panel.mode.clone().context("没有待处理的文献包操作")?;
        let generation = self.package_panel.generation;
        let original = self.package_panel.path.read(cx).value().to_string();
        let (tx, rx) = futures::channel::oneshot::channel();
        // A native shell dialog can block in COM or its platform portal.
        // Never enter that modal loop from the GPUI event callback.
        std::thread::Builder::new().name("lit-file-picker".into()).spawn(move || {
            let path = match mode {
                PackageMode::Import => FileDialog::new().add_filter("Literature", &["lit"]).pick_file(),
                PackageMode::Zotero => FileDialog::new().set_title("Zotero").pick_folder(),
                PackageMode::Export { .. } => FileDialog::new().add_filter("Literature", &["lit"]).set_file_name("literature.lit").save_file(),
                PackageMode::RecoverDirectory => FileDialog::new().pick_folder(),
            };
            let _ = tx.send(path);
        })?;
        self.package_panel.browsing = true;
        cx.spawn_in(window, async move |weak, cx| {
            let result = rx.await;
            let _ = cx.update(|window, app| {
                let _ = weak.update(app, |this, cx| {
                    this.package_panel.browsing = false;
                    if this.package_panel.generation == generation
                        && this.package_panel.mode.is_some()
                        && this.package_panel.path.read(cx).value().to_string() == original
                    {
                        match result {
                            Ok(Some(path)) => match path.to_str() {
                                Some(value) => this.package_panel.path.update(cx, |input, cx| input.set_value(value.to_owned(), window, cx)),
                                None => this.report(Err(anyhow!("路径不支持显示为文本")), ""),
                            },
                            Ok(None) => {},
                            Err(_) => this.report(Err(anyhow!("File picker closed unexpectedly")), ""),
                        }
                    }
                    cx.notify();
                });
            });
        }).detach();
        Ok(())
    }
    fn commit_package_panel(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let mode = self
            .package_panel
            .mode
            .clone()
            .context("没有待处理的文献包操作")?;
        let path = PathBuf::from(self.package_panel.path.read(cx).value().trim());
        anyhow::ensure!(path.is_absolute(), "请输入完整绝对路径，而不是相对路径");
        match mode {
            PackageMode::Import => {
                anyhow::ensure!(
                    path
                            .extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case("lit")),
                    "请输入已有 .lit 文件"
                );
                anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
                self.import_package(path, cx)?;
            }
            PackageMode::Zotero => {
                anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
                self.import_zotero(path, cx)?;
            }
            PackageMode::Export { unit_id, .. } => {
                anyhow::ensure!(
                    self.selected_id()? == unit_id,
                    "选中文献已变化，请重新打开导出面板"
                );
                self.export_package(path, cx)?;
            }
            PackageMode::RecoverDirectory => {
                anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
                self.recover_unit(path, cx)?;
            }
        }
        self.package_panel.mode = None;
        Ok(())
    }
    pub fn render_package_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mode = self.package_panel.mode.as_ref()?;
        let (title, detail, action) = match mode {
            PackageMode::Import => (
                "导入完整 .lit 文献包".to_owned(),
                "只读取指定包；独立清单、文件摘要及历史先校验，不覆盖分歧历史。",
                crate::i18n::action("package-commit-import"),
            ),
            PackageMode::Zotero => (
                crate::i18n::text("text.initialize-from-zotero").to_owned(),
                crate::i18n::text("package.zotero-path"),
                crate::i18n::action("package-commit-import"),
            ),
            PackageMode::Export { title, .. } => (
                crate::i18n::format_text("dynamic.package.export-saved",&[("title",format!("{title}"))]),
                "完整历史、原始附件、笔记和独立批注打包。目标须在活动文献库之外且尚不存在。",
                crate::i18n::action("package-commit-export"),
            ),
            PackageMode::RecoverDirectory => (
                "恢复独立文献目录".to_owned(),
                "从该目录的自包含清单和原件恢复，先校验；不覆盖同 ID 分歧。",
                crate::i18n::action("package-commit-recover"),
            ),
        };
        Some(
            div()
                .mx_3()
                .my_1()
                .p_2()
                .rounded_md()
                .bg(rgb(0xEEF5F8))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_col()
                .gap_1()
                .child(heading(title))
                .child(muted(detail))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.package_panel.path)),
                        )
                        .child(button("package-path-browse", crate::i18n::action("package-path-browse")).on_click(
                            cx.listener(|this, _, window, cx| {
                                if let Err(e) = this.browse_package_path(window, cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("package-path-commit", action).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.commit_package_panel(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )))
                        .child(button("package-path-cancel", crate::i18n::action("package-path-cancel")).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.package_panel.generation = this.package_panel.generation.wrapping_add(1);
                                this.package_panel.mode = None;
                                cx.notify();
                            },
                        ))),
                ),
        )
    }
    pub fn preview_revision_restore(
        &mut self,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let unit = self.selected_id()?;
        let current_manifest = self.lib()?.load(&unit)?;
        let current = current_manifest.revision;
        let previous = self.lib()?.load_revision(&unit, revision)?;
        anyhow::ensure!(revision != current, "该修订已经是当前版本");
        anyhow::ensure!(
            !current_manifest.deleted && !previous.deleted,
            "历史删除标记不可直接恢复；当前已删除文献请使用回收站活动历史恢复"
        );
        let current_digest = Sha256::digest(serde_json::to_vec(&current_manifest)?).into();
        let revision_digest = Sha256::digest(serde_json::to_vec(&previous)?).into();
        self.revision_preview = Some(RevisionPreview {
            unit,
            current,
            current_digest,
            revision,
            revision_digest,
            title: previous.title,
            attachments: previous.attachments.len(),
            notes: previous.notes.len(),
            annotations: previous.annotations.len(),
        });
        cx.notify();
        Ok(())
    }
    fn confirm_revision_restore(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self.revision_preview.clone().context("尚未审阅历史修订")?;
        anyhow::ensure!(
            self.selected_id()? == review.unit && self.guard_switch(cx),
            "文献已切换或存在草稿，请重新审阅"
        );
        self.start_job(
            "校验并恢复已审阅历史修订",
            false,
            move |lib, _| {
                let current = lib.load(&review.unit)?;
                let target = lib.load_revision(&review.unit, review.revision)?;
                let current_digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&current)?).into();
                let target_digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&target)?).into();
                anyhow::ensure!(
                    !current.deleted
                        && !target.deleted
                        && current.revision == review.current
                        && current_digest == review.current_digest
                        && target_digest == review.revision_digest,
                    "现有修订或历史身份已变化；重新审阅"
                );
                lib.restore_revision(&review.unit, review.revision)?;
                Ok(jobs::Outcome::message(
                    "已生成新的恢复修订，现有全部历史与原始附件保留。",
                ))
            },
            cx,
        )?;
        self.revision_preview = None;
        Ok(())
    }
    pub fn render_revision_preview(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.revision_preview.as_ref()?;
        if self.selected.as_ref() != Some(&review.unit) {
            return None;
        }
        Some(card().child(heading(crate::i18n::text("ui.package-ui.review-historical-restoration"))).child(muted(crate::i18n::format_text("dynamic.package.restore-review",&[("current",format!("{}",review.current)),("revision",format!("{}",review.revision)),("title",format!("{}",review.title)),("attachments",format!("{}",review.attachments)),("notes",format!("{}",review.notes)),("annotations",format!("{}",review.annotations))])))
            .child(div().flex().gap_1()
              .child(button("confirm-history-restore",crate::i18n::action("confirm-history-restore")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.confirm_revision_restore(cx){this.report(Err(e),"");}cx.notify();})))
              .child(button("cancel-history-restore",crate::i18n::action("cancel-history-restore")).on_click(cx.listener(|this,_,_,cx|{this.revision_preview=None;cx.notify();})))))
    }
}
