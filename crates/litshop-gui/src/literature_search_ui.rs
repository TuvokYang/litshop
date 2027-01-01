//! Independent owner-bound literature discovery and exact acquisition consent.
//! Metadata/API calls and staged verified PDFs never hold the Core writer.
//! The final explicit approval alone hands one immutable plan to the existing
//! Workbench sole-writer queue. Closing, stale generations and cancellation
//! invalidate all outstanding review tokens; there is no browser automation.
use super::*;
use crate::{
    design_system as ds,
    owned_dialog::{self, DialogOwner, DialogSpec},
};
use gpui_component::{
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
    Disableable, Sizable,
};
use litshop_capture::{
    acquisition::{
        AcquisitionFinalReview, AcquisitionMode, AcquisitionPreview, AcquisitionReceipt,
        AcquisitionReview,
    },
    literature_search::{
        resolve_literature_route, search_literature, LiteratureHit, LiteratureQuery, SearchPage,
        SearchProvider,
    },
    provider_handoff::{IeeeResultHandoff, ManualProvider, ProviderHandoff},
};
use litshop_core::{LibraryOrganization, LibraryReader};
use litshop_research::execution_secrets::LiteratureApiReview;
use crate::agent_ui::{LiteratureApiAccess,open_literature_api_key};
use std::collections::BTreeMap;

const MAX_REVIEW: usize = 256 * 1024;
const PAGE_LIMIT: usize = 25;
const COLLECTION_CHOICES: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Public(SearchProvider),
    Manual(ManualProvider),
}
impl Source {
    fn key(self) -> &'static str {
        match self {
            Self::Public(SearchProvider::Crossref) => "acquisition.provider.crossref",
            Self::Public(SearchProvider::CrossrefIeee) => "acquisition.provider.ieee",
            Self::Public(SearchProvider::EuropePmc) => "acquisition.provider.pmc",
            Self::Public(SearchProvider::Arxiv) => "acquisition.provider.arxiv",
            Self::Public(SearchProvider::WebOfScience) => "acquisition.provider.wos.api",
            Self::Public(SearchProvider::IeeeXplore) => "acquisition.provider.xplore.api",
            Self::Manual(ManualProvider::Cnki) => "acquisition.provider.cnki",
            Self::Manual(ManualProvider::Ieee) => "acquisition.provider.xplore",
            Self::Manual(ManualProvider::GoogleScholar) => "acquisition.provider.scholar",
            Self::Manual(ManualProvider::WebOfScience) => "acquisition.provider.wos.browser",
        }
    }
}
const SOURCES: [Source; 10] = [
    Source::Public(SearchProvider::Crossref),
    Source::Public(SearchProvider::CrossrefIeee),
    Source::Public(SearchProvider::EuropePmc),
    Source::Public(SearchProvider::Arxiv),
    Source::Public(SearchProvider::WebOfScience),
    Source::Public(SearchProvider::IeeeXplore),
    Source::Manual(ManualProvider::Cnki),
    Source::Manual(ManualProvider::Ieee),
    Source::Manual(ManualProvider::GoogleScholar),
    Source::Manual(ManualProvider::WebOfScience),
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    id: String,
    path: String,
}
fn collection_choices(
    org: &LibraryOrganization,
    filter: &str,
    preferred: Option<&str>,
) -> Vec<Target> {
    let map = org
        .collections
        .iter()
        .filter(|c| !c.deleted)
        .map(|c| (c.id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let path = |id: &str| -> Option<String> {
        let mut current = Some(id);
        let mut visited = BTreeSet::new();
        let mut names = Vec::new();
        while let Some(id) = current {
            if !visited.insert(id) {
                return None;
            }
            let definition = map.get(id)?;
            names.push(definition.name.as_str());
            current = definition.parent_id.as_deref();
        }
        names.reverse();
        Some(names.join(" / "))
    };
    let needle = filter.trim().to_lowercase();
    let mut result = Vec::new();
    if let Some(id) = preferred {
        if let Some(p) = path(id) {
            result.push(Target {
                id: id.to_owned(),
                path: p,
            });
        }
    }
    for (id, definition) in &map {
        if result.iter().any(|t| t.id == *id) {
            continue;
        }
        if !needle.is_empty()
            && !definition.name.to_lowercase().contains(&needle)
            && !id.to_lowercase().contains(&needle)
        {
            continue;
        }
        if let Some(p) = path(id) {
            result.push(Target {
                id: (*id).to_owned(),
                path: p,
            });
        }
        if result.len() >= COLLECTION_CHOICES {
            break;
        }
    }
    result
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Searching,
    Results,
    Preparing,
    Preview,
    Staging,
    Review,
    Publishing,
    Complete,
}
fn section_switch_phase(phase:Phase,pending:bool)->bool{
    !pending&&matches!(phase,Phase::Idle|Phase::Results|Phase::Complete)
}
enum Reply {
    ApiReview(LiteratureApiReview),
    Search(SearchPage, String),
    Prepared(AcquisitionReview),
    Staged(AcquisitionFinalReview),
    Published(AcquisitionReceipt),
}
struct Pending {
    generation: u64,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Reply>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct ReviewDocument {
    rows: Vec<String>,
    seen: Vec<bool>,
    enabled_notified: bool,
}
impl ReviewDocument {
    fn new(root: &Path, search_route: &str, preview: &AcquisitionPreview) -> Result<Self> {
        // Library path is visible only in this local owner review, never
        // added to provider data, a capture request or stored source proof.
        let root = root
            .to_str()
            .context(i18n::text("acquisition.review.bound"))?;
        let value = serde_json::json!({"library_root":root,"search_route":search_route,"acquisition":preview});
        let document = crate::native_research_review::exact_json(&value);
        anyhow::ensure!(
            document.len() <= MAX_REVIEW,
            i18n::text("acquisition.review.bound")
        );
        let rows = crate::native_research_review::lines(&document, 64);
        let seen = vec![false; rows.len()];
        Ok(Self {
            rows,
            seen,
            enabled_notified: false,
        })
    }
    fn all_seen(&self) -> bool {
        !self.seen.is_empty() && self.seen.iter().all(|x| *x)
    }
    fn show(&mut self, i: usize) -> String {
        self.seen[i] = true;
        self.rows[i].clone()
    }
}
struct LiteratureSearchDialog {
    owner: DialogOwner<Workbench>,
    // Both real acquisition workflows share one native owned window.
    capture_tools: bool,
    root: PathBuf,
    owner_root: PathBuf,
    org: LibraryOrganization,
    preferred_collection: Option<String>,
    source: Source,
    query: Entity<InputState>,
    filter: Entity<InputState>,
    _query_subscription: gpui::Subscription,
    _filter_subscription: gpui::Subscription,
    generation: u64,
    phase: Phase,
    pending: Option<Pending>,
    page: Option<SearchPage>,
    page_generation: u64,
    search_route: Option<String>,
    selected: Option<usize>,
    target: Option<Target>,
    mode: AcquisitionMode,
    prepared: Option<AcquisitionReview>,
    staged: Option<AcquisitionFinalReview>,
    document: Option<ReviewDocument>,
    receipt: Option<AcquisitionReceipt>,
    notice: Option<String>,
    error: Option<String>,
    capture_port: Option<u16>,
    bound_capture_generation: Option<u64>,
    api: LiteratureApiAccess,
    api_review: Option<LiteratureApiReview>,
}
impl LiteratureSearchDialog {
    fn new(
        owner: DialogOwner<Workbench>,
        root: PathBuf,
        owner_root: PathBuf,
        org: LibraryOrganization,
        preferred_collection: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(model)=owner.weak_entity().upgrade(){
            // Capture jobs and connector status are still owned by the
            // Workbench. Observe their actual changes in this same window.
            cx.observe(&model,|_,_,cx|cx.notify()).detach();
        }
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::text("acquisition.query")));
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n::text("acquisition.collection.filter"))
        });
        let query_subscription = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {
                this.reset_query(cx);
                cx.notify();
            }
        });
        let filter_subscription = cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {
                cx.notify();
            }
        });
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(100)).await;
                let keep = weak.update(cx, |this, cx| {
                    let changed = this.poll(cx);
                    // During virtualized exact review a row's paint marks it as
                    // shown. Notify until becoming all-seen so the final button
                    // reliably changes once, without an indefinite refresh loop.
                    let enable = this.document.as_mut().is_some_and(|d| {
                        if d.all_seen() && !d.enabled_notified {
                            d.enabled_notified = true;
                            true
                        } else {
                            false
                        }
                    });
                    if changed || enable {
                        cx.notify();
                    }
                    this.owner.is_current(cx)
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        Self {
            owner,
            capture_tools: false,
            root,
            owner_root,
            org,
            preferred_collection,
            source: SOURCES[0],
            query,
            filter,
            _query_subscription: query_subscription,
            _filter_subscription: filter_subscription,
            generation: 0,
            phase: Phase::Idle,
            pending: None,
            page: None,
            page_generation: 0,
            search_route: None,
            selected: None,
            target: None,
            mode: AcquisitionMode::MetadataOnly,
            prepared: None,
            staged: None,
            document: None,
            receipt: None,
            notice: None,
            error: None,
            capture_port: None,
            bound_capture_generation: None,
            api: LiteratureApiAccess::new(cx),
            api_review: None,
        }
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn cancelling(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::Acquire))
    }
    fn result_controls(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Results) && !self.busy()
    }
    fn matches_owner(&self, cx: &mut App, require_org: bool) -> Result<()> {
        self.owner.update_entity(cx, |workbench, _| {
            workbench.profiles.require_current()?;
            anyhow::ensure!(
                workbench.root == self.owner_root
                    && workbench
                        .library
                        .as_ref()
                        .is_none_or(|lib| lib.root() == self.root),
                i18n::text("acquisition.stale")
            );
            if require_org {
                anyhow::ensure!(
                    workbench
                        .stable_org
                        .state
                        .as_ref()
                        .is_some_and(|state| state.revision == self.org.revision),
                    i18n::text("acquisition.stale")
                );
            }
            Ok(())
        })?
    }
    fn section_switch_allowed(&self,cx:&App)->bool{
        section_switch_phase(self.phase,self.busy())
            &&self.owner.is_current(cx)
            &&self.owner.weak_entity().upgrade().is_some_and(|view|view.read(cx).job.is_none())
    }
    fn switch_section(&mut self,capture:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        if self.capture_tools==capture{return Ok(());}
        anyhow::ensure!(self.section_switch_allowed(cx),i18n::text("acquisition.busy"));
        self.matches_owner(cx,false)?;
        let (org,preferred)=self.owner.update_entity(cx,|workbench,cx|{
            // The original Workbench is still the sole library writer.
            anyhow::ensure!(workbench.job.is_none()&&workbench.lib()?.root()==self.root,
                i18n::text("acquisition.stale"));
            let org=workbench.stable_org.state.clone().context(i18n::text("acquisition.collection.required"))?;
            let preferred=workbench.stable_org.active_collection.clone();
            if capture{
                workbench.services.rebind_capture_inputs(window,cx);
                workbench.browser_connector.rebind_inputs(window,cx);
                workbench.services.output_open=false;
            }
            Ok::<_,anyhow::Error>((org,preferred))
        })??;
        if !capture{
            // Do not carry a stale ready badge after the owner may have
            // explicitly stopped the connector in Capture tools.
            self.capture_port=None;
            if org.revision!=self.org.revision{
                self.reset_query(cx);
                self.target=None;
                self.org=org;
                self.preferred_collection=preferred;
            }
        }
        self.capture_tools=capture;
        Ok(())
    }
    fn render_sections(&self,cx:&mut Context<Self>)->Div{
        let can_switch=self.section_switch_allowed(cx);
        div().w_full().flex_shrink_0().flex().items_center().gap_2().pb_2().border_b_1().border_color(rgb(ds::LINE))
            .children([(false,"acquisition.section.search"),(true,"acquisition.section.capture")].into_iter().enumerate().map(|(i,(capture,key))|{
                let selected=self.capture_tools==capture;
                ds::dialog_button(("acquisition-section",i),i18n::selected(i18n::action(key),selected))
                    .when(!can_switch&&!selected,|d|d.opacity(0.45))
                    .when(can_switch&&!selected,|d|d.on_click(cx.listener(move|this,_,window,cx|{
                        let result=this.switch_section(capture,window,cx);
                        this.report(result,cx);
                    })))
            }))
    }
    fn clear_review(&mut self) {
        self.prepared = None;
        self.document = None;
        if let Some(review) = self.staged.take() {
            std::thread::spawn(move || drop(review));
        }
    }
    /// A change of a reviewed result/destination revokes only the exact
    /// bound listener generation, if it still exists. Closing the dialog
    /// does not revoke the deliberate handoff: the owner may use the browser
    /// afterward; Stop remains available in Capture settings.
    fn revoke_result_capture(&mut self, cx: &mut Context<Self>) {
        if let Some(generation) = self.bound_capture_generation.take() {
            let _ = self.owner.update_entity(cx, |workbench, cx| {
                workbench.stop_browser_capture_generation(generation, cx);
                cx.notify();
            });
            self.capture_port = None;
        }
    }
    fn reset_query(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Publishing {
            return;
        }
        self.revoke_result_capture(cx);
        self.generation = self.generation.wrapping_add(1);
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Release);
        }
        self.page = None;
        self.api_review = None;
        self.search_route = None;
        self.selected = None;
        self.clear_review();
        self.receipt = None;
        self.notice = None;
        self.error = None;
        self.phase = Phase::Idle;
        self.mode = AcquisitionMode::MetadataOnly;
    }
    fn reset_result(&mut self) {
        if self.busy() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.clear_review();
        self.notice = None;
        self.error = None;
        self.phase = if self.page.is_some() {
            Phase::Results
        } else {
            Phase::Idle
        };
    }
    fn spawn(
        &mut self,
        phase: Phase,
        job: impl FnOnce(&AtomicBool) -> Result<Reply> + Send + 'static,
    ) -> Result<()> {
        anyhow::ensure!(!self.busy(), i18n::text("acquisition.busy"));
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("litshop-acquire".into())
            .spawn(move || {
                let _ = tx.send(job(&worker_cancel));
            })?;
        self.pending = Some(Pending {
            generation,
            cancel,
            rx,
        });
        self.phase = phase;
        self.error = None;
        self.notice = None;
        Ok(())
    }
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(job) = &self.pending else {
            return false;
        };
        let reply = match job.rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow!(i18n::text("acquisition.worker.failed")))
            }
        };
        let job = self.pending.take().expect("pending checked");
        if job.generation != self.generation
            || (job.cancel.load(Ordering::Acquire) && self.phase != Phase::Publishing)
        {
            if let Ok(Reply::Staged(review)) = reply {
                std::thread::spawn(move || drop(review));
            }
            self.phase = if self.page.is_some() {
                Phase::Results
            } else {
                Phase::Idle
            };
            self.notice = Some(i18n::text("acquisition.cancelled").into());
            return true;
        }
        let result = reply.and_then(|response| {
            self.matches_owner(cx, !matches!(&response, Reply::Published(_)))?;
            match response {
                Reply::ApiReview(review) => {self.api_review=Some(review);self.phase=Phase::Idle;}
                Reply::Search(page, route) => {
                    self.page_generation = self.generation;
                    self.search_route = Some(route);
                    self.page = Some(page);
                    self.selected = None;
                    self.phase = Phase::Results;
                }
                Reply::Prepared(review) => {
                    self.document = Some(ReviewDocument::new(
                        &self.root,
                        self.search_route
                            .as_deref()
                            .context(i18n::text("acquisition.stale"))?,
                        review.preview(),
                    )?);
                    self.prepared = Some(review);
                    self.phase = Phase::Preview;
                }
                Reply::Staged(review) => match ReviewDocument::new(
                    &self.root,
                    self.search_route
                        .as_deref()
                        .context(i18n::text("acquisition.stale"))?,
                    review.preview(),
                ) {
                    Ok(document) => {
                        self.document = Some(document);
                        self.staged = Some(review);
                        self.phase = Phase::Review;
                    }
                    Err(error) => {
                        std::thread::spawn(move || drop(review));
                        return Err(error);
                    }
                },
                Reply::Published(receipt) => {
                    self.receipt = Some(receipt);
                    self.phase = Phase::Complete;
                    self.clear_review();
                    self.notice = Some(i18n::text("acquisition.saved").into());
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(approval_visible(&format!("{error:#}")));
            self.phase = if self.page.is_some() {
                Phase::Results
            } else {
                Phase::Idle
            };
            self.clear_review();
        }
        true
    }
    fn search(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.result_controls(), i18n::text("acquisition.busy"));
        self.matches_owner(cx, true)?;
        let Source::Public(provider) = self.source else {
            anyhow::bail!(i18n::text("acquisition.manual"))
        };
        let query = LiteratureQuery::new(
            provider,
            self.query.read(cx).value().trim().to_owned(),
            PAGE_LIMIT,
        )?;
        self.revoke_result_capture(cx);
        self.page = None;
        self.search_route = None;
        self.selected = None;
        self.clear_review(); self.api_review=None;
        let api=self.api.clone();
        self.spawn(Phase::Searching, move |cancel| {
            let route = resolve_literature_route()?;
            if query.provider().requires_api_key(){anyhow::ensure!(!cancel.load(Ordering::Acquire),i18n::text("acquisition.cancelled"));return Ok(Reply::ApiReview(api.prepare(query,route)?));}
            let page = search_literature(&query, &route, cancel)?;
            Ok(Reply::Search(page, route.summary()))
        })
    }
    fn approve_api(&mut self,cx:&mut Context<Self>)->Result<()> {
        self.matches_owner(cx,true)?;anyhow::ensure!(self.result_controls(),i18n::text("acquisition.busy"));
        let review=self.api_review.take().context(i18n::text("acquisition.stale"))?;
        anyhow::ensure!(self.source==Source::Public(review.query().provider())&&self.query.read(cx).value().trim()==review.query().text(),i18n::text("acquisition.stale"));
        let api=self.api.clone();let route=review.route_summary();
        self.spawn(Phase::Searching,move|cancel|Ok(Reply::Search(api.execute(review,cancel)?,route)))
    }
    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.result_controls() && self.page.as_ref().is_some_and(|p| index < p.hits.len()) {
            if self.selected != Some(index) {
                self.revoke_result_capture(cx);
            }
            self.selected = Some(index);
            self.mode = AcquisitionMode::MetadataOnly;
            self.reset_result();
        }
    }
    fn selected_hit(&self) -> Option<&LiteratureHit> {
        self.page.as_ref()?.hits.get(self.selected?)
    }
    fn prepare(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.result_controls(), i18n::text("acquisition.busy"));
        self.matches_owner(cx, true)?;
        let target = self
            .target
            .as_ref()
            .context(i18n::text("acquisition.collection.required"))?
            .clone();
        let hit = self
            .selected_hit()
            .context(i18n::text("acquisition.select"))?
            .clone();
        let root = self.root.clone();
        let revision = self.org.revision;
        let mode = self.mode;
        self.spawn(Phase::Preparing, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("acquisition.cancelled")
            );
            let reader = LibraryReader::open(&root)?;
            let review = if target.id.is_empty() {
                // Empty ID is assigned solely by the explicit "All Library"
                // menu option; a missing selection never reaches this worker.
                AcquisitionReview::prepare_unclassified(&reader, hit, revision, mode)?
            } else {
                AcquisitionReview::prepare(&reader, hit, &target.id, revision, mode)?
            };
            Ok(Reply::Prepared(review))
        })
    }
    fn stage(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.phase == Phase::Preview
                && !self.busy()
                && self.document.as_ref().is_some_and(ReviewDocument::all_seen),
            i18n::text("acquisition.review.remaining")
        );
        self.matches_owner(cx, true)?;
        let review = self
            .prepared
            .take()
            .context(i18n::text("acquisition.stale"))?;
        self.document = None;
        self.spawn(Phase::Staging, move |cancel| {
            Ok(Reply::Staged(review.stage(true, cancel)?))
        })
    }
    fn publish(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.phase == Phase::Review
                && !self.busy()
                && self.document.as_ref().is_some_and(ReviewDocument::all_seen),
            i18n::text("acquisition.review.remaining")
        );
        self.matches_owner(cx, true)?;
        let review = self
            .staged
            .take()
            .context(i18n::text("acquisition.stale"))?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let root = self.root.clone();
        let generation = self.generation.wrapping_add(1);
        let result = self.owner.update_entity(cx, |workbench, cx| {
            anyhow::ensure!(
                workbench.lib()?.root() == root,
                i18n::text("acquisition.stale")
            );
            workbench.start_job(
                i18n::text("acquisition.publishing"),
                false,
                move |library, control| {
                    if control.cancelled() {
                        worker_cancel.store(true, Ordering::Release);
                    }
                    let result = review.publish(library, true, &worker_cancel);
                    match result {
                        Ok(receipt) => {
                            let id = receipt.unit_id.clone();
                            let _ = tx.send(Ok(Reply::Published(receipt)));
                            Ok(jobs::Outcome::select(i18n::text("acquisition.saved"), id))
                        }
                        Err(error) => {
                            let message = format!("{error:#}");
                            let _ = tx.send(Err(anyhow!(message.clone())));
                            Err(anyhow!(message))
                        }
                    }
                },
                cx,
            )
        })?;
        if let Err(error) = result {
            self.clear_review();
            self.phase = Phase::Results;
            return Err(error);
        }
        self.generation = generation;
        self.pending = Some(Pending {
            generation,
            cancel,
            rx,
        });
        self.phase = Phase::Publishing;
        self.document = None;
        Ok(())
    }
    fn cancel_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Release);
            self.notice = None;
            cx.notify();
        } else {
            self.clear_review();
            window.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});
        }
    }
    fn manual_handoff(&self, cx: &mut Context<Self>) -> Result<ProviderHandoff> {
        self.matches_owner(cx, false)?;
        let Source::Manual(provider) = self.source else {
            anyhow::bail!(i18n::text("acquisition.manual"))
        };
        ProviderHandoff::prepare(provider, self.query.read(cx).value().as_ref())
    }
    fn copy_query(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let handoff = self.manual_handoff(cx)?;
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(handoff.query().to_owned()));
        self.notice = Some(i18n::text("status.copied").into());
        Ok(())
    }
    fn open_provider(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let handoff = self.manual_handoff(cx)?;
        cx.open_url(handoff.url());
        Ok(())
    }
    fn open_ieee_result(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.matches_owner(cx, false)?;
        anyhow::ensure!(self.result_controls(), i18n::text("acquisition.busy"));
        let hit = self
            .selected_hit()
            .context(i18n::text("acquisition.select"))?;
        let handoff = IeeeResultHandoff::prepare(hit)?;
        cx.open_url(handoff.url());
        Ok(())
    }
    fn open_api_result(&mut self,cx:&mut Context<Self>)->Result<()> {
        self.matches_owner(cx,false)?;anyhow::ensure!(self.result_controls(),i18n::text("acquisition.busy"));
        let hit=self.selected_hit().context(i18n::text("acquisition.select"))?;
        anyhow::ensure!(hit.provider().requires_api_key()&&self.source==Source::Public(hit.provider()),i18n::text("acquisition.stale"));
        let url=hit.record().metadata.url.as_ref().context(i18n::text("acquisition.stale"))?;
        // These URLs are constructed only by the fixed provider normalizer.
        // Browser navigation and subscription/robot verification are the owner action.
        cx.open_url(url);Ok(())
    }
    fn capture(&mut self, copy: bool, cx: &mut Context<Self>) -> Result<()> {
        self.matches_owner(cx, true)?;
        anyhow::ensure!(self.result_controls(), i18n::text("acquisition.busy"));
        let target = self
            .target
            .as_ref()
            .context(i18n::text("acquisition.collection.required"))?;
        let selected_ieee = if matches!(self.source, Source::Public(SearchProvider::CrossrefIeee | SearchProvider::IeeeXplore)) {
            let hit = self.selected_hit().context(i18n::text("acquisition.select"))?;
            if hit.provider()==SearchProvider::IeeeXplore && hit.record().metadata.doi.is_none(){None}
            else{IeeeResultHandoff::prepare(hit)?;Some(hit)}
        } else {
            anyhow::ensure!(matches!(self.source, Source::Manual(_) | Source::Public(SearchProvider::WebOfScience)),i18n::text("acquisition.manual"));
            if self.source==Source::Public(SearchProvider::WebOfScience){self.selected_hit().context(i18n::text("acquisition.select"))?;}
            None
        };
        let is_ieee = selected_ieee.is_some();
        let access = self.owner.update_entity(cx, |workbench, cx| {
            let collection = (!target.id.is_empty()).then_some(target.id.as_str());
            if let Some(hit) = selected_ieee {
                workbench.prepare_ieee_result_capture(hit, collection, self.org.revision, cx)
            } else {
                workbench
                    .prepare_literature_capture(collection.map(|id| (id, self.org.revision)), cx)
            }
        })??;
        self.capture_port = Some(access.port);
        if is_ieee {
            self.bound_capture_generation = Some(access.generation);
        }
        if copy {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(access.token));
            self.notice = Some(i18n::text("status.copied").into());
        } else {
            self.notice = Some(i18n::text("acquisition.capture.ready").into());
        }
        Ok(())
    }
    fn stop_capture(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.matches_owner(cx, false)?;
        self.owner.update_entity(cx, |workbench, cx| {
            workbench.stop_browser_connector();
            cx.notify();
        })?;
        self.capture_port = None;
        self.bound_capture_generation = None;
        self.notice = Some(i18n::text("status.browser-connector-stopping").into());
        Ok(())
    }
    fn report(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            self.error = Some(approval_visible(&format!("{error:#}")));
        } else {
            self.error = None;
        }
        cx.notify();
    }
}
impl Drop for LiteratureSearchDialog {
    fn drop(&mut self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Release);
        }
        self.clear_review();
    }
}

impl Workbench {
    pub(super) fn open_literature_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        anyhow::ensure!(self.job.is_none(), i18n::text("acquisition.busy"));
        let root = self.lib()?.root().to_owned();
        let owner_root = self.root.clone();
        let org = self
            .stable_org
            .state
            .clone()
            .context(i18n::text("acquisition.collection.required"))?;
        let preferred = self.stable_org.active_collection.clone();
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(i18n::text("acquisition.open"), 900., 620.).min_size(740., 500.),
            move |owner, window, cx| {
                LiteratureSearchDialog::new(owner, root, owner_root, org, preferred, window, cx)
            },
        )?;
        Ok(())
    }
}

fn action_control(
    id: &'static str,
    icon: &'static str,
    key: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    ds::action(id, icon, i18n::action(key), true).when(!enabled, |d| d.opacity(0.4))
}
/// Compact left-aligned text-only dropdown trigger.
fn chooser_button(id: &'static str, title: String, enabled: bool) -> Button {
    Button::new(id)
        .small()
        .compact()
        .outline()
        .w_full()
        .tooltip(title.clone())
        .disabled(!enabled)
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .child(div().flex_1().min_w_0().truncate().child(title)),
        )
}

impl LiteratureSearchDialog {
    fn render_provider(&self, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let editable = self.result_controls();
        let provider = chooser_button(
            "acquisition-provider",
            i18n::text(self.source.key()).to_owned(),
            editable,
        )
        .dropdown_menu(move |mut menu, _, _| {
            for source in SOURCES {
                let weak = weak.clone();
                menu = menu.item(PopupMenuItem::new(i18n::text(source.key())).on_click(
                    move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this.result_controls() && this.source != source {
                                this.source = source;
                                this.capture_port = None;
                                this.reset_query(cx);
                            }
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
        let public = matches!(self.source, Source::Public(_));
        let can_search = public && editable && !self.query.read(cx).value().trim().is_empty();
        let search = action_control(
            "acquisition-search",
            "search",
            "acquisition.search",
            can_search,
        )
        .when(can_search, |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                let result = this.search(cx);
                this.report(result, cx);
            }))
        });
        let credentials=match self.source{Source::Public(p) if p.requires_api_key()=>Some(p),_=>None};
        let row=div()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(div().w(px(172.)).flex_shrink_0().child(provider))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&self.query).disabled(!editable)),
            )
            .children(public.then(|| div().w(px(90.)).flex_shrink_0().child(search)))
            .children(credentials.map(|provider|action_control("literature-api-key","shield","acquisition.api.credential",editable).when(editable,|d|d.on_click(cx.listener(move|this,_,w,cx|{let result=open_literature_api_key(provider,this.root.clone(),w,cx);this.report(result,cx);})))));
        div().flex().flex_col().gap_2().flex_shrink_0().child(row).children(self.api_review.as_ref().map(|review|{
            div().flex().flex_col().gap_1().p_2().border_1().border_color(rgb(ds::LINE)).rounded_md()
                .child(heading(i18n::text("acquisition.api.review")))
                .child(muted(approval_visible(review.endpoint())))
                .child(muted(approval_visible(&review.route_summary())))
                .child(muted(approval_visible(review.credential_name())))
                .child(div().text_sm().child(approval_visible(review.query().text())))
                .child(div().flex().justify_end().gap_2()
                    .child(action_control("literature-api-cancel","close","study.cancel",true).on_click(cx.listener(|this,_,_,cx|{this.api_review=None;cx.notify();})))
                    .child(action_control("literature-api-confirm","search","acquisition.api.confirm",true).on_click(cx.listener(|this,_,_,cx|{let result=this.approve_api(cx);this.report(result,cx);}))))
        }))
    }
    fn render_target(&self, cx: &mut Context<Self>) -> Div {
        let editable = self.result_controls();
        let mut candidates = collection_choices(
            &self.org,
            self.filter.read(cx).value().as_ref(),
            self.preferred_collection.as_deref(),
        );
        candidates.insert(
            0,
            Target {
                id: String::new(),
                path: i18n::text("acquisition.collection.all").into(),
            },
        );
        let target = self
            .target
            .as_ref()
            .map(|c| approval_visible(&c.path))
            .unwrap_or_else(|| i18n::text("acquisition.collection.required").into());
        let weak = cx.weak_entity();
        let choose = chooser_button("acquisition-collection", target.to_string(), editable)
            .dropdown_menu(move |mut menu, _, _| {
                for target in &candidates {
                    let target = target.clone();
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(approval_visible(&target.path)).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if this.result_controls() {
                                    if this.target.as_ref() != Some(&target) {
                                        this.revoke_result_capture(cx);
                                    }
                                    this.target = Some(target.clone());
                                    this.capture_port = None;
                                    this.reset_result();
                                }
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(ds::icon("folder", ds::MUTED, 16.))
            .child(div().w(px(312.)).min_w_0().flex_shrink_0().child(choose))
            .child(
                div()
                    .w(px(145.))
                    .flex_shrink_0()
                    .child(Input::new(&self.filter).disabled(!editable)),
            )
    }
    fn render_public(&self, cx: &mut Context<Self>) -> Div {
        let list_len = self.page.as_ref().map(|p| p.hits.len()).unwrap_or(0);
        let selected = self.selected_hit();
        let total = self
            .page
            .as_ref()
            .and_then(|p| p.total)
            .map(|n| format!("{list_len} / {n}"))
            .unwrap_or_else(|| list_len.to_string());
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .border_1()
            .border_color(rgb(ds::LINE))
            .rounded_md()
            .child(
                div()
                    .h(px(30.))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(rgb(ds::APP_BG))
                    .child(div().text_sm().child(i18n::text("acquisition.results")))
                    .child(muted(total)),
            )
            .children((list_len != 0).then(|| {
                div().flex_1().min_h_0().child(
                    uniform_list(
                        ("acquisition-results", self.page_generation),
                        list_len,
                        cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| {
                                    let hit =
                                        &this.page.as_ref().expect("result generation").hits[i];
                                    let record = hit.record();
                                    let metadata = &record.metadata;
                                    let secondary = [
                                        metadata.creators.first().cloned(),
                                        metadata.date.clone(),
                                        metadata.doi.clone(),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                    let title = approval_visible(&record.title);
                                    div()
                                        .id(("acquisition-hit", i))
                                        .h(px(61.))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_3()
                                        .border_b_1()
                                        .border_color(rgb(ds::LINE))
                                        .when(this.selected == Some(i), |d| d.bg(rgb(ds::SELECTED)))
                                        .hover(|s| s.bg(rgb(ds::HOVER)))
                                        .cursor_pointer()
                                        .child(ds::icon("lit-unit", ds::ACCENT, 20.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_sm()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .child(title.clone()),
                                                )
                                                .children((!secondary.is_empty()).then(|| {
                                                    muted(approval_visible(&secondary)).truncate()
                                                })),
                                        )
                                        .children(
                                            hit.public_pdf()
                                                .is_some()
                                                .then(|| ds::icon("pdf", ds::ACCENT, 18.)),
                                        )
                                        .tooltip(move |window, cx| {
                                            gpui_component::tooltip::Tooltip::new(title.clone())
                                                .build(window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select(i, cx);
                                            cx.notify();
                                        }))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .min_h_0(),
                )
            }))
            .children((list_len == 0).then(|| {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(ds::icon(
                        if self.busy() { "sync" } else { "search" },
                        ds::MUTED,
                        24.,
                    ))
                    .child(muted(i18n::text(if self.phase == Phase::Searching {
                        "acquisition.searching"
                    } else if self.page.is_some() {
                        "acquisition.empty"
                    } else {
                        "acquisition.start"
                    })))
            }));
        let panel = div()
            .w(px(260.))
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .border_1()
            .border_color(rgb(ds::LINE))
            .rounded_md()
            .p_3()
            .children(selected.map(|hit| {
                let record = hit.record();
                let metadata = &record.metadata;
                let pdf_available = hit.public_pdf().is_some();
                let editable = self.result_controls();
                let metadata_button = ds::action(
                    "acquisition-metadata",
                    "document",
                    i18n::selected(
                        i18n::action("acquisition.metadata"),
                        self.mode == AcquisitionMode::MetadataOnly,
                    ),
                    true,
                )
                .when(editable, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.mode = AcquisitionMode::MetadataOnly;
                        this.reset_result();
                        cx.notify();
                    }))
                });
                let pdf_button = ds::action(
                    "acquisition-pdf",
                    "pdf",
                    i18n::selected(
                        i18n::action("acquisition.pdf"),
                        self.mode == AcquisitionMode::PublicPdf,
                    ),
                    true,
                )
                .when(!pdf_available || !editable, |d| d.opacity(0.4))
                .when(pdf_available && editable, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.mode = AcquisitionMode::PublicPdf;
                        this.reset_result();
                        cx.notify();
                    }))
                });
                let mut detail = div().flex().flex_col().gap_2().min_h_0().child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .truncate()
                        .child(approval_visible(&record.title)),
                );
                for text in [
                    metadata.publication.as_ref(),
                    metadata.date.as_ref(),
                    metadata.doi.as_ref(),
                    metadata.url.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    detail = detail.child(muted(approval_visible(text)).truncate());
                }
                detail
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(metadata_button)
                            .child(pdf_button),
                    )
                    .children(
                        (!pdf_available).then(|| muted(i18n::text("acquisition.pdf.unavailable"))),
                    )
                    .children(
                        (matches!(self.source, Source::Public(SearchProvider::CrossrefIeee | SearchProvider::IeeeXplore)))
                            .then(|| IeeeResultHandoff::prepare(hit).ok())
                            .flatten()
                            .map(|handoff| self.render_ieee_handoff(&handoff, cx)),
                    )
                    .children((hit.provider().requires_api_key() && IeeeResultHandoff::prepare(hit).is_err()).then(||{
                        let can_capture=editable&&self.target.is_some();
                        div().flex().flex_col().gap_1().child(muted(i18n::text("acquisition.api.manual.fulltext")))
                            .child(action_control("api-result-open","popout","acquisition.open.browser",editable).when(editable,|d|d.on_click(cx.listener(|this,_,_,cx|{let r=this.open_api_result(cx);this.report(r,cx);}))))
                            .child(action_control("api-result-capture","plug","acquisition.capture",can_capture).when(can_capture,|d|d.on_click(cx.listener(|this,_,_,cx|{let r=this.capture(false,cx);this.report(r,cx);}))))
                            .children(self.capture_port.map(|_|action_control("api-result-token","copy","acquisition.copy.token",can_capture).when(can_capture,|d|d.on_click(cx.listener(|this,_,_,cx|{let r=this.capture(true,cx);this.report(r,cx);})))) )
                    }))
            }))
            .children(
                selected
                    .is_none()
                    .then(|| muted(i18n::text("acquisition.select"))),
            );
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(list)
            .child(panel)
    }
    fn render_ieee_handoff(&self, handoff: &IeeeResultHandoff, cx: &mut Context<Self>) -> Div {
        let valid = self.result_controls();
        let can_capture = valid && self.target.is_some();
        let active = self.owner.weak_entity().upgrade().is_some_and(|owner| {
            owner.read(cx).root == self.owner_root && owner.read(cx).browser_capture_active()
        });
        let bound = self.bound_capture_generation.is_some_and(|generation| {
            self.owner.weak_entity().upgrade().is_some_and(|owner| {
                owner.read(cx).root == self.owner_root
                    && owner.read(cx).browser_capture_generation_active(generation)
            })
        }) && self.capture_port.is_some();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(rgb(ds::LINE))
            .child(muted(approval_visible(handoff.doi())).truncate())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        action_control(
                            "ieee-result-open",
                            "popout",
                            "acquisition.open.browser",
                            valid,
                        )
                        .when(valid, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.open_ieee_result(cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .child(
                        action_control(
                            "ieee-result-connect",
                            "plug",
                            "acquisition.capture",
                            can_capture,
                        )
                        .when(can_capture, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.capture(false, cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .children(active.then(|| {
                        action_control("ieee-result-stop", "stop", "browser-connector-stop", valid)
                            .when(valid, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    let result = this.stop_capture(cx);
                                    this.report(result, cx);
                                }))
                            })
                    }))
                    .children(bound.then(|| {
                        action_control(
                            "ieee-result-token",
                            "copy",
                            "acquisition.copy.token",
                            can_capture,
                        )
                        .when(can_capture, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.capture(true, cx);
                                this.report(result, cx);
                            }))
                        })
                    })),
            )
            .children(
                self.capture_port
                    .filter(|_| bound)
                    .map(|port| muted(format!("127.0.0.1:{port}"))),
            )
            .child(muted(i18n::text("acquisition.ieee.bound-handoff")))
    }
    fn render_manual(&self, cx: &mut Context<Self>) -> Div {
        let Source::Manual(provider) = self.source else {
            return div();
        };
        let handoff = ProviderHandoff::prepare(provider, self.query.read(cx).value().as_ref()).ok();
        let valid = handoff.is_some() && self.result_controls();
        let connected_target = self.target.is_some();
        let can_capture = valid && connected_target;
        let active = self.owner.weak_entity().upgrade().is_some_and(|owner| {
            owner.read(cx).root == self.owner_root && owner.read(cx).browser_capture_active()
        });
        let can_stop = active && self.result_controls();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_2()
            .child(ds::icon("link", ds::ACCENT, 26.))
            .child(heading(i18n::text(self.source.key())))
            .children(handoff.as_ref().map(|h| muted(h.url().to_owned())))
            .child(muted(i18n::text("acquisition.manual")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        action_control(
                            "acquisition-copy-query",
                            "copy",
                            "acquisition.copy.query",
                            valid,
                        )
                        .when(valid, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.copy_query(cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .child(
                        action_control(
                            "acquisition-open-browser",
                            "popout",
                            "acquisition.open.browser",
                            valid,
                        )
                        .when(valid, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.open_provider(cx);
                                this.report(result, cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action_control(
                            "acquisition-capture",
                            "plug",
                            "acquisition.capture",
                            can_capture,
                        )
                        .when(can_capture, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.capture(false, cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .child(
                        action_control(
                            "acquisition-stop-capture",
                            "stop",
                            "browser-connector-stop",
                            can_stop,
                        )
                        .when(can_stop, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.stop_capture(cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .children(
                        self.capture_port
                            .filter(|_| active)
                            .map(|port| muted(format!("127.0.0.1:{port}"))),
                    )
                    .child(
                        action_control(
                            "acquisition-copy-token",
                            "copy",
                            "acquisition.copy.token",
                            can_capture && active && self.capture_port.is_some(),
                        )
                        .when(
                            can_capture && active && self.capture_port.is_some(),
                            |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    let result = this.capture(true, cx);
                                    this.report(result, cx);
                                }))
                            },
                        ),
                    ),
            )
            .child(muted(i18n::text("acquisition.capture.instructions")))
    }
    fn preview(&self) -> Option<&AcquisitionPreview> {
        self.prepared
            .as_ref()
            .map(AcquisitionReview::preview)
            .or_else(|| self.staged.as_ref().map(AcquisitionFinalReview::preview))
    }
    fn render_review(&self, cx: &mut Context<Self>) -> Div {
        let Some(preview) = self.preview() else {
            return div();
        };
        let count = self.document.as_ref().map(|d| d.rows.len()).unwrap_or(0);
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("shield", ds::ACCENT, 20.))
                    .child(heading(i18n::text(if self.phase == Phase::Preview {
                        "acquisition.preview"
                    } else {
                        "acquisition.final.review"
                    })))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .truncate()
                            .child(approval_visible(&preview.record.title)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("folder", ds::MUTED, 16.))
                    .child(
                        muted(if preview.collection_id.is_empty() {
                            i18n::text("acquisition.collection.all").into()
                        } else {
                            approval_visible(&preview.collection_path)
                        })
                        .truncate(),
                    )
                    .child(div().flex_1())
                    .child(muted(i18n::text(
                        if preview.mode == AcquisitionMode::MetadataOnly {
                            "acquisition.metadata"
                        } else {
                            "acquisition.pdf"
                        },
                    ))),
            )
            .children(preview.pdf.as_ref().map(|pdf| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .text_xs()
                    .child(ds::icon("pdf", ds::ACCENT, 16.))
                    .child(format!("{} B · SHA-256 {}", pdf.size, pdf.sha256))
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .p_2()
                    .child(
                        uniform_list(
                            ("acquisition-review-document", self.generation),
                            count,
                            cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, _| {
                                range
                                    .map(|i| {
                                        let text = this
                                            .document
                                            .as_mut()
                                            .expect("review generation")
                                            .show(i);
                                        div()
                                            .w_full()
                                            .h(px(19.))
                                            .font_family("monospace")
                                            .text_xs()
                                            .child(text)
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .min_h_0(),
                    ),
            )
    }
    fn render_busy(&self) -> Div {
        let key = if self.cancelling() {
            "acquisition.cancelling"
        } else {
            match self.phase {
                Phase::Searching => "acquisition.searching",
                Phase::Preparing => "acquisition.preparing",
                Phase::Staging => {
                    if self.mode == AcquisitionMode::PublicPdf {
                        "acquisition.downloading"
                    } else {
                        "acquisition.preparing"
                    }
                }
                Phase::Publishing => "acquisition.publishing",
                _ => "acquisition.busy",
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(ds::icon("sync", ds::ACCENT, 30.))
            .child(heading(i18n::text(key)))
    }
    fn render_complete(&self) -> Div {
        let Some(receipt) = &self.receipt else {
            return div();
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(ds::icon("check", ds::ACCENT, 30.))
            .child(heading(i18n::text("acquisition.saved")))
            .child(muted(receipt.unit_id.clone()))
    }
    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let seen = self.document.as_ref().is_some_and(ReviewDocument::all_seen);
        let can_prepare = self.phase == Phase::Results
            && !self.busy()
            && self.target.is_some()
            && self.selected_hit().is_some();
        let can_stage = self.phase == Phase::Preview && seen && !self.busy();
        let can_publish = self.phase == Phase::Review && seen && !self.busy();
        let back =
            matches!(self.phase, Phase::Preview | Phase::Review | Phase::Complete) && !self.busy();
        // Each operation has its own fixed slot, including disabled ones.
        // A prior click on Cancel or Review never moves approval beneath it.
        div()
            .h(px(40.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().w(px(90.)).child(
                    action_control(
                        "acquisition-cancel",
                        "close",
                        if self.phase == Phase::Complete {
                            "acquisition.close"
                        } else {
                            "acquisition.cancel"
                        },
                        !self.cancelling(),
                    )
                    .when(!self.cancelling(), |d| {
                        d.on_click(
                            cx.listener(|this, _, window, cx| this.cancel_or_close(window, cx)),
                        )
                    }),
                ),
            )
            .child(div().w(px(90.)).child(
                action_control("acquisition-back", "chevron-left", "acquisition.back", back).when(
                    back,
                    |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.reset_result();
                            cx.notify();
                        }))
                    },
                ),
            ))
            .child(
                div().flex_1().min_w_0().children(
                    (self.document.is_some() && !seen)
                        .then(|| muted(i18n::text("acquisition.review.remaining"))),
                ),
            )
            .child(
                div().w(px(90.)).child(
                    action_control(
                        "acquisition-preview",
                        "shield",
                        "acquisition.review",
                        can_prepare,
                    )
                    .when(can_prepare, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            let result = this.prepare(cx);
                            this.report(result, cx);
                        }))
                    }),
                ),
            )
            .child(
                div().w(px(90.)).child(
                    action_control(
                        "acquisition-stage",
                        "download",
                        if self.mode == AcquisitionMode::PublicPdf {
                            "acquisition.download"
                        } else {
                            "acquisition.stage"
                        },
                        can_stage,
                    )
                    .when(can_stage, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            let result = this.stage(cx);
                            this.report(result, cx);
                        }))
                    }),
                ),
            )
            .child(
                div().w(px(90.)).child(
                    action_control(
                        "acquisition-publish",
                        "check",
                        "acquisition.save",
                        can_publish,
                    )
                    .when(can_publish, |d| {
                        d.bg(rgb(ds::SELECTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let result = this.publish(cx);
                                this.report(result, cx);
                            }))
                    }),
                ),
            )
    }
}
impl Render for LiteratureSearchDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections=self.render_sections(cx);
        if self.capture_tools{
            // Render the same original DOI/feed/connector controls using
            // their real owning entity and the current child window.
            let capture=self.owner.update_entity(cx,|workbench,cx|workbench.render_capture_services(cx))
                .unwrap_or_else(|_|muted(i18n::text("acquisition.stale")).into_any_element());
            return div().size_full().min_h_0().min_w_0().flex().flex_col().bg(rgb(ds::SURFACE)).p_3().gap_2()
                .child(sections)
                .child(div().flex_1().min_h_0().min_w_0().flex().flex_col().child(capture))
                .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
                .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().pt_2().border_t_1().border_color(rgb(ds::LINE))
                    .child(ds::dialog_button("acquisition-capture-close",i18n::action("acquisition.close"))
                        .on_click(cx.listener(|this,_,window,cx|this.cancel_or_close(window,cx)))));
        }
        let content = if self.busy() {
            self.render_busy()
        } else if matches!(self.phase, Phase::Preview | Phase::Review) {
            self.render_review(cx)
        } else if self.phase == Phase::Complete {
            self.render_complete()
        } else if matches!(self.source, Source::Manual(_)) {
            self.render_manual(cx)
        } else {
            self.render_public(cx)
        };
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(ds::SURFACE))
            .p_3()
            .gap_2()
            .child(sections)
            .child(self.render_provider(cx))
            .child(self.render_target(cx))
            .child(content)
            .children((self.error.is_some()||self.notice.is_some()).then(||
                div()
                    .h(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .children(self.error.as_ref().map(|error| {
                        div()
                            .id("acquisition-error")
                            .text_sm()
                            .text_color(rgb(0xB42318))
                            .truncate()
                            .child(error.clone())
                            .tooltip({
                                let tip = error.clone();
                                move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                }
                            })
                    }))
                    .children(
                        self.notice
                            .as_ref()
                            .map(|text| muted(text.clone()).truncate()),
                    ),
            ))
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_capture_tab_may_never_discard_pending_or_exact_review(){
        for phase in [Phase::Idle,Phase::Results,Phase::Complete]{
            assert!(section_switch_phase(phase,false));
            assert!(!section_switch_phase(phase,true));
        }
        for phase in [Phase::Searching,Phase::Preparing,Phase::Preview,Phase::Staging,Phase::Review,Phase::Publishing]{
            assert!(!section_switch_phase(phase,false));
            assert!(!section_switch_phase(phase,true));
        }
    }
    #[test]
    fn choices_only_live_hierarchical_stable_collection_ids() {
        use litshop_core::CollectionDefinition;
        let definition =
            |id: &str, parent: Option<&str>, name: &str, deleted: bool| CollectionDefinition {
                id: id.into(),
                parent_id: parent.map(str::to_owned),
                name: name.into(),
                deleted,
            };
        let org = LibraryOrganization {
            revision: 7,
            saved_searches: vec![],
            source_saved_search_receipts: vec![],
            source_feed_subscription_receipts: vec![],
            collections: vec![
                definition("a", None, "Methods", false),
                definition("b", Some("a"), "Trials", false),
                definition("c", None, "Trials", false),
                definition("d", None, "Removed", true),
                definition("e", Some("d"), "Hidden descendant", false),
                definition("cycle", Some("cycle"), "Cycle", false),
            ],
        };
        let all = collection_choices(&org, "", None);
        assert_eq!(
            all.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert_eq!(all[1].path, "Methods / Trials");
        let trials = collection_choices(&org, "trials", Some("a"));
        assert_eq!(
            trials.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert!(collection_choices(&org, "removed", None).is_empty());
    }
    #[test]
    fn exact_review_requires_every_row_and_cancelled_job_owns_gate() {
        let mut review = ReviewDocument {
            rows: vec!["one".into(), "two".into(), "three".into()],
            seen: vec![false; 3],
            enabled_notified: false,
        };
        assert!(!review.all_seen());
        assert_eq!(review.show(0), "one");
        assert_eq!(review.show(2), "three");
        assert!(!review.all_seen());
        assert_eq!(review.show(1), "two");
        assert!(review.all_seen());
        let (tx, rx) = mpsc::sync_channel(1);
        let flag = Arc::new(AtomicBool::new(false));
        let job = Pending {
            generation: 3,
            cancel: flag.clone(),
            rx,
        };
        assert!(!flag.load(Ordering::Acquire));
        drop(job);
        assert!(flag.load(Ordering::Acquire));
        assert!(tx.try_send(Err(anyhow!("stale"))).is_err());
    }
}
