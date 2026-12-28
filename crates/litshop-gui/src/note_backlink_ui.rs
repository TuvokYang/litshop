//! Local typed citation picker and reverse-reference panel. The scanner runs
//! off the GUI thread with the ordinary library writer lock; no MCP/remote
//! exposure. Clicking a hit re-verifies exact saved note bytes/occurrence.
use super::*;
use gpui::AnyElement;
use litshop_core::{NoteBacklink, NoteBacklinkPage, NoteBacklinkQuery, NoteLinkTarget};

pub struct BacklinkView {
    pub query: NoteBacklinkQuery,
    pub page: NoteBacklinkPage,
    pub draft_was_visible: bool,
}
impl Workbench {
    fn run_note_backlinks(
        &mut self,
        query: NoteBacklinkQuery,
        draft_was_visible: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.start_job(
            crate::i18n::text("reader-label.backlink.scan-job"),
            false,
            move |lib, control| {
                control.report(
                    crate::i18n::text("reader-label.backlink.scan-progress"),
                );
                let page = lib.note_backlinks(&query)?;
                let message = crate::i18n::format_text("dynamic.backlink.scan",&[("hits",format!("{}",page.hits.len())),("items",format!("{}",page.scanned_units)),("notes",format!("{}",page.scanned_notes)),("status",format!("{}",if page.scan_complete {
                        crate::i18n::text("reader-label.backlink.scan-complete")
                    } else if page.next.is_some() {
                        crate::i18n::text("reader-label.backlink.scan-next")
                    } else {
                        crate::i18n::text("reader-label.backlink.scan-incomplete")
                    }))]);
                Ok(jobs::Outcome {
                    message,
                    note_backlinks: Some(BacklinkView {
                        query,
                        page,
                        draft_was_visible,
                    }),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn open_note_backlinks(
        &mut self,
        target: NoteLinkTarget,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let draft_was_visible = self
            .note_backlink_view
            .as_ref()
            .map_or(self.rich_visible, |v| v.draft_was_visible);
        self.run_note_backlinks(
            NoteBacklinkQuery {
                target,
                after: None,
                limit: 24,
            },
            draft_was_visible,
            cx,
        )
    }
    fn next_note_backlinks(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let view = self
            .note_backlink_view
            .as_ref()
            .context("尚无反向引用结果")?;
        let mut query = view.query.clone();
        query.after = Some(view.page.next.clone().context("没有下一页")?);
        let draft = view.draft_was_visible;
        self.run_note_backlinks(query, draft, cx)
    }
    fn restart_note_backlinks(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let view = self
            .note_backlink_view
            .as_ref()
            .context("尚无反向引用结果")?;
        let mut query = view.query.clone();
        query.after = None;
        let draft = view.draft_was_visible;
        self.run_note_backlinks(query, draft, cx)
    }
    fn open_backlink_hit(&mut self, hit: NoteBacklink, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            crate::i18n::text("reader-label.backlink.open-job"),
            false,
            move |lib, _| {
                let raw = lib.verify_note_backlink(&hit)?;
                let source = rich_ui::NoteSourceView::from_verified_backlink(&hit, raw)?;
                Ok(jobs::Outcome {
                    note_source: Some(source),
                    message: crate::i18n::text("reader-label.backlink.verified-result").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn close_note_backlinks(&mut self) {
        if let Some(v) = self.note_backlink_view.take() {
            self.rich_visible = v.draft_was_visible && self.rich_note.is_some();
        }
        self.note_source_view = None;
    }
    fn rebuild_backlinks_and_query(&mut self,cx:&mut Context<Self>)->Result<()> {
        let v=self.note_backlink_view.as_ref().context("尚无反向引用结果")?;
        let mut query=v.query.clone();query.after=None;let draft_was_visible=v.draft_was_visible;
        self.start_job(crate::i18n::text("reader-label.backlink.rebuild-job"),false,move|lib,_|{
            let report=lib.rebuild_note_backlink_index()?;
            let page=lib.note_backlinks(&query)?;
            Ok(jobs::Outcome{
                message:crate::i18n::format_text("dynamic.backlink.index",&[("state",format!("{}",if report.complete{crate::i18n::text("reader-label.backlink.ready")}else{crate::i18n::text("reader-label.backlink.partial")})),("items",format!("{}",report.units)),("notes",format!("{}",report.notes)),("edges",format!("{}",report.edges)),("hits",format!("{}",page.hits.len()))]),
                note_backlinks:Some(BacklinkView{query,page,draft_was_visible}),skip_refresh:true,..Default::default()
            })
        },cx)
    }
    pub fn render_note_backlinks(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.note_backlink_view.as_ref().expect("backlink view");
        let status = if v.page.scan_complete {
            crate::i18n::text("reader-label.backlink.segment-complete")
        } else if v.page.next.is_some() {
            crate::i18n::text("reader-label.backlink.segment-partial")
        } else {
            crate::i18n::text("reader-label.backlink.segment-incomplete")
        };
        div().id("note-backlinks-panel").flex_1().min_w_0().h_full().overflow_y_scroll().p_4().flex().flex_col().gap_2()
            .child(heading(crate::i18n::text("ui.note-backlink-ui.backlinks-verified-structured-notes")))
            .child(muted(crate::i18n::format_text("dynamic.backlink.results",&[("count",format!("{}",v.page.hits.len())),("method",format!("{}",if v.page.indexed{crate::i18n::text("reader-label.backlink.index-verified")}else{crate::i18n::text("reader-label.backlink.source-verified")})),("status",format!("{}",status))])))
            .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.backlink.target",&[("id",format!("{}",v.query.target.unit_id)),("status",format!("{}",v.page.target_unit_status))]))))
            .child(muted(crate::i18n::text("ui.note-backlink-ui.plain-text-ordinary-markdown-links-and-unparsed-plugin-content-do-not-co")))
            .child(div().flex().flex_wrap().gap_1()
                .child(button("close-note-backlinks",crate::i18n::action("close-note-backlinks")).on_click(cx.listener(|this,_,_,cx|{if this.job.is_none(){this.close_note_backlinks();cx.notify();}})))
                .children((!v.page.indexed).then(||crate::design_system::action("rebuild-note-backlink-index","refresh",crate::i18n::action("rebuild-note-backlink-index"),true).on_click(cx.listener(|this,_,_,cx|{let r=this.rebuild_backlinks_and_query(cx);this.report(r,crate::i18n::text("status.rebuilding"));cx.notify();}))))
                .child(button("restart-note-backlinks",crate::i18n::action("restart-note-backlinks")).on_click(cx.listener(|this,_,_,cx|{let r=this.restart_note_backlinks(cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();})))
                .children(v.page.next.is_some().then(||button("next-note-backlinks",crate::i18n::action("next-note-backlinks")).on_click(cx.listener(|this,_,_,cx|{let r=this.next_note_backlinks(cx);this.report(r,crate::i18n::text("status.continuing-scan"));cx.notify();})))))
            .children(v.page.warnings.iter().map(|w|muted(w.clone())))
            .children(v.page.hits.iter().enumerate().map(|(i,h)|{
                let hit=h.clone();
                let source=serde_json::from_value::<litshop_pdf::notes::SourceLink>(h.source_link.clone()).ok();
                let label=source.map(|s|s.label).unwrap_or_else(||"来源定位器（保留 JSON）".into());
                card().child(heading(h.source_note_title.clone()))
                    .child(muted(crate::i18n::format_text("dynamic.backlink.note-occurrence",&[("revision",format!("{}",h.source_note_revision)),("occurrence",format!("{}",h.occurrence+1))])))
                    .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.backlink.source",&[("id",format!("{}",h.source_unit_id)),("revision",format!("{}",h.source_unit_revision)),("note",format!("{}",h.source_note_id)),("block",format!("{}",h.source_block_id))]))))
                    .child(muted(label.chars().take(512).collect::<String>()))
                    .child(button(("open-backlink",i),crate::i18n::action("open-backlink")).on_click(cx.listener(move|this,_,_,cx|{let r=this.open_backlink_hit(hit.clone(),cx);this.report(r,crate::i18n::text("status.verifying-source-block"));cx.notify();})))
            })).into_any_element()
    }
    pub fn open_citation_picker(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.rich_note.is_some() && self.rich_visible && self.job.is_none(),
            "请先打开可编辑的结构化笔记"
        );
        self.note_citation_picker = true;
        self.note_citation_offset = 0;
        cx.notify();
        Ok(())
    }
    pub fn render_citation_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut seen = std::collections::BTreeSet::new();
        let rows: Vec<(String, String)> = if let Some(hits) = &self.search_hits {
            hits.iter()
                .filter(|h| seen.insert(h.item_id.clone()))
                .map(|h| (h.item_id.clone(), h.title.clone()))
                .collect()
        } else {
            self.rows.clone()
        };
        let start = self.note_citation_offset.min(rows.len().saturating_sub(1)) / 100 * 100;
        let end = (start + 100).min(rows.len());
        div().id("note-citation-picker").flex_1().min_w_0().h_full().overflow_y_scroll().p_4().flex().flex_col().gap_2()
            .child(heading(crate::i18n::text("ui.note-backlink-ui.insert-inline-source-citation")))
            .child(muted(crate::i18n::text("ui.note-backlink-ui.use-search-collections-and-pagination-on-the-left-to-choose-a-result-her")))
            .child(button("close-citation-picker",crate::i18n::action("close-citation-picker")).on_click(cx.listener(|this,_,_,cx|{this.note_citation_picker=false;cx.notify();})))
            .child(muted(crate::i18n::format_text("dynamic.backlink.range",&[("start",format!("{}",if rows.is_empty(){0}else{start+1})),("end",format!("{}",end)),("total",format!("{}",rows.len()))])))
            .child(div().flex().gap_1().children((start>0).then(||button("citation-picker-prev",crate::i18n::action("citation-picker-prev")).on_click(cx.listener(move|this,_,_,cx|{this.note_citation_offset=start.saturating_sub(100);cx.notify();})))).children((end<rows.len()).then(||button("citation-picker-next",crate::i18n::action("citation-picker-next")).on_click(cx.listener(move|this,_,_,cx|{this.note_citation_offset=end;cx.notify();})))))
            .children(rows.iter().skip(start).take(100).enumerate().map(|(i,(id,title))|{
                let unit=id.clone();
                let expected_title=title.clone();
                // Selected stable ID is re-read against authoritative current
                // manifest on click; never rely on the list's cached title.
                card().child(title.clone()).child(muted(unit.clone())).child(button(("insert-note-citation",i),crate::i18n::action("insert-note-citation")).on_click(cx.listener(move|this,_,window,cx|{
                    let r=this.insert_unit_citation(&unit,&expected_title,window,cx);
                    if r.is_ok(){this.note_citation_picker=false;}
                    this.report(r,crate::i18n::text("status.inline-source-citation-inserted-draft-not-yet-saved"));
                    cx.notify();
                })))
            })).into_any_element()
    }
}
