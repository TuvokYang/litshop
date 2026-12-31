use super::*;
use gpui::{AnyElement, ClipboardItem, img};
use litshop_pdf::publication::{
    EpubLinkTarget, EpubNavigation, EpubReader, LayoutBlock, LayoutKind, read_html_image,
};
use std::collections::BTreeMap;
#[derive(Clone)]
pub struct Publication {
    pub path: PathBuf,
    pub name: String,
    pub page: u32,
    pub count: u32,
    pub epub: bool,
    pub unit_id: String,
    pub attachment_id: String,
    pub version: u64,
    pub offset: usize,
    blocks: Arc<Vec<LayoutBlock>>,
    fragments: Arc<BTreeMap<String, usize>>,
    navigation: Option<Arc<EpubNavigation>>,
    navigation_issue: Option<String>,
    navigation_visible: bool,
    anchor_hint: Option<(usize, String)>,
    search_excerpt: Option<(usize, String)>,
    images: BTreeMap<String, reader::PageImage>,
}
const BLOCK_PAGE: usize = 48;
#[derive(Clone)]
enum SearchLocator {
    Epub {
        version: u64,
        sha256: String,
        chapter_path: String,
    },
    Html {
        version: u64,
        sha256: String,
        block_index: usize,
        fragment: Option<String>,
        byte_range: (usize, usize),
        heading_level: Option<u8>,
        match_offset: Option<usize>,
    },
}

impl Publication {
    pub fn current_fragment(&self) -> Option<String> {
        if let Some((index, id)) = self.anchor_hint.as_ref() {
            if *index == self.offset && self.fragments.get(id) == Some(index) {
                return Some(id.clone());
            }
        }
        self.blocks
            .get(self.offset)
            .and_then(|b| b.anchor.as_ref())
            .filter(|id| self.fragments.get(*id) == Some(&self.offset))
            .cloned()
            .or_else(|| {
                self.fragments
                    .iter()
                    .find(|(_, index)| **index == self.offset)
                    .map(|(id, _)| id.clone())
            })
    }
    fn load(mut self, page: u32) -> Result<Self> {
        let layout = if self.epub {
            let mut reader = EpubReader::open(&self.path)?;
            self.count = reader.chapter_count();
            anyhow::ensure!(page >= 1 && page <= self.count, "无效章节");
            self.page = page;
            if self.navigation.is_none() && self.navigation_issue.is_none() {
                match reader.navigation() {
                    Ok(n) => self.navigation = Some(Arc::new(n)),
                    Err(e) => self.navigation_issue = Some(format!("{e:#}")),
                }
            }
            reader.read_chapter_layout(page)?
        } else {
            self.count = 1;
            self.page = 1;
            crate::html_attachment::load(&self.path)?
        };
        self.fragments = Arc::new(layout.fragment_targets);
        self.blocks = Arc::new(layout.blocks);
        self.offset = 0;
        self.anchor_hint = None;
        self.search_excerpt = None;
        self.images.clear();
        Ok(self)
    }
    fn load_epub_target(
        mut self,
        reader: &mut EpubReader,
        target: &EpubLinkTarget,
    ) -> Result<Self> {
        let (layout, resolved) = reader.read_target_layout(target)?;
        self.page = resolved.target.chapter;
        self.count = reader.chapter_count();
        self.offset = resolved.block_index.unwrap_or(0);
        self.anchor_hint = resolved.target.fragment.map(|id| (self.offset, id));
        self.search_excerpt = None;
        self.fragments = Arc::new(layout.fragment_targets);
        self.blocks = Arc::new(layout.blocks);
        self.images.clear();
        Ok(self)
    }
}
fn verify_publication(lib: &Library, p: &Publication) -> Result<()> {
    let item = lib.load(&p.unit_id)?;
    anyhow::ensure!(
        item.attachments
            .iter()
            .any(|a| a.id == p.attachment_id && a.version == p.version),
        "出版物原始版本已变化，不自动替换"
    );
    anyhow::ensure!(
        lib.verified_attachment_path(&p.unit_id, &p.attachment_id)? == p.path,
        "原件路径与阅读版本不一致"
    );
    Ok(())
}
impl Workbench {
    pub fn open_publication(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_at(id, name, epub, 1, cx)
    }
    pub fn open_publication_at(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        chapter: u32,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(id, name, epub, chapter, None, cx)
    }
    pub(super) fn open_epub_search_chapter(
        &mut self,
        id: String,
        name: String,
        chapter: u32,
        attachment_version: u64,
        attachment_sha256: String,
        chapter_path: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(
            id,
            name,
            true,
            chapter,
            Some(SearchLocator::Epub {
                version: attachment_version,
                sha256: attachment_sha256,
                chapter_path,
            }),
            cx,
        )
    }
    pub(super) fn open_html_search_block(
        &mut self,
        id: String,
        name: String,
        version: u64,
        sha256: String,
        block_index: usize,
        fragment: Option<String>,
        byte_range: (usize, usize),
        heading_level: Option<u8>,
        match_offset: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(
            id,
            name,
            false,
            1,
            Some(SearchLocator::Html {
                version,
                sha256,
                block_index,
                fragment,
                byte_range,
                heading_level,
                match_offset,
            }),
            cx,
        )
    }
    fn open_publication_checked(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        chapter: u32,
        expected: Option<SearchLocator>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let unit_id = self.selected_id()?;
        self.prepare_reader_open(&unit_id, &id, &format!("publication:{epub}"))?;
        let (offset, fragment) = self
            .tabs
            .pending_location
            .as_ref()
            .and_then(|t| match &t.cursor {
                reader_tabs::Cursor::Publication {
                    offset, fragment, ..
                } => Some((*offset, fragment.clone())),
                _ => None,
            })
            .unwrap_or((0, None));
        let (offset, fragment) = if expected.is_some() {
            (0, None)
        } else {
            (offset, fragment)
        };
        self.start_job(
            crate::i18n::text("reader-label.publication.parse-job"),
            false,
            move |lib, _| {
                let path = lib.verified_attachment_path(&unit_id, &id)?;
                let item = lib.load(&unit_id)?;
                let attachment = item
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .context("缺少出版物附件")?;
                let version = attachment.version;
                match expected.as_ref() {
                    Some(SearchLocator::Epub {
                        version: target_version,
                        sha256,
                        chapter_path,
                    }) => {
                        anyhow::ensure!(
                            version == *target_version && attachment.sha256 == *sha256 && epub,
                            "EPUB 搜索命中属于不同原件版本；请重建索引，不自动跳转"
                        );
                        let chapter_info = EpubReader::open(&path)?.read_chapter(chapter)?;
                        anyhow::ensure!(
                            chapter_info.path == *chapter_path,
                            "EPUB 索引章节路径与原件不匹配；请重建索引"
                        );
                    }
                    Some(SearchLocator::Html {
                        version: target_version,
                        sha256,
                        ..
                    }) => {
                        anyhow::ensure!(
                            version == *target_version && attachment.sha256 == *sha256 && !epub,
                            "HTML 搜索命中属于不同原件版本；请重建索引，不自动跳转"
                        );
                    }
                    None => {}
                }
                let mut publication = Publication {
                    path,
                    name,
                    page: 1,
                    count: 1,
                    epub,
                    unit_id,
                    attachment_id: id,
                    version,
                    offset: 0,
                    blocks: Arc::new(vec![]),
                    fragments: Arc::new(BTreeMap::new()),
                    navigation: None,
                    navigation_issue: None,
                    navigation_visible: false,
                    anchor_hint: None,
                    search_excerpt: None,
                    images: BTreeMap::new(),
                }
                .load(chapter)?;
                if let Some(SearchLocator::Html {
                    block_index,
                    fragment,
                    byte_range,
                    heading_level,
                    match_offset,
                    ..
                }) = expected.as_ref()
                {
                    anyhow::ensure!(
                        *block_index < publication.blocks.len(),
                        "HTML 索引块不存在；请重建索引"
                    );
                    if let Some(fragment) = fragment.as_ref() {
                        anyhow::ensure!(
                            publication.fragments.get(fragment) == Some(block_index),
                            "HTML 索引锚点与原件块不匹配、重复或不可见；请重建索引"
                        );
                        publication.anchor_hint = Some((*block_index, fragment.clone()));
                    }
                    let block = &publication.blocks[*block_index];
                    let actual_heading = match &block.kind {
                        LayoutKind::Heading { level } => Some(*level),
                        _ => None,
                    };
                    anyhow::ensure!(
                        actual_heading == *heading_level,
                        "HTML 索引标题级别与原件块不匹配"
                    );
                    let canonical = litshop_pdf::publication::html_index_block_text(block);
                    anyhow::ensure!(byte_range.0 < byte_range.1, "HTML 索引字节区间为空或倒置");
                    let excerpt = canonical
                        .get(byte_range.0..byte_range.1)
                        .context("HTML 索引字节范围越界或切断 UTF-8；请重建索引")?;
                    let (from,to,preview)=crate::workbench_ui::bounded_text_view(excerpt,*match_offset)?;
                    let label=if from==0&&to==excerpt.len(){crate::i18n::format_text("dynamic.publication.verified-block",&[("version",format!("{}",version)),("block",format!("{}",block_index)),("start",format!("{}",byte_range.0)),("end",format!("{}",byte_range.1))])}else{crate::i18n::format_text("dynamic.publication.verified-window",&[("version",format!("{}",version)),("block",format!("{}",block_index)),("start",format!("{}",byte_range.0)),("end",format!("{}",byte_range.1)),("from",format!("{}",byte_range.0+from)),("to",format!("{}",byte_range.0+to))])};
                    publication.search_excerpt=Some((*block_index,format!("{label}：\n{preview}")));
                    publication.offset = *block_index;
                    return Ok(jobs::Outcome {
                        publication: Some(publication),
                        skip_refresh: true,
                        ..Default::default()
                    });
                }
                publication.offset = if let Some(fragment) = fragment.as_ref() {
                    publication
                        .fragments
                        .get(fragment.strip_prefix('#').unwrap_or(fragment))
                        .copied()
                        .filter(|i| *i < publication.blocks.len())
                        .context("指定篇章锚点缺失、重复或不在可见内容中，不自动跳转")?
                } else {
                    offset.min(publication.blocks.len().saturating_sub(1))
                };
                if let Some(fragment) = fragment.as_ref() {
                    publication.anchor_hint = Some((
                        publication.offset,
                        fragment.strip_prefix('#').unwrap_or(fragment).to_owned(),
                    ));
                }
                Ok(jobs::Outcome {
                    publication: Some(publication),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_chapter(&mut self, page: u32, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开电子书")?;
        self.prepare_reader_open(
            &current.unit_id,
            &current.attachment_id,
            &format!("publication:{}", current.epub),
        )?;
        self.start_job(
            crate::i18n::text("reader-label.publication.chapter-job"),
            false,
            move |lib, _| {
                verify_publication(lib, &current)?;
                Ok(jobs::Outcome {
                    publication: Some(current.load(page)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_target(&mut self, target: EpubLinkTarget, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开出版物")?;
        anyhow::ensure!(current.epub, "仅支持 EPUB 内部目录目标");
        self.prepare_reader_open(&current.unit_id, &current.attachment_id, "publication:true")?;
        self.start_job(
            crate::i18n::text("reader-label.publication.toc-job"),
            false,
            move |lib, _| {
                verify_publication(lib, &current)?;
                let mut reader = EpubReader::open(&current.path)?;
                Ok(jobs::Outcome {
                    publication: Some(current.load_epub_target(&mut reader, &target)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_link(&mut self, link: String, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开出版物")?;
        anyhow::ensure!(current.epub, "网页外部链接保持惰性显示");
        self.prepare_reader_open(&current.unit_id, &current.attachment_id, "publication:true")?;
        self.start_job(
            crate::i18n::text("reader-label.publication.link-job"),
            false,
            move |lib, _| {
                verify_publication(lib, &current)?;
                let mut reader = EpubReader::open(&current.path)?;
                let target = reader.resolve_layout_link(current.page, &link)?;
                Ok(jobs::Outcome {
                    publication: Some(current.load_epub_target(&mut reader, &target)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_image(&mut self, resource: String, cx: &mut Context<Self>) -> Result<()> {
        let mut current = self.publication.clone().context("未打开文献")?;
        self.start_job(
            crate::i18n::text("reader-label.publication.image-job"),
            false,
            move |lib, _| {
                let data = if current.epub {
                    let mut epub = EpubReader::open(&current.path)?;
                    epub.read_image(&resource)?
                } else {
                    // No arbitrary local HTML links. Read only a resource listed in this exact attachment,
                    // and verify its original byte hash before handing it to the decoder.
                    let m = lib.load(&current.unit_id)?;
                    let attachment = m
                        .attachments
                        .iter()
                        .find(|a| a.id == current.attachment_id && a.version == current.version)
                        .context("附件不存在")?;
                    let root = current.path.parent().context("网页没有父目录")?;
                    let path = Path::new(&attachment.relative_path)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join(&resource);
                    let relative = path.to_string_lossy().replace('\\', "/");
                    let declared = attachment
                        .resources
                        .iter()
                        .find(|f| f.relative_path == relative)
                        .context("图片不属于此已保存网页快照")?;
                    let data = read_html_image(&current.path, root, &resource)?;
                    use sha2::{Digest, Sha256};
                    let hash = Sha256::digest(&data.bytes)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>();
                    anyhow::ensure!(
                        hash == declared.sha256 && data.bytes.len() as u64 == declared.size,
                        "网页图片资源校验失败"
                    );
                    data
                };
                let mut decoder = image::ImageReader::new(std::io::Cursor::new(data.bytes))
                    .with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(48 * 1024 * 1024);
                decoder.limits(limits);
                let image = decoder.decode()?.thumbnail(900, 1000).to_rgba8();
                let mut reply = reader::PageReply {
                    page: 1,
                    pages: 1,
                    width: image.width(),
                    height: image.height(),
                    rgba: image.into_raw(),
                    text: String::new(),
                };
                if current.images.len() >= 8 {
                    current.images.clear();
                }
                current
                    .images
                    .insert(resource, reader::PageImage::from_reply(&mut reply)?);
                Ok(jobs::Outcome {
                    publication: Some(current),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn pub_block(&self, p: &Publication, b: &LayoutBlock, i: usize, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_col().gap_1().p_1();
        match &b.kind {
            LayoutKind::Heading { level } => {
                row = row
                    .text_size(px((23. - *level as f32 * 2.).max(14.)))
                    .font_weight(gpui::FontWeight::BOLD);
            }
            LayoutKind::Quote => {
                row = row.border_l_2().border_color(rgb(BORDER)).pl_3().italic();
            }
            LayoutKind::Code => {
                row = row.bg(rgb(0xE9EDF1)).font_family("monospace").p_2();
            }
            LayoutKind::ListItem { ordered } => {
                row = row
                    .pl_3()
                    .child(muted(if *ordered { "编号条目" } else { "•" }));
            }
            LayoutKind::TableRow => {
                if !b.table_cells.is_empty() {
                    return row.child(div().flex().children(b.table_cells.iter().map(|cell| {
                        let mut col = div()
                            .flex_grow()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .p_2()
                            .child(cell.text.clone());
                        if cell.header {
                            col = col.font_weight(gpui::FontWeight::BOLD).bg(rgb(0xE9EDF1));
                        }
                        col
                    })));
                }
                row = row.border_b_1().border_color(rgb(BORDER)).p_2();
            }
            LayoutKind::Formula {
                expression,
                notation,
            } => {
                return row.child(
                    div()
                        .font_family("monospace")
                        .p_2()
                        .bg(rgb(0xF2F6F8))
                        .child(format!("{notation}: {expression}")),
                );
            }
            LayoutKind::Media {
                resource,
                media_type,
                label,
            } => {
                return row.child(muted(crate::i18n::format_text("dynamic.publication.embedded-media",&[("label",format!("{label}")),("media_type",format!("{media_type}")),("resource",format!("{resource}"))])));
            }
            LayoutKind::Divider => {
                return row.border_b_1().border_color(rgb(BORDER));
            }
            LayoutKind::Image { resource, alt } => {
                let key = resource.clone();
                if let Some(frame) = p.images.get(resource) {
                    let w = frame.width.min(640) as f32;
                    let h = w * frame.height as f32 / frame.width as f32;
                    return row
                        .child(img(frame.image.clone()).w(px(w)).h(px(h)))
                        .child(muted(alt.clone()));
                }
                return row.child(muted(crate::i18n::format_text("dynamic.publication.image",&[("alt",format!("{alt}"))]))).child(
                    button(("pub-image", i), crate::i18n::action("pub-image")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Err(e) = this.publication_image(key.clone(), cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        },
                    )),
                );
            }
            _ => {}
        }
        row.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(b.runs.iter().enumerate().map(|(run_index, run)| {
                    let mut text = div().child(run.text.chars().take(12000).collect::<String>());
                    if run.bold {
                        text = text.font_weight(gpui::FontWeight::BOLD)
                    }
                    if run.italic {
                        text = text.italic()
                    }
                    if run.code {
                        text = text.font_family("monospace").bg(rgb(0xE9EDF1));
                    }
                    if let Some(link) = &run.link {
                        text = text
                            .text_color(rgb(ACCENT))
                            .underline()
                            .child(muted(format!(
                                " [{}]",
                                link.chars().take(300).collect::<String>()
                            )));
                        if p.epub
                            && !link.contains(':')
                            && !link.starts_with('/')
                            && !link.contains('?')
                        {
                            let target = link.clone();
                            text = text.child(
                                button(
                                    SharedString::from(format!("pub-link-{i}-{run_index}")),
                                    crate::i18n::action("pub-link"),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Err(e) = this.publication_link(target.clone(), cx) {
                                            this.report(Err(e), "");
                                        }
                                        cx.notify();
                                    },
                                )),
                            );
                        }
                    }
                    text
                })),
        )
    }
    pub fn render_publication(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.publication.as_ref().unwrap();
        let start = p.offset.min(p.blocks.len());
        let end = (start + BLOCK_PAGE).min(p.blocks.len());
        let copied = p.blocks[start..end]
            .iter()
            .map(|b| {
                b.runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let prev = p.page.saturating_sub(1);
        let next = p.page + 1;
        div().id("publication-reader").flex_1().min_w_0().h_full().overflow_y_scroll().p_4().flex().flex_col().gap_2()
           .child(heading(p.name.clone()))
           .child(muted(crate::i18n::text("ui.publication-ui.offline-semantic-layout-of-headings-paragraphs-lists-link-markers-code-a")))
           .child(div().flex().flex_wrap().gap_2()
              .child(button("close-pub",crate::i18n::action("close-pub")).on_click(cx.listener(|this,_,_,cx|{this.close_active_view();cx.notify();})))
              .children((p.page>1).then(||button("prev-chapter",crate::i18n::action("prev-chapter")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(prev,cx){this.report(Err(e),"");}cx.notify();}))))
              .child(muted(crate::i18n::format_text("dynamic.publication.chapter-block",&[("chapter",format!("{}",p.page)),("chapters",format!("{}",p.count)),("start",format!("{}",start)),("end",format!("{}",end)),("total",format!("{}",p.blocks.len()))])))
              .children((p.page<p.count).then(||button("next-chapter",crate::i18n::action("next-chapter")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(next,cx){this.report(Err(e),"");}cx.notify();}))))
              .children((start>0).then(||button("prev-chunk",crate::i18n::action("prev-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=start.saturating_sub(BLOCK_PAGE);}cx.notify();}))))
              .children((end<p.blocks.len()).then(||button("next-chunk",crate::i18n::action("next-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=end;}cx.notify();}))))
              .child(button("copy-pub",crate::i18n::action("copy-pub")).on_click(cx.listener(move|_,_,_,cx|cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))))
           .children(p.epub.then(||card()
             .child(button("epub-toc-toggle",if p.navigation_visible{crate::i18n::action("epub-toc-toggle-collapse")}else{crate::i18n::action("epub-toc-toggle")}).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.navigation_visible=!p.navigation_visible;}cx.notify();})))
             .children(p.navigation_issue.as_ref().map(|e|muted(crate::i18n::format_text("dynamic.publication.toc-error",&[("error",format!("{e}"))]))))
             .children(p.navigation_visible.then(||p.navigation.as_ref().map(|nav|{
                 div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.publication.toc-source",&[("source",format!("{:?}",nav.source)),("count",format!("{}",nav.entries.len()))])))
                    .children(nav.warnings.iter().take(12).map(|w|muted(w.chars().take(200).collect::<String>())))
                    .child(uniform_list("epub-navigation",nav.entries.len(),cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                       range.filter_map(|i|this.publication.as_ref()?.navigation.as_ref()?.entries.get(i).cloned().map(|entry|{
                          let text=entry.label.clone();
                          div().h(px(48.)).pl(px(entry.depth.min(14) as f32*12.)).flex().flex_col().gap_1()
                            .children(entry.target.clone().map(|destination|button(("toc-target",i),crate::i18n::data(text.clone())).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_target(destination.clone(),cx){this.report(Err(e),"");}cx.notify();}))))
                            .children(entry.target.is_none().then(||muted(format!("{} · {}",text,entry.unresolved_reason.unwrap_or_else(||crate::i18n::text("reader-label.annotation.unmapped").into())))))
                       })).collect::<Vec<_>>()
                    })).h(px(190.)))
             })).flatten())
           ))
           .children(p.search_excerpt.as_ref().filter(|(block,_)|*block>=start&&*block<end).map(|(_,excerpt)|card().child(muted(excerpt.clone()))))
           .child(card().children(p.blocks[start..end].iter().enumerate().map(|(i,b)|self.pub_block(p,b,i+start,cx))))
           .into_any_element()
    }
}
