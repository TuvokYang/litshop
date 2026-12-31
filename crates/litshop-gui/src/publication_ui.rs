use super::*;
use crate::design_system as ds;
use gpui::{AnyElement, ClipboardItem, img};
use litshop_pdf::publication::{
    EpubLinkTarget, EpubNavigation, EpubReader, LayoutBlock, LayoutKind, read_html_image, parse_markdown_layout,
    HtmlReaderLayout,VerifiedHtmlPages,
};
use std::collections::BTreeMap;
use sha2::{Digest,Sha256};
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
    pub sha256: String,
    bytes:u64,
    html_pages:Option<Arc<VerifiedHtmlPages>>,
    pub markdown: bool,
    markdown_ranges: Arc<Vec<(usize,usize)>>,
    markdown_raw:Arc<String>,
    assistant_selection:Option<BlockSelection>,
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
#[derive(Clone,Debug)]
struct BlockSelection{block:usize,start:usize,end:usize,dragging:bool}
impl BlockSelection{
    fn range(&self)->std::ops::Range<usize>{self.start.min(self.end)..self.start.max(self.end)}
}
fn block_text(b:&LayoutBlock)->Option<String>{
    if !matches!(b.kind,LayoutKind::Paragraph|LayoutKind::Heading{..}|LayoutKind::Quote|LayoutKind::Code|LayoutKind::ListItem{..})||b.runs.iter().any(|r|r.text.chars().count()>12000){return None;}
    let text=b.runs.iter().map(|r|r.text.as_str()).collect::<String>();
    (!text.trim().is_empty()&&text.len()<=128*1024).then_some(text)
}
/// A new rendered Markdown selection has two independent coordinates:
/// immutable raw block source span and exact rendered UTF-8 text interval.
/// Never search for a matching substring in source or reassign an occurrence.
fn rendered_markdown_anchor(index:usize,raw:&str,source_span:(usize,usize),rendered:&str,range:std::ops::Range<usize>)->Option<litshop_core::reader_assistant::ReaderAssistantAnchor>{
    use litshop_core::reader_assistant::ReaderAssistantAnchor;
    if range.is_empty()||source_span.0>=source_span.1{return None;}
    raw.get(source_span.0..source_span.1)?;
    rendered.get(range.clone())?;
    let anchor=ReaderAssistantAnchor::MarkdownRendered{
        block_ordinal:u64::try_from(index).ok()?,
        source_start:u64::try_from(source_span.0).ok()?,
        source_end:u64::try_from(source_span.1).ok()?,
        rendered_start:u64::try_from(range.start).ok()?,
        rendered_end:u64::try_from(range.end).ok()?,
        rendered_block_sha256:format!("{:x}",Sha256::digest(rendered.as_bytes())),
    };
    anchor.validate().ok()?;
    Some(anchor)
}
/// Legacy literal anchors predate rendered-byte positions. Resolve only a
/// unique exact match for those existing records; new records never use this.
fn unique_raw_range(raw:&str,span:(usize,usize),selected:&str)->Option<(usize,usize)>{
    if selected.is_empty(){return None;}
    let slice=raw.get(span.0..span.1)?;
    let start=slice.find(selected)?;
    // Include overlapping matches (e.g. "aaa" in "aaaa"), which
    // match_indices would otherwise silently skip.
    let after=start+slice[start..].chars().next()?.len_utf8();
    if slice[after..].contains(selected){return None;}
    Some((span.0+start,span.0+start+selected.len()))
}
fn valid_layout_index(layout:&gpui::TextLayout,position:gpui::Point<gpui::Pixels>,text:&str)->usize{
    let mut index=layout.index_for_position(position).unwrap_or_else(|i|i).min(text.len());
    while !text.is_char_boundary(index){index-=1;}index
}

pub(super) fn is_markdown(media_type:&str,name:&str)->bool {
    media_type.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/markdown")
      || Path::new(name).extension().and_then(|e|e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")||e.eq_ignore_ascii_case("markdown"))
}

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
    pub(super) fn is_streamed(&self)->bool{self.html_pages.is_some()}
    pub fn current_fragment(&self) -> Option<String> {
        if self.is_streamed(){return None;}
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
    pub(super) fn assistant_source(&self)->Option<litshop_core::reader_assistant::ReaderAssistantSource>{
        (!self.epub&&!self.is_streamed()).then(||litshop_core::reader_assistant::ReaderAssistantSource{unit_id:self.unit_id.clone(),attachment_id:self.attachment_id.clone(),attachment_version:self.version,delta_id:None,sha256:self.sha256.clone()})
    }
    pub(super) fn assistant_selection(&self,index:usize)->Option<crate::reader_assistant_selection::Selection>{
        use litshop_core::reader_assistant::ReaderAssistantAnchor;
        let source=self.assistant_source()?;
        let selected=self.assistant_selection.as_ref().filter(|s|s.block==index&&!s.dragging)?;
        let rendered=block_text(self.blocks.get(index)?)?;
        let range=selected.range();let text=rendered.get(range.clone())?.to_owned();
        let anchor=if self.markdown{
            rendered_markdown_anchor(index,&self.markdown_raw,*self.markdown_ranges.get(index)?,&rendered,range.clone())?
        }else{ReaderAssistantAnchor::Html{block_id:format!("block:{index}"),start:range.start as u64,end:range.end as u64}};
        crate::reader_assistant_selection::Selection::new(source,anchor,text).ok()
    }
    pub(super) fn assistant_jump(&mut self,key:&litshop_core::reader_assistant::ReaderAssistantKey)->Result<()>{
        use litshop_core::reader_assistant::ReaderAssistantAnchor;
        anyhow::ensure!(self.assistant_source().as_ref()==Some(&key.source),"Reading source changed");
        let (index,range)=match &key.anchor{
            ReaderAssistantAnchor::Html{block_id,start,end} if !self.epub&&!self.markdown=>{
                let index=block_id.strip_prefix("block:").and_then(|s|s.parse::<usize>().ok()).context("Unknown document block")?;
                (index,usize::try_from(*start)?..usize::try_from(*end)?)
            }
            ReaderAssistantAnchor::MarkdownRendered{block_ordinal,source_start,source_end,rendered_start,rendered_end,rendered_block_sha256:_} if self.markdown=>{
                let index=usize::try_from(*block_ordinal)?;
                let span=(usize::try_from(*source_start)?,usize::try_from(*source_end)?);
                anyhow::ensure!(self.markdown_ranges.get(index)==Some(&span),"Markdown source block changed");
                let range=usize::try_from(*rendered_start)?..usize::try_from(*rendered_end)?;
                let rendered=block_text(self.blocks.get(index).context("Unknown Markdown block")?).context("No selectable text")?;
                // Check the independently validated raw span, then use the
                // shared Core block/selection digest verifier. No quotation
                // search or guessed occurrence is part of a new record jump.
                self.markdown_raw.get(span.0..span.1).context("Invalid Markdown source range")?;
                key.verify_markdown_rendered_block(*block_ordinal,*source_start,*source_end,&rendered)?;
                (index,range)
            }
            ReaderAssistantAnchor::Markdown{start,end} if self.markdown=>{
                let start=usize::try_from(*start)?;let end=usize::try_from(*end)?;
                let index=self.markdown_ranges.iter().position(|&(x,y)|x<=start&&end<=y).context("Unknown Markdown range")?;
                let original=self.markdown_raw.get(start..end).context("Invalid Markdown range")?;
                key.validate_selection(original)?;
                let text=block_text(self.blocks.get(index).context("Unknown Markdown block")?).context("No selectable text")?;
                let (a,b)=unique_raw_range(&text,(0,text.len()),original).context("Ambiguous rendered Markdown anchor")?;
                (index,a..b)
            }
            _=>anyhow::bail!("Reader anchor is unavailable")
        };
        let text=block_text(self.blocks.get(index).context("Unknown document block")?).context("No selectable text")?;
        key.validate_selection(text.get(range.clone()).context("Reader anchor is not a UTF-8 text range")?)?;
        self.assistant_selection=Some(BlockSelection{block:index,start:range.start,end:range.end,dragging:false});
        self.offset=index;self.anchor_hint=None;self.search_excerpt=None;Ok(())
    }
    fn install_html(mut self,layout:HtmlReaderLayout,page:u32,current:&dyn Fn()->bool)->Result<Self>{
        match layout{
            HtmlReaderLayout::Native(layout)=>{
                anyhow::ensure!(page==1,"HTML native layout has one document section");
                self.page=1;self.count=1;self.blocks=Arc::new(layout.blocks);self.fragments=Arc::new(layout.fragment_targets);Ok(self)
            }
            HtmlReaderLayout::Stream(pages)=>{
                self.html_pages=Some(Arc::new(pages));self.load_stream_page(page,current)
            }
        }
    }
    fn load_stream_page(mut self,page:u32,current:&dyn Fn()->bool)->Result<Self>{
        let pages=self.html_pages.as_ref().context("No verified HTML viewport")?;
        anyhow::ensure!(pages.completion().source_sha256==self.sha256&&pages.completion().source_bytes==self.bytes,"HTML reader identity changed");
        let view=pages.read_page(page,current)?;self.page=page;self.count=pages.page_count();
        self.blocks=Arc::new(view.blocks);self.offset=0;
        // Stream ordinals are never old native HTML anchors or globally
        // unique fragments. Until that separate index exists, only exact
        // attachment-level research links and page reading are allowed.
        self.fragments=Arc::new(BTreeMap::new());self.assistant_selection=None;self.anchor_hint=None;self.search_excerpt=None;self.images.clear();Ok(self)
    }
    fn load(mut self, page: u32) -> Result<Self> {
        if self.markdown {
            use std::io::Read;
            let cap=crate::reader_assistant_selection::MAX_MARKDOWN_BYTES;
            let mut raw=String::new();
            std::fs::File::open(&self.path)?.take(cap+1).read_to_string(&mut raw)?;
            anyhow::ensure!(raw.len() as u64<=cap,"Markdown exceeds native reader limit");
            let base=self.path.file_name().and_then(|s|s.to_str()).unwrap_or("document.md");
            let parsed=parse_markdown_layout(raw.as_bytes(),base)?;
            anyhow::ensure!(parsed.source_sha256==self.sha256&&parsed.source_bytes==raw.len(),"Markdown selection source changed");
            anyhow::ensure!(parsed.layout.blocks.len()==parsed.locations.len(),"Markdown source map unavailable");
            self.blocks=Arc::new(parsed.layout.blocks);
            self.markdown_ranges=Arc::new(parsed.locations.iter().map(|l|(l.byte_start,l.byte_end)).collect());
            self.markdown_raw=Arc::new(raw);
            self.assistant_selection=None;
            self.fragments=Arc::new(parsed.layout.fragment_targets);self.offset=0;self.page=1;self.count=1;self.anchor_hint=None;self.search_excerpt=None;self.images.clear();return Ok(self);
        }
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
        self.assistant_selection=None;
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
            .any(|a| a.id == p.attachment_id && a.version == p.version && a.sha256 == p.sha256),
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
        let (offset, fragment, prior_stream) = self
            .tabs
            .pending_location
            .as_ref()
            .and_then(|t| match &t.cursor {
                reader_tabs::Cursor::Publication {
                    offset, fragment, streamed, ..
                } => Some((*offset, fragment.clone(),*streamed)),
                _ => None,
            })
            .unwrap_or((0, None,false));
        let (offset, fragment) = if expected.is_some() {
            (0, None)
        } else {
            (offset, fragment)
        };
        self.start_job(
            crate::i18n::text("reader-label.publication.parse-job"),
            true,
            move |lib, control| {
                control.check()?;let item = lib.load(&unit_id)?;
                let attachment = item
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .context("缺少出版物附件")?;
                let version = attachment.version;
                let markdown=!epub&&is_markdown(&attachment.media_type,&attachment.file_name);
                let html=!epub&&!markdown&&crate::html_attachment::is_html(&attachment.media_type,&attachment.file_name);
                let (path,html_layout)=if html{
                    let result=lib.read_html_publication(&unit_id,&id,version,&attachment.sha256,attachment.size,&||!control.cancelled());
                    control.check()?;let (path,layout)=result?;(path,Some(layout))
                }else{(lib.verified_attachment_path(&unit_id,&id)?,None)};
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
                let publication = Publication {
                    path,
                    name,
                    page: 1,
                    count: 1,
                    epub,
                    unit_id,
                    attachment_id: id,
                    version,
                    sha256: attachment.sha256.clone(),
                    bytes:attachment.size,html_pages:None,markdown,
                    markdown_ranges: Arc::new(vec![]),
                    markdown_raw:Arc::new(String::new()),
                    assistant_selection:None,
                    offset: 0,
                    blocks: Arc::new(vec![]),
                    fragments: Arc::new(BTreeMap::new()),
                    navigation: None,
                    navigation_issue: None,
                    navigation_visible: false,
                    anchor_hint: None,
                    search_excerpt: None,
                    images: BTreeMap::new(),
                };
                let mut publication=match html_layout{
                    Some(layout)=>{let result=publication.install_html(layout,chapter,&||!control.cancelled());control.check()?;result?},
                    None=>publication.load(chapter)?,
                };
                control.check()?;anyhow::ensure!(!prior_stream||publication.is_streamed(),"HTML streaming reading location no longer available");
                if publication.is_streamed(){
                    anyhow::ensure!(expected.is_none()&&fragment.is_none()&&(prior_stream||(chapter==1&&offset==0)),"Existing HTML index/fragment is not a verified stream location; open the attachment directly");
                }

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
            true,
            move |lib, control| {
                let publication=if current.is_streamed(){
                    anyhow::ensure!(lib.check_html_reader_binding(&current.unit_id,&current.attachment_id,current.version,&current.sha256,current.bytes)?==current.path,"HTML reader source binding changed");
                    let result=current.load_stream_page(page,&||!control.cancelled());control.check()?;result?
                }else{verify_publication(lib,&current)?;current.load(page)?};
                control.check()?;Ok(jobs::Outcome {
                    publication: Some(publication),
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
                    anyhow::ensure!(attachment.sha256==current.sha256,"Publication source changed");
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
    fn selectable_publication_text(&self,p:&Publication,b:&LayoutBlock,index:usize,cx:&mut Context<Self>)->Option<Div>{
        let source=p.assistant_source()?;
        let text=block_text(b)?;
        let selection=p.assistant_selection.as_ref().filter(|s|s.block==index).map(BlockSelection::range);
        // Non-overlapping highlight runs, split at the current selection
        // boundaries. Bold/italic/code/link visual emphasis survives selection.
        let mut highlights=Vec::new();let mut start=0usize;
        for run in &b.runs{
            let end=start+run.text.len();if end==start{continue;}
            let mut points=vec![start,end];
            if let Some(range)=selection.as_ref(){
                if range.start>start&&range.start<end{points.push(range.start);}
                if range.end>start&&range.end<end{points.push(range.end);}
            }
            points.sort_unstable();points.dedup();
            for pair in points.windows(2){let selected=selection.as_ref().is_some_and(|s|s.start<=pair[0]&&pair[1]<=s.end);
                highlights.push((pair[0]..pair[1],gpui::HighlightStyle{
                    font_weight:run.bold.then_some(gpui::FontWeight::BOLD),
                    font_style:run.italic.then_some(gpui::FontStyle::Italic),
                    background_color:if selected{Some(rgb(ds::SELECTED).into())}else if run.code{Some(rgb(0xE9EDF1).into())}else{None},
                    color:run.link.as_ref().map(|_|rgb(ACCENT).into()),
                    underline:run.link.as_ref().map(|_|gpui::UnderlineStyle{thickness:px(1.),color:None,wavy:false}),
                    ..Default::default()
                }));
            }
            start=end;
        }
        let styled=gpui::StyledText::new(text.clone()).with_highlights(highlights);
        let layout=styled.layout().clone();let move_layout=layout.clone();let end_layout=layout.clone();let out_layout=layout.clone();
        let move_source=source.clone();let end_source=source.clone();let out_source=source.clone();
        let text=Arc::new(text);let move_text=text.clone();let end_text=text.clone();let out_text=text.clone();
        let mut row=div().w_full().min_w_0().flex().flex_col().gap_1()
            .child(div().id(("publication-selectable",index)).w_full().min_w_0().cursor(gpui::CursorStyle::IBeam)
                .child(styled)
                .on_mouse_down(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseDownEvent,_,cx|{
                    let Some(p)=this.publication.as_mut().filter(|p|p.assistant_source().as_ref()==Some(&source))else{return;};
                    let at=valid_layout_index(&layout,event.position,&text);
                    p.assistant_selection=Some(BlockSelection{block:index,start:at,end:at,dragging:true});cx.notify();
                }))
                .on_mouse_move(cx.listener(move|this,event:&gpui::MouseMoveEvent,_,cx|{
                    if !event.dragging(){return;}
                    let Some(s)=this.publication.as_mut().filter(|p|p.assistant_source().as_ref()==Some(&move_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    let at=valid_layout_index(&move_layout,event.position,&move_text);
                    if at!=s.end{s.end=at;cx.notify();}
                }))
                .on_mouse_up(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                    let Some(s)=this.publication.as_mut().filter(|p|p.assistant_source().as_ref()==Some(&end_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    s.end=valid_layout_index(&end_layout,event.position,&end_text);s.dragging=false;cx.notify();
                }))
                .on_mouse_up_out(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                    let Some(s)=this.publication.as_mut().filter(|p|p.assistant_source().as_ref()==Some(&out_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    s.end=valid_layout_index(&out_layout,event.position,&out_text);s.dragging=false;cx.notify();
                })));
        if let Some(selection)=p.assistant_selection(index){
            row=row.child(div().flex().justify_end().child(ds::action(("reader-assistant-text",index),"chat",crate::i18n::action("reader.assistant.open"),false)
                .on_click(cx.listener(move|this,_,window,cx|{
                    if this.publication.as_ref().and_then(|p|p.assistant_selection(index)).as_ref()==Some(&selection){
                        if let Err(e)=this.open_reader_assistant(selection.clone(),window,cx){this.report(Err(e),"");}
                    }cx.notify();
                }))));
        }else if p.markdown&&p.assistant_selection.as_ref().is_some_and(|s|s.block==index&&!s.dragging&&!s.range().is_empty()){
            row=row.child(muted(crate::i18n::text("reader.assistant.selection-unavailable")));
        }
        Some(row)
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
        if let Some(text)=self.selectable_publication_text(p,b,i,cx){return row.child(text);}
        row.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(b.runs.iter().enumerate().map(|(run_index, run)| {
                    let display=if p.is_streamed(){run.text.clone()}else{run.text.chars().take(12000).collect::<String>()};
                    let mut text = div().min_w_0().whitespace_normal().child(display);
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
           .child(muted(crate::i18n::text(if p.markdown{"reader.assistant.markdown-layout"}else if p.is_streamed(){"reader.html-stream.layout"}else{"ui.publication-ui.offline-semantic-layout-of-headings-paragraphs-lists-link-markers-code-a"})))
           .child(div().flex().flex_wrap().gap_2()
              .child(button("close-pub",crate::i18n::action("close-pub")).on_click(cx.listener(|this,_,_,cx|{this.close_active_view();cx.notify();})))
              .children((p.page>1).then(||button("prev-chapter",crate::i18n::action(if p.is_streamed(){"reader-prev"}else{"prev-chapter"})).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(prev,cx){this.report(Err(e),"");}cx.notify();}))))
              .child(muted(if p.is_streamed(){crate::i18n::format_text("reader.html-stream.page",&[("page",p.page.to_string()),("pages",p.count.to_string())])}else{crate::i18n::format_text("dynamic.publication.chapter-block",&[("chapter",format!("{}",p.page)),("chapters",format!("{}",p.count)),("start",format!("{}",start)),("end",format!("{}",end)),("total",format!("{}",p.blocks.len()))])}))
              .children((p.page<p.count).then(||button("next-chapter",crate::i18n::action(if p.is_streamed(){"reader-next"}else{"next-chapter"})).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(next,cx){this.report(Err(e),"");}cx.notify();}))))
              .children((start>0).then(||button("prev-chunk",crate::i18n::action("prev-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=start.saturating_sub(BLOCK_PAGE);p.assistant_selection=None;}cx.notify();}))))
              .children((end<p.blocks.len()).then(||button("next-chunk",crate::i18n::action("next-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=end;p.assistant_selection=None;}cx.notify();}))))
              .children(p.assistant_source().map(|_|crate::design_system::action("publication-reader-assistant-history","list",crate::i18n::action("reader.assistant.history"),false).on_click(cx.listener(|this,_,_,cx|this.toggle_reader_assistant_history(cx)))))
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

#[cfg(test)]mod reader_selection_tests{
    use super::*;
    use litshop_core::reader_assistant::{ReaderAssistantAnchor,ReaderAssistantKey,ReaderAssistantKind};
    fn markdown_file(path:PathBuf,raw:&str,version:u64)->Result<Publication>{
        let sha256=format!("{:x}",Sha256::digest(raw.as_bytes()));
        Publication{path,name:"paper.md".into(),page:1,count:1,epub:false,
            unit_id:"00000000-0000-4000-8000-000000000001".into(),
            attachment_id:"00000000-0000-4000-8000-000000000002".into(),
            version,sha256,bytes:raw.len() as u64,html_pages:None,markdown:true,markdown_ranges:Arc::new(vec![]),markdown_raw:Arc::new(String::new()),
            assistant_selection:None,offset:0,blocks:Arc::new(vec![]),fragments:Arc::new(BTreeMap::new()),
            navigation:None,navigation_issue:None,navigation_visible:false,anchor_hint:None,search_excerpt:None,images:BTreeMap::new()}.load(1)
    }
    fn key(p:&Publication,block:usize,range:std::ops::Range<usize>)->Result<ReaderAssistantKey>{
        let mut p=p.clone();
        p.assistant_selection=Some(BlockSelection{block,start:range.start,end:range.end,dragging:false});
        let s=p.assistant_selection(block).context("Exact selection unavailable")?;
        ReaderAssistantKey::new(s.source,s.anchor,&s.text,None,"a".repeat(64),ReaderAssistantKind::Conversation)
    }
    #[test]fn markdown_rendered_reopens_exact_second_occurrence_cross_style_and_unicode()->Result<()>{
        let raw="# 阅读\n\n中**译**文 😀 重复 重复\n\n尾段\n";
        let temp=tempfile::tempdir()?;let path=temp.path().join("paper.md");std::fs::write(&path,raw)?;
        let p=markdown_file(path.clone(),raw,1)?;
        let (block,rendered)=p.blocks.iter().enumerate().find_map(|(i,b)|block_text(b).filter(|s|s.contains("中译文")).map(|s|(i,s))).context("Missing actual Markdown paragraph")?;
        let start=rendered.find("中译文").unwrap();let end=start+"中译文 😀".len();
        assert_eq!(&rendered[start..end],"中译文 😀");
        let cross=key(&p,block,start..end)?;
        assert!(matches!(&cross.anchor,ReaderAssistantAnchor::MarkdownRendered{..}));
        let first=rendered.find("重复").unwrap();let second=rendered.rfind("重复").unwrap();
        assert!(first<second);
        let first_key=key(&p,block,first..first+"重复".len())?;let second_key=key(&p,block,second..second+"重复".len())?;
        assert_eq!(first_key.selection_sha256,second_key.selection_sha256);
        assert_ne!(first_key.anchor,second_key.anchor);
        let mut reopened=markdown_file(path.clone(),raw,1)?;
        reopened.assistant_jump(&cross)?;
        assert_eq!(reopened.assistant_selection(block).unwrap().text,"中译文 😀");
        reopened.assistant_jump(&second_key)?;
        assert_eq!(reopened.assistant_selection.as_ref().unwrap().range(),second..second+"重复".len());
        assert_eq!(reopened.assistant_selection(block).unwrap().text,"重复");
        assert_eq!(reopened.assistant_selection(block).unwrap().anchor,second_key.anchor);
        // Mid-codepoint Unicode positions cannot become an anchor.
        assert!(key(&p,block,second+1..second+"重复".len()).is_err());
        // Same stored quotation, wrong whole-block hash, source span or
        // attachment version is never silently located by fuzzy search.
        let mut wrong=second_key.clone();
        if let ReaderAssistantAnchor::MarkdownRendered{rendered_block_sha256,..}=&mut wrong.anchor{*rendered_block_sha256="b".repeat(64);}
        assert!(reopened.assistant_jump(&wrong).is_err());
        let mut wrong=second_key.clone();
        if let ReaderAssistantAnchor::MarkdownRendered{source_start,..}=&mut wrong.anchor{*source_start+=1;}
        assert!(reopened.assistant_jump(&wrong).is_err());
        let mut changed_version=markdown_file(path.clone(),raw,2)?;
        assert!(changed_version.assistant_jump(&second_key).is_err());
        let modified=raw.replace("中**译**文","再**译**文");std::fs::write(&path,&modified)?;
        let mut changed_source=markdown_file(path,&modified,1)?;
        assert!(changed_source.assistant_jump(&second_key).is_err());
        Ok(())
    }
    #[test]fn legacy_literal_anchors_remain_exact_and_ambiguous_rejected()->Result<()>{
        let raw="# 文献 **测量**\r\n结果";
        let start=raw.find("测量").unwrap();
        assert_eq!(unique_raw_range(raw,(0,raw.len()),"测量"),Some((start,start+"测量".len())));
        assert!(unique_raw_range(raw,(0,raw.len()),"文献 测量").is_none());
        assert!(unique_raw_range("aaaa",(0,4),"aaa").is_none());
        assert!(unique_raw_range("same same",(0,9),"same").is_none());
        assert!(unique_raw_range("中文",(1,6),"文").is_none());
        let temp=tempfile::tempdir()?;let path=temp.path().join("old.md");std::fs::write(&path,raw)?;
        let mut p=markdown_file(path,raw,1)?;
        let old=ReaderAssistantKey::new(p.assistant_source().unwrap(),ReaderAssistantAnchor::Markdown{start:start as u64,end:(start+"测量".len()) as u64},"测量",None,"a".repeat(64),ReaderAssistantKind::Conversation)?;
        p.assistant_jump(&old)?;
        assert_eq!(p.assistant_selection(p.offset).unwrap().text,"测量");
        Ok(())
    }
}
