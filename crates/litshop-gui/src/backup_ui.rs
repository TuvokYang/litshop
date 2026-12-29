use super::*;
fn restore_summary(report: &litshop_core::LibraryRestoreReport) -> String {
    format!(
        "恢复安装/推进 {} · 未变化 {} · 文献冲突 {} · 本地独有 {} · 组织恢复 {} · {}",
        report.installed_or_advanced.len(),
        report.unchanged.len(),
        report.conflicts.len(),
        report.local_only.len(),
        report.organization_restored,
        report
            .organization_conflict
            .as_ref()
            .map(|e| crate::i18n::format_text("dynamic.backup.organization-conflict",&[("error",format!("{e}"))]))
            .unwrap_or_else(|| "无组织冲突".into())
    )
}
impl Workbench {
    fn export_library_backup(&mut self, window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        let request=crate::file_picker::Request::save().title(crate::i18n::text("dialog.backup-ui.choose-a-new-nonexistent-directory-for-the-complete-library-backu")).name("Library-backup.litbackup");
        self.pick_path(request,window,cx,|this,dest,_,cx|this.export_library_backup_at(dest,cx))
    }
    fn export_library_backup_at(&mut self,dest:PathBuf,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(!dest.exists(), "请选择尚不存在的备份目录；拒绝覆盖");
        self.start_job(
            "导出并校验完整文献库备份（不含设备密钥）",
            false,
            move |lib, _| {
                let catalog = lib.export_library_snapshot(&dest)?;
                litshop_core::verify_library_snapshot(&dest)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.backup.exported",&[("count",format!("{}",catalog.units.len()))]),
                    service_output: Some(format!(
                        "备份目录：{}\\n目录 ID：{}\\n文献单元 {} · 组织历史文件 {}",
                        crate::path_display::visible_path(&dest),
                        catalog.snapshot_id,
                        catalog.units.len(),
                        catalog.organization.len()
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn verify_library_backup(&mut self,window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        let request=crate::file_picker::Request::folder().title(crate::i18n::text("dialog.backup-ui.choose-an-existing-backup-directory"));
        self.pick_path(request,window,cx,|this,path,_,cx|this.verify_library_backup_at(path,cx))
    }
    fn verify_library_backup_at(&mut self,path:PathBuf,cx:&mut Context<Self>)->Result<()> {
        self.start_job(
            "验证完整文献库备份文件与组织历史",
            false,
            move |_, _| {
                let catalog = litshop_core::verify_library_snapshot(&path)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.backup.verified",&[("count",format!("{}",catalog.units.len()))]),
                    service_output: Some(format!(
                        "目录 ID：{}\\n组织历史文件：{}",
                        catalog.snapshot_id,
                        catalog.organization.len()
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn restore_library_backup(&mut self, new_library: bool, window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
        let request=crate::file_picker::Request::folder().title(crate::i18n::text("dialog.backup-ui.choose-the-saved-complete-library-backup-directory"));
        self.pick_path(request,window,cx,move|this,path,window,cx|{
            anyhow::ensure!(this.guard_switch(cx), "先保存或取消当前草稿");
            if new_library {
                let request=crate::file_picker::Request::save().title(crate::i18n::text("dialog.backup-ui.choose-a-new-independent-library-directory-that-does-not-yet-exis")).name("Recovered-library");
                this.pick_path(request,window,cx,move|this,dest,_,cx|this.restore_library_backup_at(path,Some(dest),cx))
            }else{this.restore_library_backup_at(path,None,cx)}
        })
    }
    fn restore_library_backup_at(&mut self,path:PathBuf,dest:Option<PathBuf>,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
        let new_library=dest.is_some();
        if let Some(dest)=dest.as_ref(){
            anyhow::ensure!(!dest.exists(), "目标路径已存在；选择全新目录");
            let parent = dest
                .parent()
                .context("目标目录缺少父路径")?
                .canonicalize()?;
            anyhow::ensure!(
                !parent.starts_with(self.root.canonicalize()?)
                    && !parent.starts_with(path.canonicalize()?),
                "恢复新库的目标不得位于现有库或备份内部"
            );
        }
        if MessageDialog::new().set_title(if new_library{"恢复到全新库？"}else{"将备份历史恢复到现有库？"}).set_description(crate::i18n::text("dialog.backup-ui.after-verifying-the-full-backup-recovery-may-advance-units-and-or")).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            "验证并恢复完整库备份",
            false,
            move |lib, _| {
                let report = if let Some(dest) = dest.as_ref() {
                    Library::restore_snapshot_new(&path, dest)?
                } else {
                    lib.restore_snapshot_into(&path)?
                };
                let summary = restore_summary(&report);
                let conflict =
                    !report.conflicts.is_empty() || report.organization_conflict.is_some();
                let output = format!(
                    "{}\\n{}",
                    dest.as_ref()
                        .map(|p| crate::i18n::format_text("dynamic.backup.new-library",&[("path",crate::path_display::visible_path(p))]))
                        .unwrap_or_default(),
                    serde_json::to_string_pretty(&report)?
                );
                Ok(jobs::Outcome {
                    message: if conflict {
                        crate::i18n::format_text("dynamic.backup.restore-conflicts",&[("summary",format!("{summary}"))])
                    } else {
                        summary
                    },
                    service_output: Some(output),
                    skip_refresh: new_library,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn library_backup_card(&self, cx: &mut Context<Self>) -> Div {
        crate::services_ui::pref_group(crate::i18n::text("text.local-backup"))
          
          .child(div().flex().flex_wrap().gap_2()
             .child(crate::services_ui::pref_button("library-backup-export",crate::i18n::action("library-backup-export")).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.export_library_backup(window,cx){this.report(Err(e),"");}cx.notify();})))
             .child(crate::services_ui::pref_button("library-backup-verify",crate::i18n::action("library-backup-verify")).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.verify_library_backup(window,cx){this.report(Err(e),"");}cx.notify();}))))
          .child(div().flex().items_center().flex_wrap().gap_2().child(muted(crate::i18n::text("backup-restore-destination")))
             .child(crate::services_ui::pref_button("library-backup-new",crate::i18n::action("library-backup-new")).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.restore_library_backup(true,window,cx){this.report(Err(e),"");}cx.notify();})))
             .child(crate::services_ui::pref_button("library-backup-merge",crate::i18n::action("library-backup-merge")).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.restore_library_backup(false,window,cx){this.report(Err(e),"");}cx.notify();}))))
    }
}
