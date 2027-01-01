//! Owner-only artifact tabs. No process launches, arbitrary path reads, or
//! host bridge. Every snapshot is tied to a live reviewed workspace READ
//! grant and exact committed mutation digest.
use super::*;
use super::research_panes::{self,Edge,Layout,Requested};
use litshop_plugins::acp::{WorkspaceArtifactKind,WorkspaceArtifactReceipt};
use litshop_research::workspace_artifact::ArtifactSnapshot;
use std::sync::{Arc,Weak};
#[path="artifact_popout_window.rs"]
mod popout;

#[path="artifact_renderer.rs"]
mod renderer;
#[path="artifact_diff.rs"]
mod artifact_diff;
use renderer::{ArtifactRendererProvider,NativeArtifactRenderer,Preview,PreviewBlocker,static_html::{StaticHtmlDocument,Block as HtmlBlock,TextKind as HtmlTextKind}};
const MAX_TABS:usize=8;
const MIN_WIDTH:f32=300.;
#[cfg(test)]
const MAX_WIDTH:f32=680.;
const DEFAULT_WIDTH:f32=420.;
const EDITOR_BG:u32=0xFFFFFF;
const TAB_BG:u32=0xF4F5F6;
const LINE:u32=0xE5E7EB;
fn tr(en:&'static str,zh:&'static str)->&'static str{if i18n::locale()==i18n::Locale::ZhCn{zh}else{en}}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum ViewMode{Source,Preview,Diff,Split}
/// Different editor pages may hold the same immutable committed snapshot.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum ArtifactPage{File,Diff}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum FileKind{Svg,Html,Code,Text}
impl FileKind {
    fn from_name(name:&str)->Self{
        match name.rsplit_once('.').map(|(_,s)|s.to_ascii_lowercase()).as_deref(){
            Some("svg")=>Self::Svg,Some("html"|"htm")=>Self::Html,
            Some("js"|"jsx"|"ts"|"tsx"|"rs"|"py"|"r"|"c"|"h"|"cpp"|"java"|"css"|"json"|"toml"|"yaml"|"yml"|"sh")=>Self::Code,
            _=>Self::Text
        }
    }
    fn icon(self)->&'static str{match self{Self::Svg=>"vector-file",Self::Html=>"browser",Self::Code=>"code-file",Self::Text=>"document"}}
}
struct PreparedArtifact{
    snapshot:ArtifactSnapshot,
    preview:Option<super::super::reader::PageImage>,
    html:Option<StaticHtmlDocument>,
    blocker:Option<PreviewBlocker>,
    source:Option<Arc<Vec<String>>>,
    diff:Option<std::result::Result<Arc<artifact_diff::View>,artifact_diff::Unavailable>>,
}
impl PreparedArtifact{
    fn new(snapshot:ArtifactSnapshot)->Self{
        // Already in the artifact background worker. No re-comparison or
        // line formatting per frame, and no second read of workspace bytes.
        let source=safe_lines(snapshot.bytes()).map(Arc::new);
        // A real durable Create receipt proves absence, not unknown old
        // content. Replace without retained bytes and Restore never infer it.
        let baseline=snapshot.previous_bytes().or_else(||(snapshot.receipt().kind==WorkspaceArtifactKind::Create
            &&snapshot.receipt().before_sha256.is_none()).then_some(&[][..]));
        let diff=baseline.map(|old|artifact_diff::compare(old,snapshot.bytes()).map(Arc::new));
        match NativeArtifactRenderer.preview(&snapshot){
            Preview::SourceOnly(blocker)=>Self{snapshot,preview:None,html:None,blocker:Some(blocker),source,diff},
            Preview::NativeHtml(html)=>Self{snapshot,preview:None,html:Some(html),blocker:None,source,diff},
            Preview::NativeSvg(raster)=>{
                let mut rgba=raster.rgba;
                for p in rgba.chunks_exact_mut(4){p.swap(0,2);}
                let preview=image::RgbaImage::from_raw(raster.width,raster.height,rgba).map(|img|{
                    super::super::reader::PageImage{image:Arc::new(gpui::RenderImage::new(smallvec::smallvec![image::Frame::new(img)])),width:raster.width,height:raster.height}
                });
                let blocker=preview.is_none().then_some(PreviewBlocker::RestrictedSvg);
                Self{snapshot,preview,html:None,blocker,source,diff}
            }
        }
    }
}
struct ArtifactTab {
    artifact:Arc<PreparedArtifact>,
    page:ArtifactPage,
    mode:ViewMode,
    superseded:Option<WorkspaceArtifactReceipt>,
    source_list:gpui::ListState,
    diff_list:gpui::ListState,
    split_list:gpui::ListState,
}
impl ArtifactTab {
    fn new(artifact:Arc<PreparedArtifact>,page:ArtifactPage)->Self{
        let source_count=artifact.source.as_ref().map_or(0,|lines|lines.len());
        let diff=artifact.diff.as_ref().and_then(|d|d.as_ref().ok());
        let diff_count=diff.map_or(0,|d|d.rows.len());let split_count=diff.map_or(0,|d|d.split.len());
        Self{artifact,page,mode:if page==ArtifactPage::Diff{ViewMode::Diff}else{ViewMode::Source},superseded:None,
            source_list:gpui::ListState::new(source_count,gpui::ListAlignment::Top,px(140.)),
            diff_list:gpui::ListState::new(diff_count,gpui::ListAlignment::Top,px(140.)),
            split_list:gpui::ListState::new(split_count,gpui::ListAlignment::Top,px(140.))}
    }
    fn tooltip(&self)->String{
        let r=self.artifact.snapshot.receipt();
        let mut tip=format!("{}\n{}: {}\n{}: {}\n{}: {}",approval_visible(&r.path),
            tr("Verified snapshot SHA-256","已验证快照 SHA-256"),r.sha256,
            tr("Receipt","凭据"),r.receipt_id,tr("Project generation","项目版本"),r.generation);
        if let Some(new)=&self.superseded{
            tip.push_str(&format!("\n{}\n{}: {}\n{}: {}",tr("New committed receipt; this tab is an older snapshot. Open the new artifact link.","已有新提交，此标签显示旧快照。请打开新的文件链接。"),
                tr("New SHA-256","新 SHA-256"),new.sha256,tr("New receipt","新凭据"),new.receipt_id));
        }
        tip
    }
}
/// The floating view borrows the existing dock only. The identity is local
/// UI state, never serialized or supplied to an Agent/model/HostBridge.
struct PopoutBinding{
    token:Arc<()>,
    window:Option<gpui::AnyWindowHandle>,
    lease:Option<Weak<litshop_research::ResearchSessionLease>>,
    graph:Option<(PathBuf,String,u64)>,
    requires_host:bool,
}
fn same_popout_lease(prior:Option<&Weak<litshop_research::ResearchSessionLease>>,current:Option<&Arc<litshop_research::ResearchSessionLease>>)->bool{
    match(prior,current){
        (None,None)=>true,
        (Some(prior),Some(current))=>prior.ptr_eq(&Arc::downgrade(current))&&current.is_live(),
        _=>false,
    }
}
fn same_popout_graph(prior:Option<&(PathBuf,String,u64)>,current:Option<&(PathBuf,String,u64)>)->bool{
    // Closing this graph tab is allowed; a different/opened graph is a new
    // scope, requiring the owner to open the dock again explicitly.
    current.is_none()||prior==current
}
#[derive(Default)]
pub(super) struct ArtifactDock {
    tabs:Vec<ArtifactTab>,
    selected:Option<usize>,
    hovered:Option<usize>,
    graph_selected:bool,
    graph_hovered:bool,
    width:Option<f32>,
    collapsed:bool,
    owner_lease:Option<Weak<litshop_research::ResearchSessionLease>>,
    pending:Option<mpsc::Receiver<Result<(PreparedArtifact,ArtifactPage)>>>,
    error:Option<&'static str>,
    popout:Option<PopoutBinding>,
}
impl ArtifactDock{
    pub(super) fn dock_width(&self)->Option<f32>{
        (!self.tabs.is_empty()||self.pending.is_some()||self.error.is_some()).then_some(self.width.unwrap_or(DEFAULT_WIDTH))
    }
    fn release_popout(&mut self,token:&Arc<()>)->bool{
        if !self.popout.as_ref().is_some_and(|p|Arc::ptr_eq(&p.token,token)){return false;}
        self.popout=None;self.hovered=None;self.graph_hovered=false;true
    }
    fn content_current(&self,lease:Option<&Arc<litshop_research::ResearchSessionLease>>)->bool{
        self.owner_lease.as_ref().zip(lease).is_some_and(|(held,live)|held.ptr_eq(&Arc::downgrade(live))&&live.is_live())
    }
    fn clear(&mut self){self.tabs.clear();self.selected=None;self.hovered=None;self.pending=None;self.error=None;self.owner_lease=None;}
    fn close(&mut self,index:usize){
        if index>=self.tabs.len(){return;}
        self.tabs.remove(index);self.hovered=None;
        self.selected=if self.tabs.is_empty(){None}else{Some(match self.selected.unwrap_or(0){s if s>index=>s-1,s=>s.min(self.tabs.len()-1)})};
        if self.tabs.is_empty(){self.pending=None;self.error=None;}
    }
    fn insert(&mut self,artifact:PreparedArtifact,page:ArtifactPage){
        self.insert_shared(Arc::new(artifact),page);
    }
    fn insert_shared(&mut self,artifact:Arc<PreparedArtifact>,page:ArtifactPage){
        let snapshot=&artifact.snapshot;
        let superseded=self.tabs.iter().find(|tab|tab.artifact.snapshot.receipt()==snapshot.receipt()).and_then(|tab|tab.superseded.clone());
        let existing=self.tabs.iter().position(|tab|{
            let a=tab.artifact.snapshot.receipt();let b=snapshot.receipt();
            tab.page==page&&a.project_id==b.project_id&&a.generation==b.generation&&a.path==b.path
        });
        if let Some(i)=existing{
            let tab=&mut self.tabs[i];
            if tab.artifact.snapshot.receipt()!=snapshot.receipt() {
                *tab=ArtifactTab::new(artifact,page);tab.superseded=superseded;
            }
            self.selected=Some(i);return;
        }
        if self.tabs.len()>=MAX_TABS{self.error=Some(tr("Close a tab first","请先关闭一个标签"));return;}
        let mut tab=ArtifactTab::new(artifact,page);tab.superseded=superseded;self.tabs.push(tab);
        self.selected=Some(self.tabs.len()-1);
    }
    fn observe_latest(&mut self,receipts:&[WorkspaceArtifactReceipt])->bool{
        let mut changed=false;
        for tab in &mut self.tabs{
            let current=tab.artifact.snapshot.receipt();
            let latest=receipts.iter().rev().find(|r|r.project_id==current.project_id&&
                r.generation==current.generation&&r.path==current.path);
            if let Some(latest)=latest{
                let new=(latest.receipt_id!=current.receipt_id).then(||latest.clone());
                if tab.superseded!=new{tab.superseded=new;changed=true;}
            }
        }
        changed
    }
    fn open(&mut self,lease:Arc<litshop_research::ResearchSessionLease>,receipt:WorkspaceArtifactReceipt,page:ArtifactPage){
        if !self.content_current(Some(&lease)){self.clear();}
        self.owner_lease=Some(Arc::downgrade(&lease));
        self.error=None;
        self.collapsed=false;
        self.graph_selected=false;
        if self.pending.is_some(){return;}
        let(tx,rx)=mpsc::sync_channel(1);
        self.pending=Some(rx);
        std::thread::spawn(move||{
            let result=lease.read_workspace_artifact(receipt).map(PreparedArtifact::new);
            // Do not release prepared content after revocation, even during
            // the optional preview conversion.
            let result=result.and_then(|artifact|{anyhow::ensure!(lease.authorized(),"artifact authority changed");Ok((artifact,page))});
            let _=tx.send(result);
        });
    }
    fn poll(&mut self,lease:Option<&Arc<litshop_research::ResearchSessionLease>>)->bool{
        if !self.content_current(lease){
            let changed=self.dock_width().is_some();self.clear();return changed;
        }
        let Some(rx)=&self.pending else{return false};
        let result=match rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return false,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("artifact worker unavailable"))};
        self.pending=None;
        match result{Ok((artifact,page))=>self.insert(artifact,page),Err(_)=>self.error=Some(tr("Artifact unavailable or changed","文件不可用或已变更"))}
        true
    }
}
fn receipt_for(card:&research_activity::Card)->Option<WorkspaceArtifactReceipt>{
    if card.origin==Origin::Native&&card.phase==Phase::Returned{
        return card.receipt.as_ref()?.artifact.clone();
    }
    if card.origin==Origin::Xml&&matches!(card.phase,Phase::Returned|Phase::ReviewResult|Phase::Withheld){
        return WorkspaceArtifactReceipt::from_committed_result(&card.name,card.result.as_ref()?);
    }
    None
}
fn safe_lines(bytes:&[u8])->Option<Vec<String>>{
    if let Ok(text)=std::str::from_utf8(bytes){
        let mut lines=Vec::new();
        for line in text.split('\n'){
            if lines.len()>=4096{return None;}
            lines.push(approval_visible(line));
        }
        Some(lines)
    }else{Some(bytes.chunks(16).map(|b|b.iter().map(|x|format!("{x:02x}")).collect::<Vec<_>>().join(" ")).collect())}
}
pub(super) struct ResearchPaneDrag{edge:Edge,layout:Layout,requested:Requested,active:String}
struct EmptyDrag;
impl Render for EmptyDrag{fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{div()}}
fn mini(id:impl Into<ElementId>,icon:&'static str,tip:&'static str,active:bool)->gpui::Stateful<Div>{
    div().id(id).size(px(24.)).flex_shrink_0().flex().justify_center().items_center().rounded_sm()
        .bg(rgb(if active{0xE6EAF0}else{EDITOR_BG})).cursor_pointer().hover(|s|s.bg(rgb(0xE2E6EA)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip).build(window,cx))
        .child(ds::icon(icon,ds::INK,14.))
}

impl AgentWindow{
    pub(super) fn poll_artifact_docks(&mut self)->bool{
        let mut changed=false;
        for c in self.conversations.values_mut(){
            changed|=c.artifacts.poll(c.research_lease.as_ref());
            if !c.artifacts.tabs.is_empty(){
                let receipts=c.activity.cards.iter().filter_map(receipt_for).collect::<Vec<_>>();
                changed|=c.artifacts.observe_latest(&receipts);
            }
        }
        changed
    }
    pub(super) fn render_artifact_link(&self,card:&research_activity::Card,c:&Conversation,cx:&mut Context<Self>)->Option<Div>{
        let receipt=receipt_for(card)?;
        let lease=c.research_lease.as_ref()?.clone();
        if !lease.is_live()||!lease.tool_names().iter().any(|n|n=="read_workspace_file"){return None;}
        let path=approval_visible(&receipt.path);let name=receipt.path.rsplit('/').next().unwrap_or(&receipt.path);
        let mut row=div().flex().min_w_0().items_center().gap_2();
        for page in [ArtifactPage::File,ArtifactPage::Diff]{
            let id=c.id.clone();let call=card.id.clone();let lease=lease.clone();let receipt=receipt.clone();
            let title=if page==ArtifactPage::File{approval_visible(name)}else{tr("Diff","差异").into()};
            let icon=if page==ArtifactPage::File{FileKind::from_name(name).icon()}else{"diff"};
            let tip=if page==ArtifactPage::File{path.clone()}else{tr("Open verified change in the right editor","在右侧编辑器打开已验证差异").into()};
            row=row.child(div().id((ElementId::from(if page==ArtifactPage::File{"artifact-link"}else{"artifact-diff-link"}),SharedString::from(call)))
                .flex().items_center().min_w_0().gap_1().text_sm().text_color(rgb(ds::ACCENT)).cursor_pointer()
                .hover(|s|s.bg(rgb(0xEAF0F8))).child(ds::icon(icon,ds::ACCENT,14.))
                .child(div().truncate().child(title))
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                .on_click(cx.listener(move|this,_,_,cx|{
                    if this.active==id{
                        if let Some(c)=this.conversations.get_mut(&id){
                            if c.research_lease.as_ref().is_some_and(|l|Arc::ptr_eq(l,&lease)&&l.is_live()){
                                c.artifacts.open(lease.clone(),receipt.clone(),page);
                            }
                        }
                    }
                    cx.notify();
                })));
        }
        Some(row)
    }
    fn pane_requested(&self)->Requested{
        Requested{left:self.sidebar_width,right:self.conversations.get(&self.active).and_then(|c|c.artifacts.width).unwrap_or(research_panes::RIGHT_DEFAULT)}
    }
    fn pane_dock_available(&self)->bool{
        if self.floating||self.config_open||self.project_navigation_blocked(){return false;}
        self.conversations.get(&self.active).is_some_and(|c|c.artifacts.popout.is_none()&&
            (self.research_graph_binding().is_some()||c.artifacts.content_current(c.research_lease.as_ref())&&c.artifacts.dock_width().is_some()))
    }
    pub(super) fn research_pane_layout(&self,viewport:f32)->Layout{
        let show=!self.config_open&&!self.project_navigation_blocked();
        let left_open=show&&!self.sidebar_collapsed;
        // Existing chat header supplies its own expand control. Board and
        // project views need an independent reopen rail when navigation hides.
        let left_reopen=show&&self.sidebar_collapsed&&self.project_ui.is_open();
        let right_available=self.pane_dock_available();
        let right_folded=self.conversations.get(&self.active).is_some_and(|c|c.artifacts.collapsed);
        Layout::new(viewport,self.embedded,self.floating,self.pane_requested(),left_open,left_reopen,right_available,right_folded)
    }
    pub(super) fn research_dock_width(&self,viewport:f32)->Option<f32>{
        let width=self.research_pane_layout(viewport).right;(width>0.).then_some(width)
    }
    pub(super) fn research_pane_handle(&self,edge:Edge,layout:Layout,cx:&mut Context<Self>)->gpui::Stateful<Div>{
        let id=match edge{Edge::Left=>"research-left-resize",Edge::Right=>"artifact-resize"};
        let handle=div().id(id).group(id).h_full().flex().flex_shrink_0().justify_center().w(px(if edge==Edge::Left{8.}else{4.}))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_down(gpui::MouseButton::Left,cx.listener(|this,event:&gpui::MouseDownEvent,_,_|{this.pane_drag_pointer_x=f32::from(event.position.x);}))
            .on_drag(ResearchPaneDrag{edge,layout,requested:self.pane_requested(),active:self.active.clone()},|_,_,_,cx|cx.new(|_|EmptyDrag))
            .child(div().w(px(1.)).h_full().group_hover(id,|s|s.bg(rgb(ds::MUTED))));
        if edge==Edge::Left{handle.absolute().right_0().top_0()}else{handle.bg(rgb(LINE))}
    }
    pub(super) fn research_pane_drag_move(&mut self,event:&gpui::DragMoveEvent<ResearchPaneDrag>,window:&mut Window,cx:&mut Context<Self>){
        let drag=event.drag(cx);let now=self.research_pane_layout(f32::from(window.viewport_size().width));
        if self.active!=drag.active||self.config_open||self.project_navigation_blocked()||
            (now.total-drag.layout.total).abs()>1.||now.left_rail!=drag.layout.left_rail||now.right_rail!=drag.layout.right_rail
            ||(now.left>0.)!=(drag.layout.left>0.)||(now.right>0.)!=(drag.layout.right>0.){return;}
        let next=drag.layout.dragged(drag.requested,drag.edge,f32::from(event.event.position.x)-self.pane_drag_pointer_x);
        if self.pane_requested()!=next{
            self.sidebar_width=next.left;
            if let Some(c)=self.conversations.get_mut(&self.active){c.artifacts.width=Some(next.right);}
            cx.notify();
        }
    }
    pub(super) fn select_research_graph_tab(&mut self){
        self.chat_filing.cancel_open();
        if let Some(c)=self.conversations.get_mut(&self.active){c.artifacts.collapsed=false;c.artifacts.graph_selected=true;c.artifacts.graph_hovered=false;}
    }
    pub(super) fn render_artifact_dock(&self,viewport:f32,cx:&mut Context<Self>)->Option<Div>{
        let c=self.conversations.get(&self.active)?;
        let layout=self.research_pane_layout(viewport);
        if layout.right_rail>0.{
            let id=c.id.clone();
            return Some(div().w(px(layout.right_rail)).h_full().flex_shrink_0().flex().flex_col().items_center().py_1().bg(rgb(TAB_BG)).border_l_1().border_color(rgb(LINE))
                .child(mini("artifact-expand","sidebar",tr("Expand preview","展开预览"),false).on_click(cx.listener(move|this,_,_,cx|{
                    if this.active==id&&this.pane_dock_available(){if let Some(c)=this.conversations.get_mut(&id){c.artifacts.collapsed=false;}cx.notify();}
                }))));
        }
        let width=self.research_dock_width(viewport)?;
        let panel=div().w(px(width)).min_w(px(MIN_WIDTH)).flex_shrink_0().h_full().min_h_0().flex()
            .child(self.research_pane_handle(Edge::Right,layout,cx));
        Some(panel.child(self.render_dock_body(c,width,false,cx)))
    }
    fn popout_can_show(&self,id:&str,token:&Arc<()>)->bool{
        if self.closing.load(Ordering::Acquire)||self.active!=id||self.config_open||self.floating||self.project_navigation_blocked(){return false;}
        let Some(c)=self.conversations.get(id)else{return false};
        let Some(binding)=c.artifacts.popout.as_ref().filter(|p|Arc::ptr_eq(&p.token,token))else{return false};
        if binding.requires_host&&self.research_control.is_none(){return false;}
        if !same_popout_lease(binding.lease.as_ref(),c.research_lease.as_ref().filter(|l|l.is_live())){return false;}
        let graph=self.research_graph_binding();
        if !same_popout_graph(binding.graph.as_ref(),graph.as_ref()){return false;}
        graph.is_some()||c.artifacts.content_current(c.research_lease.as_ref())&&!c.artifacts.tabs.is_empty()
    }
    /// Reject queued callbacks from the old surface after a view transfer,
    /// context switch, or reopen. A stale tab cannot mutate the new view.
    fn dock_view_current(&self,id:&str,token:Option<&Arc<()>>)->bool{
        if let Some(token)=token{return self.popout_can_show(id,token);}
        self.active==id&&!self.config_open&&!self.floating&&!self.project_navigation_blocked()&&self.conversations.get(id).is_some_and(|c|c.artifacts.popout.is_none()&&!c.artifacts.collapsed)
    }
    fn release_popout(&mut self,id:&str,token:&Arc<()>,cx:&mut Context<Self>){
        if let Some(dock)=self.conversations.get_mut(id).map(|c|&mut c.artifacts){
            if dock.release_popout(token){cx.notify();}
        }
    }
    fn render_popout_dock(&mut self,id:&str,token:&Arc<()>,width:f32,cx:&mut Context<Self>)->Option<Div>{
        if !self.popout_can_show(id,token){self.release_popout(id,token,cx);return None;}
        let c=self.conversations.get(id)?;
        Some(self.render_dock_body(c,width.max(MIN_WIDTH),true,cx))
    }
    fn open_research_popout(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.floating&&!self.config_open&&!self.project_navigation_blocked(),"Research preview is unavailable during review");
        let id=self.active.clone();let graph=self.research_graph_binding();
        let c=self.conversations.get_mut(&id).context("Research preview conversation is unavailable")?;
        if let Some(binding)=&c.artifacts.popout{
            if let Some(handle)=binding.window{let _=handle.update(cx,|_,window,_|window.activate_window());}
            return Ok(());
        }
        anyhow::ensure!(graph.is_some()||c.artifacts.content_current(c.research_lease.as_ref())&&!c.artifacts.tabs.is_empty(),"There is no verified research preview to detach");
        let token=Arc::new(());
        c.artifacts.popout=Some(PopoutBinding{token:token.clone(),window:None,lease:c.research_lease.as_ref().filter(|l|l.is_live()).map(Arc::downgrade),graph,requires_host:self.research_control.is_some()});
        // Opening a GPUI window paints once synchronously. Defer until this
        // owner entity is free; the newly created view can render actual
        // content on its first paint, not an unrelated empty Agent window.
        let owner=cx.weak_entity();let display=window.display(cx).map(|d|d.id());
        cx.defer(move|app|{
            let allowed=owner.update(app,|this,_|this.popout_can_show(&id,&token)).unwrap_or(false);
            if !allowed{let _=owner.update(app,|this,cx|this.release_popout(&id,&token,cx));return;}
            match popout::open(owner.clone(),id.clone(),token.clone(),display,app){
                Ok(handle)=>{
                    let attached=owner.update(app,|this,cx|{
                        if !this.popout_can_show(&id,&token){this.release_popout(&id,&token,cx);return false;}
                        let Some(binding)=this.conversations.get_mut(&id).and_then(|c|c.artifacts.popout.as_mut())else{return false};
                        binding.window=Some(handle);cx.notify();true
                    }).unwrap_or(false);
                    if attached{let _=handle.update(app,|_,window,_|window.refresh());}
                    else{let _=handle.update(app,|_,window,_|window.remove_window());}
                }
                Err(_)=>{let _=owner.update(app,|this,cx|{this.release_popout(&id,&token,cx);this.report(Err(anyhow!(tr("Could not open the research preview.","无法打开研究预览。"))),cx);});}
            }
        });cx.notify();Ok(())
    }
    fn render_dock_body(&self,c:&Conversation,width:f32,floating:bool,cx:&mut Context<Self>)->Div{
        let dock=&c.artifacts;
        let artifact_live=dock.content_current(c.research_lease.as_ref());
        let graph_binding=self.research_graph_binding();let graph=graph_binding.is_some();
        let view_token=if floating{dock.popout.as_ref().map(|p|p.token.clone())}else{None};
        let graph_active=graph&&(dock.graph_selected||!artifact_live||dock.selected.is_none()&&dock.pending.is_none()&&dock.error.is_none());
        let mut body=div().flex_1().min_w_0().h_full().min_h_0().flex().flex_col().bg(rgb(EDITOR_BG));
        let mut strip=div().flex().h(px(24.)).flex_shrink_0().bg(rgb(TAB_BG)).border_b_1().border_color(rgb(LINE));
        let graph_title=self.research_graph_title().unwrap_or_else(||tr("Research graph","研究图").into());
        let graph_id=c.id.clone();let graph_hover_id=c.id.clone();let graph_close_id=c.id.clone();
        let graph_select_scope=graph_binding.clone();let graph_close_scope=graph_binding.clone();
        let graph_hover_token=view_token.clone();let graph_select_token=view_token.clone();let graph_close_token=view_token.clone();
        let graph_tab=graph.then(||div().id("research-graph-tab").flex().items_center().h_full().w(px(126.)).flex_shrink_0().px_1().gap_1()
            .bg(rgb(if graph_active{EDITOR_BG}else{TAB_BG})).border_r_1().border_color(rgb(LINE))
            .on_hover(cx.listener(move|this,inside:&bool,_,cx|{if this.dock_view_current(&graph_hover_id,graph_hover_token.as_ref()){if let Some(c)=this.conversations.get_mut(&graph_hover_id){c.artifacts.graph_hovered=*inside;cx.notify();}}}))
            .child(div().id("research-graph-tab-select").flex_1().min_w_0().flex().items_center().gap_1().text_xs().cursor_pointer()
                .child(ds::icon("grid",ds::ACCENT,13.)).child(div().truncate().child(tr("Graph","研究图")))
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(graph_title.clone()).build(window,cx))
                .on_click(cx.listener(move|this,_,_,cx|{if this.dock_view_current(&graph_id,graph_select_token.as_ref())&&this.research_graph_binding()==graph_select_scope{this.select_research_graph_tab();cx.notify();}})))
            .child(div().w(px(24.)).children((graph_active||dock.graph_hovered).then(||mini("research-graph-tab-close","close",tr("Close tab","关闭标签"),false).on_click(cx.listener(move|this,_,_,cx|{if this.dock_view_current(&graph_close_id,graph_close_token.as_ref())&&this.research_graph_binding()==graph_close_scope{this.close_research_graph();cx.notify();}}))))));
        strip=strip.child(div().id("artifact-tabs").flex_1().min_w_0().overflow_x_scroll().flex().items_center()
            .children(graph_tab)
            .children(dock.tabs.iter().enumerate().filter(|_|artifact_live).map(|(i,tab)|{
                let active=!graph_active&&dock.selected==Some(i);let show_close=active||dock.hovered==Some(i);
                let snapshot=&tab.artifact.snapshot;let path=tab.tooltip();let id=c.id.clone();let hover_id=id.clone();let close_id=id.clone();
                let hover_token=view_token.clone();let select_token=view_token.clone();let close_token=view_token.clone();
                let receipt=snapshot.receipt().receipt_id.clone();let close_receipt=receipt.clone();let page=tab.page;
                let hover_receipt=receipt.clone();
                div().id(("artifact-tab",i)).flex().items_center().h_full().w(px(156.)).flex_shrink_0().px_1().gap_1().bg(rgb(if active{EDITOR_BG}else{TAB_BG}))
                    .border_r_1().border_color(rgb(LINE)).on_hover(cx.listener(move|this,inside:&bool,_,cx|{
                        if this.dock_view_current(&hover_id,hover_token.as_ref()){if let Some(c)=this.conversations.get_mut(&hover_id){if c.artifacts.content_current(c.research_lease.as_ref())&&c.artifacts.tabs.get(i).is_some_and(|t|t.page==page&&t.artifact.snapshot.receipt().receipt_id==hover_receipt){if *inside{c.artifacts.hovered=Some(i);}else if c.artifacts.hovered==Some(i){c.artifacts.hovered=None;}cx.notify();}}}
                    }))
                    .child(div().id(("artifact-tab-select",i)).flex_1().min_w_0().flex().items_center().gap_1().text_xs().cursor_pointer()
                        .child(ds::icon(if page==ArtifactPage::Diff{"diff"}else{FileKind::from_name(snapshot.file_name()).icon()},ds::ACCENT,13.))
                        .child(div().flex_1().min_w_0().truncate().child(if page==ArtifactPage::Diff{format!("{} · {}",tr("Diff","差异"),approval_visible(snapshot.file_name()))}else{approval_visible(snapshot.file_name())}))
                        .children(tab.superseded.as_ref().map(|_|div().text_color(rgb(0xB45309)).child(tr("Old","旧版"))))
                        .children(tab.superseded.is_none().then(||snapshot.change_mark()).flatten().map(|mark|div().text_color(rgb(0x177245)).child(mark)))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(path.clone()).build(window,cx))
                        .on_click(cx.listener(move|this,_,_,cx|{if this.dock_view_current(&id,select_token.as_ref()){if let Some(c)=this.conversations.get_mut(&id){if c.artifacts.content_current(c.research_lease.as_ref())&&c.artifacts.tabs.get(i).is_some_and(|t|t.page==page&&t.artifact.snapshot.receipt().receipt_id==receipt){c.artifacts.selected=Some(i);c.artifacts.graph_selected=false;}}cx.notify();}})))
                    .child(div().w(px(24.)).children(show_close.then(||mini(("artifact-tab-close",i),"close",tr("Close tab","关闭标签"),false)
                        .on_click(cx.listener(move|this,_,_,cx|{if this.dock_view_current(&close_id,close_token.as_ref()){if let Some(c)=this.conversations.get_mut(&close_id){if c.artifacts.content_current(c.research_lease.as_ref())&&c.artifacts.tabs.get(i).is_some_and(|t|t.page==page&&t.artifact.snapshot.receipt().receipt_id==close_receipt){c.artifacts.close(i);}}cx.notify();}})))))
            })));
        if !floating{
            let collapse_id=c.id.clone();
            strip=strip.child(mini("artifact-collapse","sidebar",tr("Collapse preview","折叠预览"),false).on_click(cx.listener(move|this,_,_,cx|{
                if this.dock_view_current(&collapse_id,None){if let Some(c)=this.conversations.get_mut(&collapse_id){c.artifacts.collapsed=true;}cx.notify();}
            })));
        }
        if !floating&&(graph||artifact_live&&!dock.tabs.is_empty()){
            let popout_id=c.id.clone();
            strip=strip.child(mini("artifact-popout","popout",tr("Open in floating window","浮动展示"),false)
                .tab_index(0).on_click(cx.listener(move|this,_,window,cx|{if this.dock_view_current(&popout_id,None){let result=this.open_research_popout(window,cx);this.report(result,cx);}})));
        }
        if graph_active{
            body=body.child(strip).children(self.render_research_graph_body(cx));
        }else if let Some(i)=dock.selected.filter(|i|artifact_live&&*i<dock.tabs.len()){
            let tab=&dock.tabs[i];let mode=tab.mode;
            let page=tab.page;
            if page==ArtifactPage::File{
                for (view,icon,label,available) in [(ViewMode::Source,"code-file",tr("Source","源码"),true),(ViewMode::Preview,"region",tr("Preview","预览"),tab.artifact.preview.is_some()||tab.artifact.html.is_some()||tab.artifact.blocker.is_some_and(|b|b!=PreviewBlocker::UnsupportedType))]{
                    if !available{continue;}
                    let id=c.id.clone();let mode_token=view_token.clone();let receipt=tab.artifact.snapshot.receipt().receipt_id.clone();
                    strip=strip.child(mini(("artifact-mode",view as usize),icon,label,mode==view).on_click(cx.listener(move|this,_,_,cx|{
                        if this.dock_view_current(&id,mode_token.as_ref()){if let Some(c)=this.conversations.get_mut(&id){
                            if c.artifacts.content_current(c.research_lease.as_ref()){if let Some(tab)=c.artifacts.tabs.get_mut(i).filter(|tab|tab.page==page&&tab.artifact.snapshot.receipt().receipt_id==receipt){tab.mode=view;cx.notify();}}
                        }}
                    })));
                }
                let id=c.id.clone();let token=view_token.clone();let receipt=tab.artifact.snapshot.receipt().receipt_id.clone();
                strip=strip.child(mini("artifact-open-diff","diff",tr("Open Diff tab","打开差异标签"),false).on_click(cx.listener(move|this,_,_,cx|{
                    if this.dock_view_current(&id,token.as_ref()){if let Some(c)=this.conversations.get_mut(&id){
                        if c.artifacts.content_current(c.research_lease.as_ref()){
                            if let Some(artifact)=c.artifacts.tabs.get(i).filter(|tab|tab.page==ArtifactPage::File&&tab.artifact.snapshot.receipt().receipt_id==receipt).map(|tab|tab.artifact.clone()){
                                c.artifacts.graph_selected=false;c.artifacts.insert_shared(artifact,ArtifactPage::Diff);cx.notify();
                            }
                        }
                    }}
                })));
            }else{
                for (view,label) in [(ViewMode::Diff,tr("Unified","统一")),(ViewMode::Split,tr("Split","并排"))]{
                    if !tab.artifact.diff.as_ref().is_some_and(|v|v.is_ok()){continue;}
                    let id=c.id.clone();let mode_token=view_token.clone();let receipt=tab.artifact.snapshot.receipt().receipt_id.clone();
                    strip=strip.child(div().id(("artifact-mode",view as usize)).h_full().flex_shrink_0().px_2().flex().items_center().text_xs()
                        .bg(rgb(if mode==view{EDITOR_BG}else{TAB_BG})).cursor_pointer().hover(|d|d.bg(rgb(0xE2E6EA))).child(label)
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.dock_view_current(&id,mode_token.as_ref()){if let Some(c)=this.conversations.get_mut(&id){
                                if c.artifacts.content_current(c.research_lease.as_ref()){if let Some(tab)=c.artifacts.tabs.get_mut(i).filter(|tab|tab.page==page&&tab.artifact.snapshot.receipt().receipt_id==receipt){tab.mode=view;cx.notify();}}
                            }}
                        })));
                }
            }
            body=body.child(strip);
            let r=tab.artifact.snapshot.receipt();
            body=body.child(div().flex().items_center().min_w_0().h(px(25.)).flex_shrink_0().px_2().border_b_1().border_color(rgb(LINE))
                .child(div().id("artifact-relative-path").flex_1().truncate().text_xs().text_color(rgb(ds::MUTED)).child(approval_visible(&r.path.replace('/',"  ›  ")))
                    .tooltip({let tip=tab.tooltip();move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)})));
            let mut content=div().id("artifact-content").flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().p_2();
            match mode{
                ViewMode::Preview=>{
                    if let Some(preview)=&tab.artifact.preview{
                        let factor=((width-24.)/preview.width as f32).min(1.);
                        content=content.child(gpui::img(preview.image.clone()).w(px(preview.width as f32*factor)).h(px(preview.height as f32*factor)));
                    }else if let Some(html)=&tab.artifact.html{
                        content=content.child(render_static_html(html));
                    }else{
                        content=content.child(muted(match tab.artifact.blocker{
                            Some(PreviewBlocker::InteractiveDriverUnavailable)=>tr("Isolated interactive renderer unavailable. Source only.","隔离交互渲染器不可用，仅显示源码。"),
                            Some(PreviewBlocker::RestrictedHtml)=>tr("HTML is outside the bounded static subset. Source only.","HTML 超出静态预览范围，仅显示源码。"),
                            _=>tr("SVG preview is outside the safe subset.","SVG 超出安全预览范围。"),
                        }));
                    }
                }
                ViewMode::Diff|ViewMode::Split=>{
                    match tab.artifact.diff.as_ref(){
                        Some(Ok(diff))=>{
                            let view=diff.clone();let hex=view.mode==artifact_diff::Mode::Hex;let label=if hex{tr("Blocks","分块")}else{tr("Lines","行数")};
                            let counts=format!("{label}  +{}  −{}",view.additions,view.removals);
                            // A fixed header plus native virtual rows preserves
                            // both offsets and all text, even for long code.
                            let row_width=artifact_row_width(width);
                            content=content.overflow_hidden().gap_1()
                                .child(div().h(px(22.)).flex_shrink_0().flex().items_center().gap_1().text_xs().text_color(rgb(ds::MUTED))
                                    .child(div().id("artifact-diff-counts").flex_1().child(counts).tooltip(move|window,cx|{
                                        gpui_component::tooltip::Tooltip::new(if hex{tr("Exact 16-byte blocks; hexadecimal offsets","精确16字节块；十六进制偏移")}else{tr("Exact line insertions/removals; LF/CRLF/EOF distinguish line endings","精确增删行；LF、CRLF、EOF 区分行尾")}).build(window,cx)
                                    })));
                            if mode==ViewMode::Split{
                                let half=split_cell_width(row_width);
                                content=content.child(div().w(px(row_width)).h(px(22.)).flex_shrink_0().flex().items_center().gap(px(SPLIT_GAP)).text_xs().text_color(rgb(ds::MUTED))
                                    .child(div().w(px(half)).child(tr("Before","修改前")))
                                    .child(div().w(px(half)).child(tr("After","修改后"))))
                                    .child(gpui::list(tab.split_list.clone(),move|index,_,_|{
                                        view.split.get(index).map(|pair|split_line(pair,&view,row_width)).unwrap_or_else(div).into_any_element()
                                    }).flex_1().min_h_0().w_full());
                            }else{
                                content=content.child(div().h(px(22.)).flex_shrink_0().flex().items_center().gap_1().text_xs().text_color(rgb(ds::MUTED))
                                    .child(div().w(px(DIFF_NUMBER_WIDTH)).child(if hex{tr("Old","旧址")}else{tr("Old","旧行")}))
                                    .child(div().w(px(DIFF_NUMBER_WIDTH)).child(if hex{tr("New","新址")}else{tr("New","新行")})))
                                    .child(gpui::list(tab.diff_list.clone(),move|index,_,_|{
                                        view.rows.get(index).map(|row|diff_line(row,view.mode,row_width)).unwrap_or_else(div).into_any_element()
                                    }).flex_1().min_h_0().w_full());
                            }
                        }
                        unavailable=>{
                            let message=match unavailable{
                                Some(Err(artifact_diff::Unavailable::Rows))=>tr("Diff exceeds line/block budget.","差异超出行数或分块上限。"),
                                Some(Err(artifact_diff::Unavailable::Cost))=>tr("Exact diff exceeds comparison budget.","精确差异超出比较预算。"),
                                _=>tr("Verified prior bytes unavailable; no before/after comparison.","无法取得已验证的修改前内容，不能进行前后比较。"),
                            };
                            content=content.child(muted(message)).child(muted(tr("Verified current snapshot only","仅显示已验证的当前快照")));
                            if let Some(lines)=tab.artifact.source.as_ref(){
                                let lines=lines.clone();let row_width=artifact_row_width(width);
                                content=content.overflow_hidden().child(gpui::list(tab.source_list.clone(),move|index,_,_|{
                                    lines.get(index).map(|s|code_line(&(index+1).to_string(),s,EDITOR_BG,row_width)).unwrap_or_else(div).into_any_element()
                                }).flex_1().min_h_0().w_full());
                            }else{content=content.child(muted(tr("Source exceeds line budget.","源码超出行数上限。")));}
                        }
                    }
                }
                ViewMode::Source=>{
                    if let Some(lines)=tab.artifact.source.as_ref(){
                        let lines=lines.clone();
                        let row_width=artifact_row_width(width);
                        content=content.overflow_hidden().child(gpui::list(tab.source_list.clone(),move|index,_,_|{
                            lines.get(index).map(|s|code_line(&(index+1).to_string(),s,EDITOR_BG,row_width)).unwrap_or_else(div).into_any_element()
                        }).flex_1().min_h_0().w_full());
                    }else{content=content.child(muted(tr("Source exceeds line budget.","源码超出行数上限。")));}
                }
            }
            body=body.child(content);
        }else{body=body.child(strip);}
        if artifact_live&&!graph_active&&dock.pending.is_some(){body=body.child(div().p_2().text_xs().text_color(rgb(ds::MUTED)).child(tr("Opening verified artifact…","正在打开已验证文件…")));}
        if let Some(error)=dock.error.filter(|_|artifact_live&&!graph_active){
            let id=c.id.clone();let error_token=view_token.clone();
            body=body.child(div().p_2().flex().items_center().gap_2().text_xs().child(error)
                .child(mini("artifact-error-close","close",tr("Dismiss","关闭"),false).on_click(cx.listener(move|this,_,_,cx|{
                    if this.dock_view_current(&id,error_token.as_ref()){if let Some(c)=this.conversations.get_mut(&id){c.artifacts.error=None;}cx.notify();}
                }))));
        }
        body
    }
}
/// Render only the inert typed document. Never call publication link/media
/// rendering or WebView APIs from this owner artifact pane.
fn html_visible(text:&str)->String{
    text.split('\n').map(approval_visible).collect::<Vec<_>>().join("\n")
}
fn render_static_html(doc:&StaticHtmlDocument)->Div{
    let mut body=div().flex().flex_col().min_w_0().gap_2()
        .child(div().flex().items_center().gap_1().text_xs().text_color(rgb(ds::MUTED))
            .child(ds::icon("info",ds::MUTED,13.))
            .child(div().id("artifact-static-html-kind").child(tr("Static · JS/CSS not run","静态 · 未运行 JS/CSS"))
                .tooltip({let tip=format!("{} ({})",tr("External resources are never loaded; resource descriptors omitted","不加载外部资源；已忽略资源描述符"),doc.omitted_resources);
                    move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)})));
    let mut i=0usize;
    while i<doc.blocks.len(){
        match &doc.blocks[i]{
            HtmlBlock::Text{kind,text}=>{
                let visible=html_visible(text);
                let text=div().min_w_0().text_color(rgb(ds::INK)).child(visible);
                let block=match kind{
                    HtmlTextKind::Heading(level)=>text.text_size(px(if *level<=1{20.}else if *level==2{17.}else{14.})).font_weight(gpui::FontWeight::SEMIBOLD).pt_1(),
                    HtmlTextKind::Quote=>text.border_l_2().border_color(rgb(LINE)).pl_2().text_sm(),
                    HtmlTextKind::Code|HtmlTextKind::Formula=>text.bg(rgb(0xF5F6F7)).p_2().font_family("monospace").text_xs(),
                    HtmlTextKind::ListItem=>div().flex().gap_2().items_start().child(div().flex_shrink_0().child("•")).child(text.flex_1().text_sm()),
                    HtmlTextKind::Paragraph=>text.text_sm(),
                };
                body=body.child(block);
            }
            HtmlBlock::Divider=>{body=body.child(div().h(px(1.)).bg(rgb(LINE)));}
            HtmlBlock::TableRow(row)=>{
                let count=row.len();let start=i;
                while i+1<doc.blocks.len()&&matches!(doc.blocks[i+1],HtmlBlock::TableRow(_)){i+=1;}
                let grid=div().flex().flex_col().w_full().min_w(px(count as f32*88.)).border_1().border_color(rgb(LINE))
                    .children(doc.blocks[start..=i].iter().filter_map(|b|if let HtmlBlock::TableRow(row)=b{Some(row)}else{None}).map(|row|{
                        div().flex().border_b_1().border_color(rgb(LINE))
                            .children(row.iter().map(|cell|{
                                div().flex_1().min_w_0().p_2().border_r_1().border_color(rgb(LINE)).text_xs()
                                    .when(cell.header,|el|el.bg(rgb(0xF4F5F6)).font_weight(gpui::FontWeight::SEMIBOLD))
                                    .child(html_visible(&cell.text))
                            }))
                    }));
                body=body.child(div().id(("artifact-static-table",start)).min_w_0().overflow_x_scroll().child(grid));
            }
        }
        i+=1;
    }
    if doc.blocks.is_empty(){body=body.child(muted(tr("No static document content.","无静态文档内容。")));}
    body
}
// The dock includes a 4px resize rail and 16px content padding. Leave
// another 4px safety inset for list clipping/rounding. Explicit definite
// text measure widths are required: auto flex rows can measure code at
// max-content and paint the terminator outside the visible viewport.
fn artifact_row_width(dock_width:f32)->f32{(dock_width-24.).max(0.)}
const DIFF_NUMBER_WIDTH:f32=34.;
const DIFF_MARK_WIDTH:f32=10.;
const DIFF_END_WIDTH:f32=38.;
const DIFF_GAP:f32=4.;
const SOURCE_NUMBER_WIDTH:f32=38.;
const SOURCE_GAP:f32=8.;
fn diff_body_width(row_width:f32)->f32{
    (row_width-2.*DIFF_NUMBER_WIDTH-DIFF_MARK_WIDTH-DIFF_END_WIDTH-4.*DIFF_GAP).max(0.)
}
fn source_body_width(row_width:f32)->f32{(row_width-SOURCE_NUMBER_WIDTH-SOURCE_GAP).max(0.)}
fn diff_line(row:&artifact_diff::Row,mode:artifact_diff::Mode,row_width:f32)->Div{
    use artifact_diff::{Ending,Kind,Mode};
    let (mark,bg,color)=match row.kind{Kind::Equal=>(" ",EDITOR_BG,ds::MUTED),Kind::Remove=>("-",0xFDECEC,0xB42318),Kind::Add=>("+",0xE9F6ED,0x177245)};
    let offset=|i:Option<usize>|i.map(|n|if mode==Mode::Hex{format!("{:04x}",n*16)}else{(n+1).to_string()}).unwrap_or_default();
    let ending=row.ending.and_then(|e|match e{Ending::Lf if row.kind==Kind::Equal=>None,Ending::Lf=>Some("LF"),Ending::Crlf=>Some("CRLF"),Ending::None=>Some("EOF")}).unwrap_or_default();
    div().w(px(row_width)).flex().items_start().min_w_0().bg(rgb(bg)).gap(px(DIFF_GAP)).font_family("monospace").text_xs().line_height(px(18.))
        .child(div().w(px(DIFF_NUMBER_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(offset(row.old)))
        .child(div().w(px(DIFF_NUMBER_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(offset(row.new)))
        .child(div().w(px(DIFF_MARK_WIDTH)).flex_shrink_0().text_color(rgb(color)).child(mark))
        // One virtual list item per original logical line; native visual
        // wrapping may grow that item but never renumbers or alters bytes.
        .child(div().w(px(diff_body_width(row_width))).min_w_0().flex_shrink_0().flex().flex_col().whitespace_normal().child(row.text.clone()))
        // Reserve the same fixed gutter on every row, even without a badge.
        .child(div().w(px(DIFF_END_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(ending))
}
const SPLIT_GAP:f32=8.;
fn split_cell_width(row_width:f32)->f32{((row_width-SPLIT_GAP)/2.).max(0.)}
fn split_line(pair:&artifact_diff::SplitRow,view:&artifact_diff::View,row_width:f32)->Div{
    let width=split_cell_width(row_width);
    div().w(px(row_width)).flex().items_start().gap(px(SPLIT_GAP))
        .child(split_cell(pair.old.and_then(|i|view.rows.get(i)),true,view.mode,width))
        .child(split_cell(pair.new.and_then(|i|view.rows.get(i)),false,view.mode,width))
}
fn split_cell(row:Option<&artifact_diff::Row>,old:bool,mode:artifact_diff::Mode,width:f32)->Div{
    use artifact_diff::{Ending,Kind,Mode};
    let cell=div().w(px(width)).min_h(px(18.)).flex_shrink_0().flex().items_start().gap(px(DIFF_GAP)).font_family("monospace").text_xs().line_height(px(18.));
    let Some(row)=row else{return cell.bg(rgb(TAB_BG))};
    let index=if old{row.old}else{row.new};
    let number=index.map(|n|if mode==Mode::Hex{format!("{:04x}",n*16)}else{(n+1).to_string()}).unwrap_or_default();
    let(mark,bg,color)=match row.kind{Kind::Equal=>(" ",EDITOR_BG,ds::MUTED),Kind::Remove=>("-",0xFDECEC,0xB42318),Kind::Add=>("+",0xE9F6ED,0x177245)};
    let ending=row.ending.and_then(|e|match e{Ending::Lf if row.kind==Kind::Equal=>None,Ending::Lf=>Some("LF"),Ending::Crlf=>Some("CRLF"),Ending::None=>Some("EOF")}).unwrap_or_default();
    let body_width=(width-DIFF_NUMBER_WIDTH-DIFF_MARK_WIDTH-DIFF_END_WIDTH-3.*DIFF_GAP).max(0.);
    cell.bg(rgb(bg))
        .child(div().w(px(DIFF_NUMBER_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(number))
        .child(div().w(px(DIFF_MARK_WIDTH)).flex_shrink_0().text_color(rgb(color)).child(mark))
        .child(div().w(px(body_width)).min_w_0().flex_shrink_0().flex().flex_col().whitespace_normal().child(row.text.clone()))
        .child(div().w(px(DIFF_END_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(ending))
}
fn code_line(prefix:&str,text:&str,bg:u32,row_width:f32)->Div{
    div().w(px(row_width)).flex().items_start().min_w_0().bg(rgb(bg)).gap(px(SOURCE_GAP)).font_family("monospace").text_xs().line_height(px(18.))
        .child(div().w(px(SOURCE_NUMBER_WIDTH)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(prefix.to_owned()))
        .child(div().w(px(source_body_width(row_width))).min_w_0().flex_shrink_0().flex().flex_col().whitespace_normal().child(text.to_owned()))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn artifact_wrapped_rows_reserve_exact_gutters_in_narrow_and_wide_dock(){
        for dock in [MIN_WIDTH,DEFAULT_WIDTH,MAX_WIDTH]{
            let row=artifact_row_width(dock);
            let body=diff_body_width(row);
            assert!(body>0.);
            assert_eq!(body+2.*DIFF_NUMBER_WIDTH+DIFF_MARK_WIDTH+DIFF_END_WIDTH+4.*DIFF_GAP,row);
            assert_eq!(source_body_width(row)+SOURCE_NUMBER_WIDTH+SOURCE_GAP,row);
            let split=split_cell_width(row);assert_eq!(2.*split+SPLIT_GAP,row);assert!(split-DIFF_NUMBER_WIDTH-DIFF_MARK_WIDTH-DIFF_END_WIDTH-3.*DIFF_GAP>0.);
            assert!(row<=dock-20.);
        }
    }

    #[test]
    fn dock_preserves_minimum_center_and_returns_when_wide(){
        let request=Requested{left:228.,right:680.};
        assert_eq!(Layout::new(780.,true,false,request,true,false,true,false).right,0.);
        assert_eq!(Layout::new(780.,true,false,request,false,false,true,false).right,376.);
        let wide=Layout::new(1500.,true,false,request,true,false,true,false);
        assert!(wide.right>=MIN_WIDTH&&wide.center>=340.);
        assert_eq!(Layout::new(400.,false,false,request,false,false,true,false).right,0.);
        assert_eq!(Layout::new(f32::NAN,true,false,request,true,false,true,false).right,0.);
    }

    #[test]
    fn popout_identity_rejects_changed_graph_and_stale_close(){
        let graph:(PathBuf,String,u64)=(PathBuf::from("library"),"project".into(),1);
        let changed=(graph.0.clone(),graph.1.clone(),2);
        assert!(same_popout_graph(Some(&graph),Some(&graph)));
        assert!(!same_popout_graph(Some(&graph),Some(&changed)));
        assert!(same_popout_graph(Some(&graph),None));
        assert!(!same_popout_graph(None,Some(&graph)));
        let mut dock=ArtifactDock::default();
        dock.width=Some(512.);
        dock.graph_selected=true;
        let token=Arc::new(());
        let stale=Arc::new(());
        dock.popout=Some(PopoutBinding{token:token.clone(),window:None,lease:None,graph:Some(graph),requires_host:false});
        assert!(!dock.release_popout(&stale));
        assert!(dock.release_popout(&token));
        assert!(dock.popout.is_none());
        assert!(dock.graph_selected);
        assert_eq!(dock.width,Some(512.));
        assert!(!dock.release_popout(&token));
    }

    #[cfg(target_os="linux")]
    #[test]
    fn artifact_dock_tabs_actual_workspace_receipts()->Result<()>{
        use litshop_research::{study_project::StudyProject,study_tools::StudyToolReview,study_workspace_tools::StudyWorkspaceToolReview,ResearchSessionLease};
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=temp.path().join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&temp.path().join("projects"),&library,"Owned artifacts","")?;
        // Real prior bytes just over the view cap, written only to the
        // disposable fixture before its workspace review.
        let large_prior="x".repeat(litshop_research::workspace_artifact::MAX_ARTIFACT_BYTES+1);
        std::fs::write(project.workspace().join("large-before.py"),&large_prior)?;
        use sha2::{Digest,Sha256};
        let large_sha=format!("{:x}",Sha256::digest(large_prior.as_bytes()));
        let names=["read_workspace_file","write_workspace_file"].into_iter().map(str::to_owned).collect();
        let workspace=StudyWorkspaceToolReview::prepare(&project,"owned artifact fixture",&names)?.approve(true,|_|Ok(true))?;
        let project_scope=StudyToolReview::prepare_scope_only(&project,"owned artifact fixture")?.approve(true)?;
        let lease=Arc::new(ResearchSessionLease::with_workspace(None,Some(project_scope),Some(workspace))?);
        let prepare=|path:&str,expect:&str,data:&str|->Result<PreparedArtifact>{
            let result=lease.call_tool("write_workspace_file",&serde_json::json!({"path":path,"expected_sha256":expect,"encoding":"utf8","data":data}))?;
            let receipt=WorkspaceArtifactReceipt::from_committed_result("write_workspace_file",&result).unwrap();
            Ok(PreparedArtifact::new(lease.read_workspace_artifact(receipt)?))
        };
        let mut dock=ArtifactDock::default();
        let svg=prepare("graph.svg","missing",r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#)?;
        assert!(svg.preview.is_some());let old=svg.snapshot.receipt().sha256.clone();
        dock.insert(svg,ArtifactPage::File);assert_eq!(dock.selected,Some(0));assert_eq!(dock.dock_width(),Some(DEFAULT_WIDTH));
        let next=prepare("graph.svg",&old,r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="blue"/></svg>"#)?;
        assert!(next.snapshot.previous_bytes().is_some());
        let latest=next.snapshot.receipt().clone();
        assert!(dock.observe_latest(&[latest.clone()]));
        assert_eq!(dock.tabs[0].superseded.as_ref(),Some(&latest));
        assert_eq!(dock.tabs[0].artifact.snapshot.receipt().sha256,old);
        assert!(!dock.observe_latest(&[latest.clone()]));
        dock.insert(next,ArtifactPage::File);assert_eq!(dock.tabs.len(),1);
        assert!(!dock.observe_latest(&[latest]));assert!(dock.tabs[0].superseded.is_none());
        let code=prepare("verify.py","missing","import math\na = 1\nkeep = math.pi\nb = 2\nprint(keep)\n")?;
        let creation=code.diff.as_ref().unwrap().as_ref().unwrap();
        assert_eq!((creation.additions,creation.removals),(5,0));
        assert!(creation.split.iter().all(|pair|pair.old.is_none()&&pair.new.is_some()));
        let code_sha=code.snapshot.receipt().sha256.clone();
        let created_receipt=code.snapshot.receipt().clone();
        let changed=prepare("verify.py",&code_sha,"import math\na = 3\nkeep = math.pi\nb = 4\nprint(keep)\n")?;
        let diff=changed.diff.as_ref().unwrap().as_ref().unwrap();
        assert_eq!((diff.additions,diff.removals),(2,2));
        assert!(diff.rows.iter().any(|row|row.kind==artifact_diff::Kind::Equal&&row.text=="keep = math.pi"&&row.old==Some(2)&&row.new==Some(2)));
        let html=prepare("demo.html","missing","<h1>Owned report</h1><script>throw Error('not executed')</script><p>Exact report text.</p><table><tr><th>Sample</th><th>Value</th></tr><tr><td>A</td><td>3</td></tr></table>")?;
        assert!(html.blocker.is_none()&&html.preview.is_none());
        let doc=html.html.as_ref().expect("native static document");
        assert!(doc.blocks.iter().any(|b|matches!(b,HtmlBlock::Text{kind:HtmlTextKind::Heading(1),text} if text=="Owned report")));
        assert!(doc.blocks.iter().any(|b|matches!(b,HtmlBlock::TableRow(row) if row.len()==2&&row[1].text=="3")));
        assert!(!format!("{doc:?}").contains("not executed"),"script text must not execute or appear in static projection");
        let js=prepare("demo.js","missing","throw Error('not executed')")?;
        assert_eq!(js.blocker,Some(PreviewBlocker::InteractiveDriverUnavailable));assert!(js.html.is_none());
        dock.graph_selected=true;dock.insert(html,ArtifactPage::File);assert_eq!(dock.tabs.len(),2);assert!(dock.graph_selected);
        dock.tabs[1].mode=ViewMode::Preview;
        let prior=Arc::downgrade(&lease);
        assert!(same_popout_lease(Some(&prior),Some(&lease)));
        assert!(!same_popout_lease(Some(&prior),None));
        let token=Arc::new(());
        dock.popout=Some(PopoutBinding{token:token.clone(),window:None,lease:Some(prior.clone()),graph:None,requires_host:false});
        assert!(dock.release_popout(&token));
        assert_eq!(dock.tabs.len(),2);
        assert_eq!(dock.selected,Some(1));
        assert_eq!(dock.tabs[1].mode,ViewMode::Preview);
        dock.close(1);assert_eq!(dock.selected,Some(0));dock.close(0);assert!(dock.dock_width().is_none());
        assert!(lease.read_workspace_artifact(created_receipt).is_err(),"old receipt must not select the new revision");
        let exact=changed.snapshot.receipt().clone();
        // Use the very same background open/poll entry as the real card.
        dock.collapsed=true;
        dock.open(lease.clone(),exact.clone(),ArtifactPage::Diff);
        assert!(!dock.collapsed,"explicit open must reopen the dock");
        dock.collapsed=true;
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        while dock.pending.is_some(){
            dock.poll(Some(&lease));anyhow::ensure!(std::time::Instant::now()<deadline,"diff receipt worker timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(dock.content_current(Some(&lease)));assert_eq!(dock.tabs.len(),1);
        assert!(dock.collapsed,"background result must respect subsequent owner fold");
        assert_eq!((dock.tabs[0].page,dock.tabs[0].mode),(ArtifactPage::Diff,ViewMode::Diff));
        assert_eq!(dock.tabs[0].artifact.snapshot.receipt(),&exact);
        assert_eq!(dock.tabs[0].artifact.snapshot.text(),changed.snapshot.text());
        let shared=dock.tabs[0].artifact.clone();dock.tabs[0].mode=ViewMode::Split;
        dock.insert_shared(shared.clone(),ArtifactPage::File);assert_eq!(dock.tabs.len(),2);
        assert_eq!(dock.tabs[0].mode,ViewMode::Split);assert_eq!(dock.tabs[1].mode,ViewMode::Source);
        assert!(Arc::ptr_eq(&dock.tabs[0].artifact,&dock.tabs[1].artifact));
        // A real replacement whose before bytes exceed the bounded view
        // must retain current source, but never invent additions/deletions.
        let unavailable=prepare("large-before.py",&large_sha,"new\n")?;
        assert!(unavailable.snapshot.previous_bytes().is_none());
        assert!(unavailable.diff.is_none());
        assert_eq!(unavailable.snapshot.text(),Some("new\n"));
        dock.insert(unavailable,ArtifactPage::Diff);
        assert_eq!(dock.tabs.last().unwrap().page,ArtifactPage::Diff);
        lease.revoke()?;
        assert!(!dock.content_current(Some(&lease)));
        assert!(dock.poll(Some(&lease)));assert!(dock.tabs.is_empty());assert!(dock.owner_lease.is_none());
        assert!(dock.collapsed,"retiring file authority does not reopen a folded graph dock");
        assert!(!same_popout_lease(Some(&prior),Some(&lease)));
        Ok(())
    }
    #[test]fn artifact_dock_empty_state_and_file_kind(){
        assert_eq!(FileKind::from_name("a.SVG"),FileKind::Svg);
        let mut dock=ArtifactDock::default();assert!(dock.dock_width().is_none());
        dock.error=Some("error");assert_eq!(dock.dock_width(),Some(DEFAULT_WIDTH));assert!(dock.poll(None));assert!(dock.dock_width().is_none());
    }
}
