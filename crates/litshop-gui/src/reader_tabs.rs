//! Lightweight native tabs: inactive tabs retain cursor/source identity, not
//! PDF bitmaps or live media decoders. Every activation revalidates immutable
//! version and runs the same native viewer path as ordinary attachment opening.
use super::*;
const MAX_TABS: usize = 32;
const MAX_HISTORY: usize = 128;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    Pdf {
        delta: Option<String>,
        page: u32,
        zoom: u32,
        offset_milli:u16,
    },
    Publication {
        epub: bool,
        chapter: u32,
        offset: usize,
        fragment: Option<String>,
    },
    Media {
        time_ms: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub unit: String,
    pub attachment: String,
    pub version: u64,
    pub title: String,
    pub cursor: Cursor,
}
impl Location {
    pub fn key(&self) -> String {
        let mode = match &self.cursor {
            Cursor::Pdf { delta, .. } => format!("pdf:{}", delta.as_deref().unwrap_or("original")),
            Cursor::Publication { epub, .. } => format!("publication:{epub}"),
            Cursor::Media { .. } => "media".into(),
        };
        format!("{}:{}:{}:{mode}", self.unit, self.attachment, self.version)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryMode {
    Normal,
    Back,
    Forward,
}
#[derive(Default)]
pub struct Tabs {
    pub items: Vec<Location>,
    pub active: Option<String>,
    back: Vec<Location>,
    forward: Vec<Location>,
    pending_previous: Option<Location>,
    pending_mode: Option<HistoryMode>,
    pub pending_location: Option<Location>,
}
impl Tabs {
    fn record(&mut self, location: Location) {
        let key = location.key();
        if let Some(existing) = self.items.iter_mut().find(|v| v.key() == key) {
            *existing = location.clone();
        } else {
            if self.items.len() >= MAX_TABS {
                return;
            }
            self.items.push(location.clone());
        }
        self.active = Some(key);
    }
    fn commit(&mut self, location: Location) {
        let old = self.pending_previous.take().filter(|r| r != &location);
        match self.pending_mode.take().unwrap_or(HistoryMode::Normal) {
            HistoryMode::Normal => {
                if let Some(old) = old {
                    self.back.push(old);
                    self.forward.clear();
                }
            }
            HistoryMode::Back => {
                self.back.pop();
                if let Some(old) = old {
                    self.forward.push(old);
                }
            }
            HistoryMode::Forward => {
                self.forward.pop();
                if let Some(old) = old {
                    self.back.push(old);
                }
            }
        }
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        if self.forward.len() > MAX_HISTORY {
            self.forward.remove(0);
        }
        self.pending_location = None;
        self.record(location);
    }
    pub fn abort(&mut self) {
        self.pending_previous = None;
        self.pending_mode = None;
        self.pending_location = None;
    }
}
impl Workbench {
    pub fn current_location(&self) -> Option<Location> {
        if let Some(r)=self.reader.as_ref(){
            let visible=if r.viewport_source.is_some(){(r.list.logical_scroll_top().item_ix as u32+1).min(r.pages)}else{r.page};
            let fraction=(f32::from(r.list.logical_scroll_top().offset_in_item)/r.page_size(visible).1.max(1.)).clamp(0.,1.);
            let title=self.item.as_ref().filter(|m|m.id==r.source.unit_id).map(|m|m.title.clone()).unwrap_or_else(||r.source.display_name.clone());
            return Some(Location {
                unit: r.source.unit_id.clone(),
                attachment: r.source.attachment_id.clone(),
                version: r.source.attachment_version,
                title,
                cursor: Cursor::Pdf {
                    delta: r.source.delta_id.clone(),
                    page: visible,
                    zoom: r.zoom_percent,
                    offset_milli:(fraction*1000.).round() as u16,
                },
            });
        }
        if let Some(p) = self.publication.as_ref() {
            return Some(Location {
                unit: p.unit_id.clone(),
                attachment: p.attachment_id.clone(),
                version: p.version,
                title: p.name.clone(),
                cursor: Cursor::Publication {
                    epub: p.epub,
                    chapter: p.page,
                    offset: p.offset,
                    fragment: p.current_fragment(),
                },
            });
        }
        self.media.as_ref().map(|m| m.location())
    }
    pub fn remember_reader_tab(&mut self) {
        if let Some(location) = self.current_location() {
            self.tabs.record(location);
        }
    }
    pub fn prepare_reader_open(&mut self, unit: &str, attachment: &str, part: &str) -> Result<()> {
        // Enforce a bounded cursor table. Never silently evict a user's tab.
        let existing = self
            .tabs
            .items
            .iter()
            .any(|t| t.unit == unit && t.attachment == attachment && t.key().ends_with(part));
        anyhow::ensure!(
            self.tabs.items.len() < MAX_TABS || existing,
            "阅读标签已达 32 个，请先关闭一个标签"
        );
        self.remember_reader_tab();
        if self.tabs.pending_mode.is_none() {
            self.tabs.pending_previous = self.current_location();
            self.tabs.pending_mode = Some(HistoryMode::Normal);
        }
        Ok(())
    }
    pub fn finish_reader_open(&mut self) {
        if let Some(mut loc) = self.current_location() {
            if let Some(pending) = self.tabs.pending_location.as_ref() {
                if let (Cursor::Media { time_ms }, Cursor::Media { time_ms: expected }) =
                    (&mut loc.cursor, &pending.cursor)
                {
                    if *time_ms == 0 {
                        *time_ms = *expected;
                    }
                }
            }
            self.tabs.commit(loc);
        }
    }
    pub fn close_active_view(&mut self) {
        self.remember_reader_tab();
        self.pdf_index_reset_review = None;
        self.reader = None;
        self.publication = None;
        self.search_source = None;
        self.media = None;
        self.tabs.active = None;
    }
    pub fn navigate_location(&mut self, location: Location, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理当前草稿或后台任务");
        let m = self.lib()?.load(&location.unit)?;
        let attach = m
            .attachments
            .iter()
            .find(|a| a.id == location.attachment && a.version == location.version)
            .context("阅读标签绑定的原始附件版本不存在；不会替换为其他版本")?;
        if let Cursor::Pdf {
            delta: Some(id), ..
        } = &location.cursor
        {
            anyhow::ensure!(
                m.deltas.iter().any(|d| &d.id == id
                    && d.attachment_id == attach.id
                    && d.attachment_version == attach.version),
                "显示修订不存在或不属于原件版本"
            );
        }
        self.remember_reader_tab();
        self.tabs.pending_previous = self.current_location();
        self.tabs.pending_mode.get_or_insert(HistoryMode::Normal);
        self.tabs.pending_location = Some(location.clone());
        self.services.open = false;
        self.organization.management = false;
        self.select(location.unit.clone())?;
        let result = match location.cursor.clone() {
            Cursor::Pdf { delta, page, .. } => self.open_pdf(location.attachment, delta, page, cx),
            Cursor::Publication { epub, chapter, .. } => {
                self.open_publication_at(location.attachment, location.title, epub, chapter, cx)
            }
            Cursor::Media { .. } => self.open_media(location.attachment, location.title, cx),
        };
        if result.is_err() {
            self.tabs.abort()
        }
        result
    }
    pub fn tab_history(&mut self, back: bool, cx: &mut Context<Self>) -> Result<()> {
        let loc = if back {
            self.tabs.back.last()
        } else {
            self.tabs.forward.last()
        }
        .cloned()
        .context("没有此方向的阅读历史")?;
        self.tabs.pending_mode = Some(if back {
            HistoryMode::Back
        } else {
            HistoryMode::Forward
        });
        let res = self.navigate_location(loc, cx);
        if res.is_err() {
            self.tabs.abort()
        }
        res
    }
    pub fn close_reader_tab(&mut self, key: &str, cx: &mut Context<Self>) -> Result<()> {
        if self.tabs.active.as_deref() == Some(key) {
            anyhow::ensure!(self.guard_switch(cx), "先处理当前草稿");
            self.close_active_view();
        }
        self.tabs.items.retain(|l| l.key() != key);
        Ok(())
    }
    pub fn cycle_reader_tab(&mut self, reverse: bool, cx: &mut Context<Self>) -> Result<()> {
        let n = self.tabs.items.len();
        if n == 0 {
            return Ok(());
        }
        let i = self
            .tabs
            .active
            .as_ref()
            .and_then(|id| self.tabs.items.iter().position(|l| l.key() == *id));
        let next = match i {
            None => {
                if reverse {
                    n - 1
                } else {
                    0
                }
            }
            Some(i) => {
                if reverse {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                }
            }
        };
        self.navigate_location(self.tabs.items[next].clone(), cx)
    }
    pub fn render_reader_tabs(&self,cx:&mut Context<Self>)->Option<Div>{
        use crate::design_system as ds;
        if self.tabs.items.is_empty(){return None;}
        Some(div().flex().items_center().gap_1().flex_1().min_w_0().h(px(32.))
            .children((!self.tabs.back.is_empty()).then(||ds::action("read-history-back","chevron-left",crate::i18n::action("read-history-back"),false).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.tab_history(true,cx){this.report(Err(e),"");}cx.notify();}))))
            .children((!self.tabs.forward.is_empty()).then(||ds::action("read-history-forward","chevron-right",crate::i18n::action("read-history-forward"),false).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.tab_history(false,cx){this.report(Err(e),"");}cx.notify();}))))
            .child(div().id("reader-tabs-scroll").h_full().flex_1().min_w_0().overflow_x_scroll().flex().items_center().gap_1()
                .children(self.tabs.items.iter().enumerate().map(|(i,loc)|{
                    let key=loc.key();let close=key.clone();let open=loc.clone();let active=self.tabs.active.as_deref()==Some(&key);
                    let icon=match &loc.cursor{Cursor::Pdf{..}=>"pdf",Cursor::Publication{..}=>"book",Cursor::Media{..}=>"document"};
                    let title=loc.title.clone();
                    div().w(px(200.)).h(px(29.)).flex_shrink_0().flex().items_center().gap_1().px_1().rounded_sm()
                        .bg(rgb(if active{0xffffff}else{ds::SIDEBAR})).border_1().border_color(rgb(if active{ds::LINE}else{ds::SIDEBAR}))
                        .child(div().id(("reader-tab",i)).flex_1().min_w_0().flex().items_center().gap_1().cursor_pointer().text_sm()
                            .child(ds::icon(icon,ds::ACCENT,14.)).child(div().flex_1().min_w_0().truncate().child(display_untrusted(&title,120)))
                            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(title.clone()).build(window,cx))
                            .on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.navigate_location(open.clone(),cx){this.report(Err(e),"");}cx.notify();})))
                        .child(ds::action(("close-reader-tab",i),"close",crate::i18n::action("close-reader-tab"),false).w(px(24.)).min_w(px(24.)).px_1().on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.close_reader_tab(&close,cx){this.report(Err(e),"");}cx.notify();})))
                }))))
    }

}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_key_binds_immutable_version_and_delta() {
        let mut l = Location {
            unit: "u".into(),
            attachment: "a".into(),
            version: 1,
            title: "file".into(),
            cursor: Cursor::Pdf {
                delta: None,
                page: 1,
                zoom: 100,
                offset_milli:0,
            },
        };
        let first = l.key();
        l.cursor = Cursor::Pdf {
            delta: None,
            page: 33,
            zoom: 125,
            offset_milli:450,
        };
        assert_eq!(l.key(), first);
        l.version = 2;
        assert_ne!(l.key(), first);
        l.version = 1;
        l.cursor = Cursor::Pdf {
            delta: Some("d".into()),
            page: 1,
            zoom: 100,
            offset_milli:0,
        };
        assert_ne!(l.key(), first);
    }
}
