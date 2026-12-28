//! Explicit local tombstone navigation, separate from the active library.
//! Historical restoration is reviewed against both immutable manifest identities.
use super::*;
use gpui::AnyElement;
use sha2::{Digest, Sha256};

const PAGE_SIZE: usize = 100;
const HISTORY_COUNT: usize = 20;
#[derive(Clone)]
pub(super) struct RevisionSummary {
    revision: u64,
    title: String,
    deleted: bool,
    attachments: usize,
    notes: usize,
    annotations: usize,
    corrections: usize,
}
impl From<&UnitManifest> for RevisionSummary {
    fn from(m: &UnitManifest) -> Self {
        Self {
            revision: m.revision,
            title: m.title.clone(),
            deleted: m.deleted,
            attachments: m.attachments.len(),
            notes: m.notes.len(),
            annotations: m.annotations.len(),
            corrections: m.ocr_corrections.len(),
        }
    }
}
fn manifest_digest(m: &UnitManifest) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(m)?).into())
}
fn binding(m: &UnitManifest) -> Result<(u64, [u8; 32])> {
    Ok((m.revision, manifest_digest(m)?))
}
#[derive(Clone)]
pub(super) struct TrashTarget {
    id: String,
    tombstone: RevisionSummary,
    history: Vec<RevisionSummary>,
}
#[derive(Clone)]
pub(super) struct RestoreReview {
    id: String,
    tombstone: (u64, [u8; 32]),
    revision: (u64, [u8; 32]),
    summary: RevisionSummary,
}
#[derive(Clone)]
pub(super) struct DeleteReview {
    id: String,
    revision: (u64, [u8; 32]),
    summary: RevisionSummary,
}
pub(super) struct PageUpdate {
    pub page: litshop_core::DeletedItemPage,
    pub append: bool,
}
pub(super) struct TrashUi {
    pub open: bool,
    rows: Vec<litshop_core::ItemSummary>,
    next: Option<String>,
    target: Option<TrashTarget>,
    review: Option<RestoreReview>,
    pub delete_review: Option<DeleteReview>,
    revision_input: Entity<InputState>,
}
impl TrashUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        Self {
            open: false,
            rows: vec![],
            next: None,
            target: None,
            review: None,
            delete_review: None,
            revision_input: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.trash-ui.another-historical-revision-number"))),
        }
    }
    pub(super) fn close(&mut self) {
        self.open = false;
        self.target = None;
        self.review = None;
        self.delete_review = None;
        self.rows.clear();
        self.next = None;
    }
    pub(super) fn apply_page(&mut self, update: PageUpdate) {
        if !update.append {
            self.rows.clear();
            self.target = None;
            self.review = None;
        }
        self.open = true;
        self.rows.extend(update.page.items);
        self.next = update.page.next;
    }
    pub(super) fn apply_target(&mut self, target: TrashTarget) {
        self.target = Some(target);
        self.review = None;
    }
    pub(super) fn apply_review(&mut self, review: RestoreReview) {
        self.review = Some(review);
    }
    pub(super) fn invalidate_review(&mut self) {
        self.review = None;
        self.delete_review = None;
    }
}
fn inspect_target(lib: &Library, id: &str, expected: u64) -> Result<TrashTarget> {
    let current = lib.load(id)?;
    anyhow::ensure!(
        current.deleted && current.revision == expected,
        "当前删除标记已变化，请刷新回收站"
    );
    let mut history = Vec::new();
    // Bound history materialization; older live revisions remain explicitly addressable.
    for r in (1..expected).rev().take(HISTORY_COUNT) {
        let revision = lib.load_revision(id, r)?;
        history.push(RevisionSummary::from(&revision));
    }
    Ok(TrashTarget {
        id: id.into(),
        tombstone: RevisionSummary::from(&current),
        history,
    })
}
fn summary(s: &RevisionSummary) -> String {
    format!(
        "修订 {} · {} · {} 原附件 / {} 笔记 / {} 批注 / {} 人工页修正",
        s.revision, s.title, s.attachments, s.notes, s.annotations, s.corrections
    )
}
impl Workbench {
    pub(super) fn open_trash(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
        self.close_active_view();
        self.stable_org.active_saved = None;
        self.services.open = false;
        self.organization.management = false;
        self.rich_visible = false;
        self.trash.close();
        self.load_trash_page(false, cx)
    }
    fn load_trash_page(&mut self, append: bool, cx: &mut Context<Self>) -> Result<()> {
        let cursor = if append {
            Some(self.trash.next.clone().context("没有下一页已删除文献")?)
        } else {
            None
        };
        self.start_job(
            "读取已删除文献的独立历史入口（只读）",
            false,
            move |lib, _| {
                let page = lib.list_deleted_page(cursor.as_deref(), PAGE_SIZE)?;
                Ok(jobs::Outcome {
                    message: format!(
                        "本页读取 {} 项已删除文献；不修改文献或远端。",
                        page.items.len()
                    ),
                    trash_page: Some(PageUpdate { page, append }),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.trash.open = true;
        Ok(())
    }
    fn select_trash(&mut self, id: String, expected: u64, cx: &mut Context<Self>) -> Result<()> {
        self.trash.review = None;
        self.start_job(
            "读取当前删除标记及最近保留历史（只读）",
            false,
            move |lib, _| {
                let target = inspect_target(lib, &id, expected)?;
                Ok(jobs::Outcome {
                    message: "已读取删除标记及历史；先审阅一个活动历史修订，未执行恢复。".into(),
                    trash_target: Some(target),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn review_trash_revision(&mut self, revision: u64, cx: &mut Context<Self>) -> Result<()> {
        let target = self.trash.target.clone().context("先选择已删除文献")?;
        self.trash.review = None;
        self.start_job(
            "验证原件和全部保留历史，审阅恢复候选（只读）",
            false,
            move |lib, _| {
                let current = lib.load(&target.id)?;
                anyhow::ensure!(
                    current.deleted && current.revision == target.tombstone.revision,
                    "删除标记已变化，请刷新回收站"
                );
                anyhow::ensure!(
                    revision > 0 && revision < current.revision,
                    "请选择较早的活动历史修订"
                );
                lib.verify_unit(&target.id)?;
                let previous = lib.load_revision(&target.id, revision)?;
                anyhow::ensure!(
                    !previous.deleted,
                    "所选历史本身为删除标记；请选择活动历史修订"
                );
                let review = RestoreReview {
                    id: target.id,
                    tombstone: binding(&current)?,
                    revision: binding(&previous)?,
                    summary: RevisionSummary::from(&previous),
                };
                Ok(jobs::Outcome {
                    message: "所有保留原件与历史已核验；等待明确确认恢复。".into(),
                    trash_review: Some(review),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn confirm_trash_restore(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.trash.open && self.guard_switch(cx),
            "先处理草稿或后台任务"
        );
        let review = self.trash.review.clone().context("请先审阅活动历史修订")?;
        anyhow::ensure!(
            self.trash
                .target
                .as_ref()
                .is_some_and(|t| t.id == review.id),
            "当前回收站选择已变化"
        );
        self.start_job(
            "重新核验删除标记及候选，生成新的活动修订",
            false,
            move |lib, _| {
                let current = lib.load(&review.id)?;
                let previous = lib.load_revision(&review.id, review.revision.0)?;
                anyhow::ensure!(
                    current.deleted
                        && !previous.deleted
                        && binding(&current)? == review.tombstone
                        && binding(&previous)? == review.revision,
                    "删除标记或历史身份已变化；拒绝旧审阅，重新选择"
                );
                lib.restore_revision(&review.id, review.revision.0)?;
                let restored = lib.load(&review.id)?;
                anyhow::ensure!(
                    !restored.deleted && restored.revision > current.revision,
                    "活动恢复后置核验失败"
                );
                Ok(jobs::Outcome {
                    message: format!(
                        "恢复为新的活动修订 {}；旧历史与原件保留。此为本地恢复，须另行审阅同步。",
                        restored.revision
                    ),
                    selected: Some(review.id),
                    index_changed: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn review_delete_unit(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理草稿");
        let id = self.selected_id()?;
        let current = self.lib()?.load(&id)?;
        anyhow::ensure!(!current.deleted, "文献已经移入回收站");
        self.trash.delete_review = Some(DeleteReview {
            id,
            revision: binding(&current)?,
            summary: RevisionSummary::from(&current),
        });
        cx.notify();
        Ok(())
    }
    fn confirm_delete_unit(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理草稿");
        let review = self
            .trash
            .delete_review
            .clone()
            .context("请先审阅删除范围")?;
        anyhow::ensure!(self.selected_id()? == review.id, "当前选择已变化");
        self.start_job(
            "创建本地删除标记；保留原始附件与历史",
            false,
            move |lib, _| {
                let current = lib.load(&review.id)?;
                anyhow::ensure!(
                    !current.deleted && binding(&current)? == review.revision,
                    "当前修订已变化；重新审阅删除"
                );
                lib.delete(&review.id)?;
                let tombstone = lib.load(&review.id)?;
                anyhow::ensure!(
                    tombstone.deleted && tombstone.revision > current.revision,
                    "删除标记未核验"
                );
                // A post-delete UI read failure must not report that deletion did not happen.
                // Leave the newly committed tombstone visible by exact identity even if a
                // later history/page refresh reports an independent problem.
                let target =
                    inspect_target(lib, &review.id, tombstone.revision).unwrap_or_else(|_| {
                        TrashTarget {
                            id: review.id.clone(),
                            tombstone: RevisionSummary::from(&tombstone),
                            history: vec![],
                        }
                    });
                let page = lib
                    .list_deleted_page(None, PAGE_SIZE)
                    .ok()
                    .map(|page| PageUpdate {
                        page,
                        append: false,
                    });
                Ok(jobs::Outcome {
                    message: format!(
                        "已创建删除标记修订 {}；原件及历史保留。不会自动推送到远端。",
                        tombstone.revision
                    ),
                    trash_page: page,
                    trash_target: Some(target),
                    trash_deleted: Some(review.id),
                    index_changed: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn render_delete_review(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.trash.delete_review.as_ref()?;
        if self.selected.as_ref() != Some(&review.id)
            || self
                .item
                .as_ref()
                .is_none_or(|m| m.deleted || m.revision != review.revision.0)
        {
            return None;
        }
        Some(card().bg(rgb(0xFFF6D9)).child(heading(crate::i18n::text("ui.trash-ui.review-moving-to-trash")))
            .child(muted(summary(&review.summary)))
            .child(muted(crate::i18n::text("ui.trash-ui.create-only-a-local-deletion-marker-remove-from-active-lists-and-normal-")))
            .child(div().flex().gap_2()
                .child(button("trash-cancel-delete",crate::i18n::action("trash-cancel-delete")).on_click(cx.listener(|this,_,_,cx|{this.trash.delete_review=None;cx.notify();})))
                .child(button("trash-confirm-delete",crate::i18n::action("trash-confirm-delete")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.confirm_delete_unit(cx){this.report(Err(e),"");}cx.notify();})))))
    }
    pub(super) fn render_trash(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.trash;
        let busy = self.job.is_some();
        div().id("trash-panel").flex_1().h_full().min_w_0().overflow_y_scroll().p_4().flex().flex_col().gap_3()
            .child(heading(crate::i18n::text("ui.trash-ui.trash-history-retained")))
            .child(muted(crate::i18n::text("ui.trash-ui.deletion-markers-and-historical-originals-stay-within-literature-units-n")))
            .child(div().flex().gap_2()
                .child(button("trash-close",crate::i18n::action("trash-close")).on_click(cx.listener(|this,_,_,cx|{if this.job.is_none(){this.trash.close();}cx.notify();})))
                .children((!busy).then(||button("trash-refresh",crate::i18n::action("trash-refresh")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.load_trash_page(false,cx){this.report(Err(e),"");}cx.notify();}))))
                .children((!busy&&t.next.is_some()).then(||button("trash-more",crate::i18n::action("trash-more")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.load_trash_page(true,cx){this.report(Err(e),"");}cx.notify();})))))
            .child(muted(crate::i18n::format_text("dynamic.trash.loaded",&[("count",format!("{}",t.rows.len()))])))
            .children((t.rows.is_empty()&&!busy&&t.target.is_none()).then(||muted(crate::i18n::text("ui.trash-ui.no-deleted-items-on-this-page"))))
            .child(uniform_list("trash-list",t.rows.len(),cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                range.filter_map(|i|this.trash.rows.get(i).cloned().map(|r|{
                    let id=r.id.clone();
                    div().h(px(54.)).flex().items_center().gap_1()
                        .child(button(("trash-row",i),crate::i18n::data(format!("{} · {} {}",r.title,crate::i18n::text("text-delete-revision"),r.revision))).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.select_trash(id.clone(),r.revision,cx){this.report(Err(e),"");}cx.notify();})))
                        .child(muted(r.id))
                })).collect::<Vec<_>>()
            })).h(px((t.rows.len().max(1).min(6)*54) as f32)))
            .children(t.target.as_ref().map(|target|{
                let history=target.history.clone();
                card().child(heading(target.tombstone.title.clone())).child(muted(crate::i18n::format_text("dynamic.trash.current",&[("id",format!("{}",target.id))])))
                    .child(muted(summary(&target.tombstone)))
                    .child(heading(crate::i18n::text("ui.trash-ui.most-recent-retained-revisions-up-to-20")))
                    .children(history.into_iter().map(|h|{
                        let revision=h.revision;
                        div().flex().items_center().gap_2()
                            .child(div().flex_1().child(muted(summary(&h))))
                            .children((!h.deleted&&!busy).then(||button(SharedString::from(format!("trash-review-revision-{revision}")),crate::i18n::action("trash-review-revision")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.review_trash_revision(revision,cx){this.report(Err(e),"");}cx.notify();}))))
                            .children(h.deleted.then(||muted(crate::i18n::text("ui.trash-ui.historical-deletion-marker-cannot-restore-directly"))))
                    }))
                    .child(div().flex().gap_1().items_center().child(div().flex_1().child(Input::new(&t.revision_input)))
                        .children((!busy).then(||button("trash-review-older",crate::i18n::action("trash-review-older")).on_click(cx.listener(|this,_,_,cx|{
                            let result=this.trash.revision_input.read(cx).value().trim().parse::<u64>().context("请输入有效历史修订号").and_then(|r|this.review_trash_revision(r,cx));if let Err(e)=result{this.report(Err(e),"");}cx.notify();
                        })))))
            }))
            .children(t.review.as_ref().map(|review|{
                card().bg(rgb(0xFFF6D9)).child(heading(crate::i18n::text("ui.trash-ui.confirm-restoration-as-a-new-active-item")))
                    .child(muted(crate::i18n::format_text("dynamic.trash.restore-review",&[("current",format!("{}",review.tombstone.0)),("history",format!("{}",review.revision.0))])))
                    .child(muted(summary(&review.summary)))
                    .child(muted(crate::i18n::text("ui.trash-ui.restore-only-a-new-active-revision-of-this-item-later-history-remains-in")))
                    .child(div().flex().gap_2()
                        .child(button("trash-cancel-restore",crate::i18n::action("trash-cancel-restore")).on_click(cx.listener(|this,_,_,cx|{this.trash.review=None;cx.notify();})))
                        .children((!busy).then(||button("trash-confirm-restore",crate::i18n::action("trash-confirm-restore")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.confirm_trash_restore(cx){this.report(Err(e),"");}cx.notify();})))))
            })).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trash_review_only_reads_verified_active_history() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let mut lib = Library::open(temporary.path())?;
        let id = lib.create("Synthetic history")?;
        lib.add_note(&id, "previous note")?;
        let before = lib.load(&id)?;
        assert!(!before.deleted);
        lib.delete(&id)?;
        let tombstone = lib.load(&id)?;
        assert!(tombstone.deleted);
        let page = lib.list_deleted_page(None, 100)?;
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, id);
        let inspect = inspect_target(&lib, &id, tombstone.revision)?;
        assert_eq!(inspect.tombstone.revision, tombstone.revision);
        assert!(
            inspect
                .history
                .iter()
                .any(|r| r.revision == before.revision && !r.deleted && r.notes == 1)
        );
        assert!(inspect_target(&lib, &id, before.revision).is_err());
        let original = tombstone.clone();
        assert_eq!(binding(&lib.load(&id)?)?, binding(&original)?);
        lib.restore_revision(&id, before.revision)?;
        let restored = lib.load(&id)?;
        assert!(!restored.deleted && restored.revision > tombstone.revision);
        assert_eq!(restored.notes, before.notes);
        assert!(inspect_target(&lib, &id, tombstone.revision).is_err());
        assert!(lib.list_deleted_page(None, 100)?.items.is_empty());
        lib.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn same_revision_changed_identity_invalidates_review() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let mut lib = Library::open(temporary.path())?;
        let id = lib.create("Synthetic identity")?;
        let old = lib.load(&id)?;
        let mut changed = old.clone();
        changed.title = "Different branch state".into();
        assert_eq!(old.revision, changed.revision);
        assert_ne!(binding(&old)?, binding(&changed)?);
        Ok(())
    }
}
