//! Built-in ACP catalog and managed installer UI. Catalog discovery is metadata
//! only. Hash review, probe, install, and proxy persistence run off GPUI's
//! event loop. Every worker carries an opaque generation; stale results cannot
//! populate a profile or approve a new action.
use super::*;
use gpui_component::{Disableable, Sizable};
use litshop_plugins::agent_catalog::{
    AgentCandidate, AgentCandidateReview, AgentDetection, AgentKind, AgentProbe, AgentStatus, ManagedInstallIssue,
    builtin_agent_catalog, default_managed_root, discover_agents, discover_selected_agent, discover_selected_agents, probe_reviewed,
};
use litshop_plugins::agent_installer::{InstallPlan, InstallProgress, install, plan_install};
use litshop_network::{ProxyManager, ProxyRoute, ProxyTarget};
use std::sync::atomic::AtomicBool;

#[derive(Default)]
struct Generation(u64);
impl Generation {
    fn next(&mut self) -> Result<u64> {
        self.0 = self.0.checked_add(1).context("catalog generation exhausted")?;
        Ok(self.0)
    }
    fn current(&self, value: u64) -> bool { self.0 == value }
}

struct Pending<T> {
    id: u64,
    rx: mpsc::Receiver<(u64,T)>,
}
fn background<T: Send + 'static>(
    generation: &mut Generation, name:&str, work: impl FnOnce()->T + Send + 'static,
) -> Result<Pending<T>> {
    let id=generation.next()?;
    let (tx,rx)=mpsc::channel();
    std::thread::Builder::new().name(name.into()).spawn(move||{
        let result=work();
        let _=tx.send((id,result));
    })?;
    Ok(Pending{id,rx})
}

fn status_key(status:&AgentStatus)->&'static str{
    match status {
        AgentStatus::Missing=>"agent.catalog.missing",
        AgentStatus::Found=>"agent.catalog.found",
        AgentStatus::Unsupported=>"agent.catalog.unsupported",
        AgentStatus::Ready=>"agent.catalog.ready",
        AgentStatus::Failed=>"agent.catalog.failed",
    }
}
fn title(kind:AgentKind)->String{
    builtin_agent_catalog().into_iter().find(|e|e.kind==kind).map(|e|e.name.to_owned())
        .unwrap_or_else(||i18n::text("agent.catalog.title").into())
}
fn safe_notice(message:&str)->String{
    // Provider stderr/response is never included, and no sensitive environment
    // values are copied into UI state. Backend notices are bounded again here.
    approval_visible(&message.chars().take(512).collect::<String>())
}


// Backend catalog diagnostics are finite, static messages. Match only the
// exact application-owned strings; never guess at provider output.
fn catalog_reason_key(message:&str)->Option<&'static str>{
    Some(match message {
        "Found locally; an exact reviewed ACP v1 handshake is required."=>"agent.catalog.reason-found",
        "Managed install has an unsupported launch contract."=>"agent.catalog.reason-managed-contract",
        "Managed installation metadata or integrity check failed."=>"agent.catalog.reason-managed-integrity",
        "Local wrapper or executable is not supported; install a direct native binary or its official Node package."=>"agent.catalog.reason-wrapper",
        "Codex CLI found; a maintained codex-acp adapter is still required."=>"agent.catalog.reason-codex",
        "No local ACP agent found."=>"agent.catalog.reason-missing",
        "ACP initialization failed or timed out."=>"agent.catalog.reason-timeout",
        "Reviewed CODEX_PATH is incompatible or its version could not be verified. Omit the override to use the adapter's bundled runtime."=>"agent.catalog.reason-codex-path",
        "ACP v1 initialized successfully. Provider login/model access not tested."=>"agent.catalog.reason-ready",
        "ACP v1 initialized successfully. Version unavailable; provider login/model access not tested."=>"agent.catalog.reason-ready-no-version",
        _=>return None,
    })
}
fn catalog_notice(message:&str)->String{
    catalog_reason_key(message).map(|key|i18n::text(key).to_owned()).unwrap_or_else(||safe_notice(message))
}
fn review_row(label:&str,value:&str,columns:usize)->Div{
    // A value is not abbreviated or hidden behind a tooltip. The complete
    // scrollable approval document retains all hashes, URLs and paths. The
    // preexisting approval escape routine exposes hidden controls.
    div().flex().flex_col().gap_1().min_w_0().py_1()
        .border_b_1().border_color(rgb(ds::LINE))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(label)))
        .child(agent_review_view::value_view(&approval_visible(value),columns))
}
fn review_lines(value:&[String])->String{
    // Numbering preserves argument boundaries even for whitespace and empty
    // values. Escape each argument separately before joining display lines.
    if value.is_empty(){return "0".to_owned();}
    value.iter().enumerate().map(|(i,v)|format!("{} [{}]: {}",i+1,v.chars().count(),approval_visible(v))).collect::<Vec<_>>().join("\n")
}
fn review_list(label:&str,visible:&str,columns:usize)->Div{
    div().flex().flex_col().gap_1().min_w_0().py_1()
        .border_b_1().border_color(rgb(ds::LINE))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(label)))
        .child(agent_review_view::value_view(visible,columns))
}
fn review_scroll(id:&'static str)->gpui::Stateful<Div>{
    div().id(id).flex().flex_col().gap_1().p_2().min_h(px(180.)).max_h(px(430.))
        .min_w_0().overflow_y_scroll().border_1().border_color(rgb(ds::LINE)).rounded_md().bg(rgb(ds::SURFACE))
}
// Route summaries are generated by the network crate, not by agents. Parse
// only the exact current format; preserve the complete original if it changes.
fn route_review(summary:&str,columns:usize)->Div{
    let display=(||{
        let (mode,rest)=summary.split_once("; HTTP: ")?;
        let mode=match mode{
            "direct"=>i18n::text("agent.proxy.direct"),
            "explicit"=>i18n::text("agent.proxy.explicit"),
            "system environment"=>i18n::text("agent.proxy.system"),
            _=>return None,
        };
        let (http,rest)=rest.split_once("; HTTPS: ")?;
        let (https,rest)=rest.split_once("; bypass: ")?;
        let bypass=rest.strip_suffix("; ACP child routing is advisory (environment, not sandbox)")?;
        let endpoint=|s:&str|if s=="direct"{i18n::text("agent.proxy.direct").to_owned()}else{approval_visible(s)};
        Some(format!("{mode}\nHTTP: {}\nHTTPS: {}\n{}: {}\n{}",endpoint(http),endpoint(https),i18n::text("agent.proxy.bypass"),approval_visible(bypass),i18n::text("agent.catalog.review-route-note")))
    })();
    if let Some(display)=display{review_list("agent.proxy.title",&display,columns)}
    else{review_row("agent.proxy.title",summary,columns)}
}
fn install_review(plan:&InstallPlan,columns:usize)->Div{
    let mut view=review_scroll("agent-catalog-install-review")
        .child(review_row("agent.catalog.review-version",plan.version(),columns))
        .child(review_row("agent.catalog.review-source",plan.source(),columns))
        .child(review_row("agent.catalog.review-publisher",plan.publisher(),columns));
    // The installer owns the immutable pin and route summary. Display each
    // of its lines independently (not JSON-escaped), preserving unknown
    // lines rather than interpreting them. Only fixed prose is localized.
    for line in plan.details().lines(){
        let fixed=match line{
            "Official ACP registry release pin. Private versioned install; no scripts or admin rights."=>Some("agent.catalog.install-native-note"),
            "Extracted without npm lifecycle scripts; launches Node directly."=>Some("agent.catalog.install-node-note"),
            "Existing version slots may be reused only after local receipt and pin verification (not a fresh publisher download)."=>Some("agent.catalog.install-reuse-note"),
            _=>None,
        };
        if let Some(key)=fixed{
            view=view.child(muted(i18n::text(key)));
        }else if let Some(route)=line.strip_prefix("Download route: "){
            view=view.child(route_review(route,columns));
        }else{
            let (label,value)=if let Some(v)=line.strip_prefix("SHA-256: "){("agent.review-sha256",v)}
                else if let Some(v)=line.strip_prefix("Pinned dependency lock SHA-256: "){("agent.catalog.review-lock",v)}
                else{("agent.catalog.review-component",line)};
            view=view.child(review_row(label,value,columns));
        }
    }
    div().min_w_0().child(view)
}
fn candidate_review(review:&AgentCandidateReview,columns:usize)->Div{
    let candidate=review.candidate();
    let mut view=review_scroll("agent-catalog-probe-review")
        .child(review_row("agent.review-operation",i18n::text("agent.catalog.review-operation"),columns))
        .child(review_list("agent.program",&agent_review_view::path_review_text(&candidate.program.to_string_lossy()),columns))
        .child(review_row("agent.review-sha256",review.program_sha256(),columns))
        .child(review_list("agent.args",&review_lines(&candidate.args),columns))
        .child(review_list("agent.catalog.review-version-args",&review_lines(&candidate.version_args),columns))
        .child(route_review(&review.network_summary(),columns));
    if let Some(args)=review.fallback_args(){
        view=view.child(review_list("agent.catalog.review-fallback-args",&review_lines(args),columns));
    }
    if let Some(path)=&candidate.codex_path{
        view=view.child(review_list("agent.catalog.review-codex-path",&agent_review_view::path_review_text(&path.to_string_lossy()),columns));
    }
    for (path,hash) in review.auxiliary_hashes(){
        view=view.child(review_list("agent.catalog.review-auxiliary",&agent_review_view::path_review_text(&path.to_string_lossy()),columns))
            .child(review_row("agent.review-sha256",&hash,columns));
    }
    div().min_w_0().child(view)
}

enum Dialog {
    Waiting(AgentKind,&'static str),
    Candidate(AgentKind,AgentCandidateReview),
    Install(AgentKind,InstallPlan),
    Installing(AgentKind,String),
    Probed(AgentKind,AgentProbe),
    Problem(AgentKind,&'static str,String),
}
impl Dialog {
    fn kind(&self)->AgentKind {
        match self{
            Self::Waiting(k,_)|Self::Candidate(k,_)|Self::Install(k,_)|
            Self::Installing(k,_)|Self::Probed(k,_)|Self::Problem(k,_,_)=>*k,
        }
    }
}
enum WorkerResult{
    Candidate(Result<AgentCandidateReview>),
    SelectedCandidate(Result<AgentCandidateReview>),
    Plan(Result<InstallPlan>),
    Probe(Result<AgentProbe>),
    Installed(Result<(Vec<AgentDetection>,Option<AgentCandidateReview>)>),
}
struct InstallJob {
    pending:Pending<WorkerResult>,
    cancel:Arc<AtomicBool>,
    progress:mpsc::Receiver<InstallProgress>,
}
enum Job{
    Ordinary(Pending<WorkerResult>),
    Install(InstallJob),
}
impl Job {
    fn pending(&self)->&Pending<WorkerResult>{
        match self{Self::Ordinary(p)=>p,Self::Install(job)=>&job.pending}
    }
    fn cancel(&self){
        if let Self::Install(job)=self{job.cancel.store(true,Ordering::Release);}
    }
}

#[derive(Clone)]
enum SelectionTarget {
    Catalog,
    Detected(AgentCandidate),
    Selected(PathBuf),
}

/// Advisory metadata only. A selected folder or unknown custom file never
/// implicitly changes provider, opens a review, launches a program, or plans
/// an install. The explicit Test action later reviews the exact candidate.
#[derive(Clone,Debug,PartialEq,Eq)]
struct PickerPathKey{path:PathBuf,kind:Option<AgentKind>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum PickerPathShape{File,Directory,Unavailable}
struct PickerPathObservation{key:PickerPathKey,generation:u64,shape:PickerPathShape,candidates:Vec<AgentCandidate>}
struct PickerPathPending{key:PickerPathKey,generation:u64,rx:mpsc::Receiver<PickerPathObservation>}
struct QueuedPickerPath{generation:u64,key:PickerPathKey,due:std::time::Instant}
fn picker_local_path(path:&Path)->bool{
    #[cfg(windows)]{use std::path::{Component,Prefix};if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))){return false}}
    path.is_absolute()&&path.to_str().is_some_and(|s|!s.is_empty()&&s.len()<=4096&&!s.chars().any(char::is_control))&&!path.components().any(|c|matches!(c,std::path::Component::ParentDir))
}
fn inspect_picker_path(key:PickerPathKey,generation:u64)->PickerPathObservation{
    // Like backend discovery, do not auto-inspect UNC, traversal or malformed
    // paths. A manual custom declaration is still explicitly reviewed later.
    let shape=if picker_local_path(&key.path){match std::fs::metadata(&key.path){Ok(m) if m.is_file()=>PickerPathShape::File,Ok(m) if m.is_dir()=>PickerPathShape::Directory,_=>PickerPathShape::Unavailable}}else{PickerPathShape::Unavailable};
    let candidates=if shape==PickerPathShape::Unavailable{vec![]}else{default_managed_root().and_then(|root|match key.kind{
        Some(kind)=>discover_selected_agent(kind,&key.path,&root).map(|candidate|vec![candidate]),
        None=>discover_selected_agents(&key.path,&root),
    }).unwrap_or_default()};
    PickerPathObservation{key,generation,shape,candidates}
}
#[derive(Default)]
pub(super) struct CatalogUi{
    picker_kind:Option<AgentKind>,
    picker_candidate:Option<AgentCandidate>,
    picker_fill_generation:Generation,
    picker_path_subscription:Option<gpui::Subscription>,
    path_generation:Generation,
    path_queue:Option<QueuedPickerPath>,
    path_pending:Option<PickerPathPending>,
    path_observation:Option<PickerPathObservation>,
    retry_target:Option<SelectionTarget>,
    scan_generation:Generation,
    scan:Option<Pending<Result<Vec<AgentDetection>>>>,
    entries:Vec<AgentDetection>,
    verified:BTreeMap<String,AgentProbe>,
    scan_error:bool,
    run_generation:Generation,
    job:Option<Job>,
    dialog:Option<Dialog>,
    proxy:ProxyUi,
}
impl CatalogUi {
    /// Display-only recognition of a saved exact profile. Managed receipt
    /// kind or already-discovered preset path+arguments, never a guessed
    /// profile name or arbitrary executable basename. No scan or launch.
    pub(super) fn recognizes_kind(&self,profile:&AgentProfile,kind:AgentKind)->bool{
        profile.managed_pin.as_ref().is_some_and(|pin|pin.kind==kind)
            ||self.entries.iter().any(|entry|entry.candidate.as_ref().is_some_and(|candidate|
                candidate.kind==kind&&candidate.program==profile.program&&candidate.args==profile.args))
    }
    fn clear_picker_path(&mut self){let _=self.path_generation.next();self.path_queue=None;self.path_observation=None;}
    fn queue_picker_path(&mut self,key:Option<PickerPathKey>){
        if key.as_ref().is_some_and(|k|self.path_observation.as_ref().is_some_and(|o|&o.key==k&&self.path_generation.current(o.generation))||self.path_queue.as_ref().is_some_and(|q|&q.key==k)||self.path_pending.as_ref().is_some_and(|p|&p.key==k&&self.path_generation.current(p.generation))){return}
        self.clear_picker_path();
        if let Some(key)=key{self.path_queue=Some(QueuedPickerPath{generation:self.path_generation.0,key,due:std::time::Instant::now()+Duration::from_millis(200)});}
    }
    fn selected_path(&self,key:&PickerPathKey)->Option<&PickerPathObservation>{
        self.path_observation.as_ref().filter(|o|&o.key==key&&self.path_generation.current(o.generation))
    }
    fn poll_picker_path(&mut self)->bool{
        let mut changed=false;
        if let Some(work)=self.path_pending.as_ref(){
            match work.rx.try_recv(){
                Ok(observed)=>{if self.path_generation.current(observed.generation)&&work.generation==observed.generation{self.path_observation=Some(observed);}self.path_pending=None;changed=true;}
                Err(mpsc::TryRecvError::Disconnected)=>{if self.path_generation.current(work.generation){self.path_observation=Some(PickerPathObservation{key:work.key.clone(),generation:work.generation,shape:PickerPathShape::Unavailable,candidates:vec![]});}self.path_pending=None;changed=true;}
                Err(mpsc::TryRecvError::Empty)=>{},
            }
        }
        // Single bounded metadata worker, latest input wins. Keystrokes do
        // not create concurrent scans or wait on filesystem I/O on GPUI.
        if self.path_pending.is_none()&&self.path_queue.as_ref().is_some_and(|q|q.due<=std::time::Instant::now()){
            if let Some(q)=self.path_queue.take(){if self.path_generation.current(q.generation){
                let (tx,rx)=mpsc::channel();let generation=q.generation;let key=q.key.clone();
                match std::thread::Builder::new().name("agent-picker-identify".into()).spawn(move||{let _=tx.send(inspect_picker_path(q.key,generation));}){
                    Ok(_)=>self.path_pending=Some(PickerPathPending{key,generation,rx}),
                    Err(_)=>self.path_observation=Some(PickerPathObservation{key,generation,shape:PickerPathShape::Unavailable,candidates:vec![]}),
                }
                changed=true;
            }}
        }changed
    }
    pub(super) fn scan(&mut self) {
        if self.scan.is_some(){return;}
        self.scan_error=false;
        self.scan=background(&mut self.scan_generation,"agent-catalog-scan",||{
            let root=default_managed_root()?;
            Ok(discover_agents(&root))
        }).map_err(|_|self.scan_error=true).ok();
    }
    /// A closed display-only view of the existing owner scan. No extra scan,
    /// executable inspection, environment/path or argv leaves this method.
    pub(super) fn add_agent_choices(&self)->serde_json::Value{
        let mut rows:Vec<_>=builtin_agent_catalog().into_iter().map(|entry|{
            let status=if self.scan.is_some(){"scanning"}else if self.scan_error{"unavailable"}else{
                match self.entries.iter().find(|row|row.entry.kind==entry.kind).map(|row|row.status){
                    Some(AgentStatus::Found|AgentStatus::Ready)=>"found",
                    Some(AgentStatus::Missing)=>"missing",
                    Some(AgentStatus::Unsupported)=>"unsupported",
                    Some(AgentStatus::Failed)|None=>"unavailable",
                }
            };
            serde_json::json!({"preset":entry.id,"status":status})
        }).collect();
        rows.push(serde_json::json!({"preset":"custom","status":"manual"}));
        serde_json::Value::Array(rows)
    }
    pub(super) fn opened(&mut self){
        self.scan();self.proxy.load();
    }
    /// Network settings open from the actual stored device configuration.
    /// ProxyUi::load preserves an in-progress edit or save.
    pub(super) fn open_network(&mut self){self.proxy.load();}
    pub(super) fn has_dialog(&self)->bool{ self.dialog.is_some() }
    fn current_dialog(&self,generation:u64,kind:AgentKind)->bool{
        self.run_generation.current(generation)&&self.dialog.as_ref().is_some_and(|d|d.kind()==kind)
    }
    pub(super) fn shutdown(&self){ if let Some(job)=&self.job{job.cancel();} }
    /// An approved installation may be at the publication boundary; request
    /// its existing cooperative cancellation and keep the owner/modal until
    /// the worker reports its actual outcome. Metadata scanning is harmless;
    /// an in-flight probe/review is not silently abandoned.
    pub(super) fn prepare_close(&mut self)->bool{
        if self.job.is_some(){self.dismiss();false}else{true}
    }
    fn select(&mut self,kind:AgentKind)->Result<()>{
        self.select_target(kind,SelectionTarget::Catalog)
    }
    fn select_target(&mut self,kind:AgentKind,target:SelectionTarget)->Result<()>{
        anyhow::ensure!(self.dialog.is_none()&&self.job.is_none(),i18n::text("agent.catalog.busy"));
        let retry=target.clone();
        let pending=match target{
            SelectionTarget::Selected(path)=>{
                // Explicit file/directory selection must never fall back to
                // a different PATH or managed install candidate.
                anyhow::ensure!(path.is_absolute(),i18n::text("agent.catalog.selected-path-invalid"));
                background(&mut self.run_generation,"agent-selected-discovery",move||{
                    WorkerResult::SelectedCandidate((||{
                        let root=default_managed_root()?;
                        discover_selected_agent(kind,&path,&root)?.review()
                    })())
                })?
            }
            SelectionTarget::Detected(candidate)=>{
                anyhow::ensure!(candidate.kind==kind,"Agent selection changed");
                background(&mut self.run_generation,"agent-catalog-review",move||{
                    WorkerResult::Candidate(candidate.review())
                })?
            }
            SelectionTarget::Catalog=>{
                anyhow::ensure!(self.scan.is_none()&&!self.scan_error&&!self.entries.is_empty(),i18n::text("agent.catalog.scan-first"));
                let candidate=self.entries.iter().find(|entry|entry.entry.kind==kind).and_then(|entry|entry.candidate.clone());
                if let Some(candidate)=candidate{
                    return self.select_target(kind,SelectionTarget::Detected(candidate));
                }
                // Missing components offer the exact pinned install plan,
                // only after the owner chooses Install. No implicit download.
                let pending=background(&mut self.run_generation,"agent-install-plan",move||{
                    WorkerResult::Plan(plan_install(kind))
                })?;
                self.retry_target=Some(retry);
                self.job=Some(Job::Ordinary(pending));
                self.dialog=Some(Dialog::Waiting(kind,"agent.catalog.plan"));
                return Ok(());
            }
        };
        self.retry_target=Some(retry);
        self.job=Some(Job::Ordinary(pending));
        self.dialog=Some(Dialog::Waiting(kind,"agent.catalog.prepare"));
        Ok(())
    }
    fn start_probe(&mut self)->Result<()>{
        anyhow::ensure!(self.job.is_none(),i18n::text("agent.catalog.busy"));
        let Some(Dialog::Candidate(kind,review))=&self.dialog else{anyhow::bail!("Agent review changed")};
        let (kind,review)=(*kind,review.clone());
        let pending=background(&mut self.run_generation,"agent-catalog-probe",move||{
            WorkerResult::Probe(probe_reviewed(&review,true))
        })?;
        self.job=Some(Job::Ordinary(pending));
        self.dialog=Some(Dialog::Waiting(kind,"agent.catalog.probing"));
        Ok(())
    }
    fn start_install(&mut self)->Result<()>{
        anyhow::ensure!(self.job.is_none(),i18n::text("agent.catalog.busy"));
        anyhow::ensure!(matches!(self.dialog,Some(Dialog::Install(_, _))),"Installation review changed");
        let Some(Dialog::Install(kind,plan))=self.dialog.take() else{unreachable!()};
        let cancel=Arc::new(AtomicBool::new(false));
        let worker_cancel=cancel.clone();
        let (tx,rx)=mpsc::sync_channel::<InstallProgress>(64);
        // User clicked the exact plan's Install control. No process launch or
        // login is authorized by this action. Re-scan installed component from
        // disk before offering a separate executable hash review.
        let pending=background(&mut self.run_generation,"agent-catalog-install",move||{
            WorkerResult::Installed((||{
                let root=default_managed_root()?;
                let installed=install(&root,&plan,true,&worker_cancel,|progress|{let _=tx.try_send(progress);})?;
                let found=discover_agents(&root);
                let review=found.iter().find(|d|d.entry.kind==kind)
                    // If the managed install failed verification, a separately
                    // found local program is not the just-installed receipt.
                    .filter(|d|d.managed_issue.is_none())
                    .and_then(|d|d.candidate.as_ref())
                    .filter(|c|same_install(&c.program,&c.args,&installed.program,&installed.args))
                    .filter(|_|!worker_cancel.load(Ordering::Acquire))
                    .map(|c|c.review()).transpose()?;
                Ok((found,review))
            })())
        });
        match pending {
            Ok(pending)=>{
                self.job=Some(Job::Install(InstallJob{pending,cancel,progress:rx}));
                self.dialog=Some(Dialog::Installing(kind,i18n::text("agent.catalog.download").into()));
                Ok(())
            }
            Err(e)=>{self.dialog=Some(Dialog::Problem(kind,"agent.catalog.install-failed",String::new()));Err(e)}
        }
    }
    fn dismiss(&mut self){
        // Keep the single job until it actually settles; otherwise a Cancel
        // followed by another Install click can launch overlapping writers.
        if let Some(job)=&self.job{
            job.cancel();
            if let Some(Dialog::Installing(_,text))=&mut self.dialog{
                *text=i18n::text("agent.catalog.cancelling").into();
            }
            return;
        }
        self.dialog=None;self.retry_target=None;
        let _=self.run_generation.next();
    }
    fn retry(&mut self)->Result<()>{
        anyhow::ensure!(self.job.is_none(),i18n::text("agent.catalog.busy"));
        let kind=self.dialog.as_ref().context("Catalog dialog closed")?.kind();
        let target=self.retry_target.clone().unwrap_or(SelectionTarget::Catalog);
        self.dialog=None;
        self.select_target(kind,target)
    }
    fn next_profile(&self)->Result<AgentProfile>{
        let Some(Dialog::Probed(_,probe))=&self.dialog else{anyhow::bail!("Agent probe changed")};
        // Ready certifies initialize, not authentication or literature
        // capability. The existing launch review remains authoritative.
        anyhow::ensure!(matches!(probe.status,AgentStatus::Ready),i18n::text("agent.catalog.probe-failed"));
        let mut profile=probe.candidate.profile()?;
        if let Some(witness)=&probe.transport_witness{
            // The draft is visible and editable before save. Capability
            // observed on the exact catalog probe is not a grant, and we
            // do not claim the new profile ID was independently probed.
            profile.research_transport=if witness.capabilities().native_v1{litshop_plugins::agent_profiles::ResearchTransport::Native}else{litshop_plugins::agent_profiles::ResearchTransport::Xml};
        }
        Ok(profile)
    }
    pub(super) fn poll(&mut self)->bool{
        let mut changed=self.proxy.poll()|self.poll_picker_path();
        if let Some(pending)=&self.scan{
            match pending.rx.try_recv(){
                Ok((generation,entries))=>{
                    if self.scan_generation.current(generation)&&pending.id==generation{
                        match entries{Ok(entries)=>{self.entries=entries;self.scan_error=false;self.verified.clear();},Err(_)=>{self.entries.clear();self.scan_error=true;}}
                    }
                    self.scan=None;changed=true;
                }
                Err(mpsc::TryRecvError::Disconnected)=>{self.scan=None;self.scan_error=true;changed=true;}
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
        if let Some(Job::Install(job))=&self.job{
            // Bound each UI poll even when the download producer is fast.
            let mut last=None;
            for _ in 0..256 { match job.progress.try_recv(){Ok(progress)=>last=Some(progress),Err(_)=>break} }
            if let Some(progress)=last{
                if !job.cancel.load(Ordering::Acquire){
                    if let Some(Dialog::Installing(_,text))=&mut self.dialog{*text=progress_text(progress);changed=true;}
                }
            }
        }
        let Some(job)=self.job.as_ref()else{return changed};
        let pending=job.pending();
        let (generation,result)=match pending.rx.try_recv(){
            Ok((generation,result))=>(generation,Some(result)),
            Err(mpsc::TryRecvError::Empty)=>return changed,
            Err(mpsc::TryRecvError::Disconnected)=>(pending.id,None),
        };
        self.job=None;
        if !self.run_generation.current(generation){return true;}
        let Some(dialog)=&self.dialog else{return true};
        let kind=dialog.kind();
        self.dialog=Some(match result{
            Some(WorkerResult::Candidate(Ok(review))|WorkerResult::SelectedCandidate(Ok(review))) if review.candidate().kind==kind=>Dialog::Candidate(kind,review),
            Some(WorkerResult::SelectedCandidate(_))=>Dialog::Problem(kind,"agent.catalog.selected-path-invalid",String::new()),
            Some(WorkerResult::Candidate(_))=>Dialog::Problem(kind,"agent.catalog.review-failed",String::new()),
            Some(WorkerResult::Plan(Ok(plan))) if plan.kind()==kind=>Dialog::Install(kind,plan),
            Some(WorkerResult::Plan(_))=>Dialog::Problem(kind,"agent.catalog.no-install",
                builtin_agent_catalog().into_iter().find(|e|e.kind==kind).map(|e|e.install_url.into()).unwrap_or_default()),
            Some(WorkerResult::Probe(Ok(probe)))=>{
                if matches!(probe.status,AgentStatus::Ready){
                    if let Some(entry)=self.entries.iter().find(|entry|entry.entry.kind==kind&&entry.candidate.as_ref().is_some_and(|c|c.program==probe.candidate.program&&c.args==probe.candidate.args)){
                        self.verified.insert(entry.entry.id.into(), probe.clone());
                    }
                }
                Dialog::Probed(kind,probe)
            }
            Some(WorkerResult::Probe(Err(_)))=>Dialog::Problem(kind,"agent.catalog.probe-failed",String::new()),
            Some(WorkerResult::Installed(Ok((entries,review))))=>{
                // A pre-install scan can never overwrite newly installed state.
                let _=self.scan_generation.next();
                self.scan=None;self.entries=entries;self.verified.clear();self.scan_error=false;
                match review{
                    Some(review)=>{self.retry_target=Some(SelectionTarget::Detected(review.candidate().clone()));Dialog::Candidate(kind,review)},
                    None=>Dialog::Problem(kind,"agent.catalog.installed-rescan",String::new()),
                }
            }
            Some(WorkerResult::Installed(Err(_)))=>Dialog::Problem(kind,"agent.catalog.install-failed",String::new()),
            None=>Dialog::Problem(kind,"agent.catalog.worker-failed",String::new()),
        });
        true
    }
}
impl Drop for CatalogUi{fn drop(&mut self){self.shutdown();}}
// Windows discovery canonicalizes paths (including verbatim prefixes).
// Match the actual reviewed executable and any absolute package entrypoint,
// not merely the spelling returned by the installer. No fallback to a
// different executable with the same basename.
fn same_install(a:&Path,b:&[String],other:&Path,other_args:&[String])->bool{
    fn same_path(a:&Path,b:&Path)->bool{
        a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a,b)|a==b)
    }
    same_path(a,other)&&b.len()==other_args.len()&&b.iter().zip(other_args).all(|(left,right)|{
        left==right||(Path::new(left).is_absolute()&&Path::new(right).is_absolute()&&same_path(Path::new(left),Path::new(right)))
    })
}
fn progress_text(progress:InstallProgress)->String{
    match progress{
        InstallProgress::Downloading{bytes,total}=>{
            let amount=format!("{:.1}",bytes as f64/(1024.*1024.));
            let amount=if let Some(total)=total{format!("{amount} / {:.1} MiB",total as f64/(1024.*1024.))}else{format!("{amount} MiB")};
            format!("{} · {}",i18n::text("agent.catalog.download"),amount)
        },
        InstallProgress::Verifying=>i18n::text("agent.catalog.verifying").into(),
        InstallProgress::Extracting=>i18n::text("agent.catalog.extracting").into(),
        InstallProgress::InstallingDependencies=>i18n::text("agent.catalog.dependencies").into(),
        InstallProgress::Activating=>i18n::text("agent.catalog.activating").into(),
        InstallProgress::Complete=>i18n::text("agent.catalog.installed").into(),
    }
}
fn chip(key:&'static str)->Div{
    div().rounded_md().text_xs().text_color(rgb(ds::MUTED)).bg(rgb(0xEDF0F4))
        .px_2().py_1().child(i18n::compact(key))
}
fn panel(title_key:&'static str,icon:&'static str,body:Div)->Div{
    div().flex().flex_col().min_w_0().border_1().border_color(rgb(ds::LINE)).rounded_md()
        .child(div().bg(rgb(0xF8F9FA)).px_3().py_2().border_b_1().border_color(rgb(ds::LINE))
            .flex().items_center().gap_2().child(ds::icon(icon,ds::MUTED,16.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_sm().child(i18n::text(title_key))))
        .child(body)
}
/// Match gpui-component's Medium Input height (h_8), including its border.
fn picker_field_icon(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    key: &'static str,
    glyph_size: f32,
) -> gpui::Stateful<Div> {
    let tip=i18n::text(key).to_owned();
    div().id(id).size_8().flex_shrink_0().tab_index(0)
        .flex().items_center().justify_center().rounded_md().cursor_pointer()
        .border_1().border_color(rgb(ds::LINE)).bg(rgb(ds::SURFACE))
        .hover(|s|s.bg(rgb(ds::HOVER)))
        .focus(|s|s.border_color(rgb(ds::ACCENT)).bg(rgb(ds::ACCENT_HOVER)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(ds::icon(icon,ds::MUTED,glyph_size))
}
impl AgentWindow{
    /// Only fill an untouched form from metadata discovery. Never overwrite
    /// an owner-entered path or cross into a later preset/form generation.
    fn fill_detected_picker(&mut self,kind:AgentKind,window:&mut Window,cx:&mut Context<Self>){
        if !self.add_profile_dialog||self.catalog.picker_kind!=Some(kind)||self.catalog.job.is_some()||self.catalog.dialog.is_some()
            ||!self.form.program.read(cx).value().is_empty(){return;}
        let Some(candidate)=self.catalog.entries.iter().find(|d|d.entry.kind==kind).and_then(|d|d.candidate.clone())else{return;};
        let display=crate::path_display::visible_path(&candidate.program);
        self.form.program_path=Some(candidate.program.clone());
        self.form.program.update(cx,|v,cx|v.set_value(display,window,cx));
        // The known argv is part of the metadata candidate, not custom
        // editable shell fragments. Review shows the exact program + argv.
        self.catalog.picker_candidate=Some(candidate);self.catalog.clear_picker_path();
    }
    pub(super) fn bind_picker_path_detection(&mut self,cx:&mut Context<Self>){
        let form=self.form.program.entity_id();let kind=self.catalog.picker_kind;
        self.catalog.picker_path_subscription=Some(cx.subscribe(&self.form.program,move|this,_,event,cx|{
            if this.add_profile_dialog&&this.form.program.entity_id()==form&&this.catalog.picker_kind==kind&&this.catalog.job.is_none()&&this.catalog.dialog.is_none()
                &&matches!(event,gpui_component::input::InputEvent::Change|gpui_component::input::InputEvent::PressEnter{..}){
                this.refresh_picker_path_detection(cx);cx.notify();
            }
        }));
    }
    fn picker_path_key(&self,cx:&Context<Self>)->Option<PickerPathKey>{
        let text=self.form.program.read(cx).value().to_string();if text.is_empty(){return None}
        let path=self.form.program_path.as_ref().filter(|p|crate::path_display::visible_path(p)==text).cloned().unwrap_or_else(||PathBuf::from(text));
        Some(PickerPathKey{path,kind:self.catalog.picker_kind})
    }
    fn refresh_picker_path_detection(&mut self,cx:&Context<Self>){
        let text=self.form.program.read(cx).value().to_string();
        if self.catalog.picker_candidate.as_ref().is_some_and(|c|Some(c.kind)==self.catalog.picker_kind&&crate::path_display::visible_path(&c.program)==text){return}
        self.catalog.picker_candidate=None;
        if self.form.program_path.as_ref().is_some_and(|p|crate::path_display::visible_path(p)!=text){self.form.program_path=None;}
        // A manual edit, including clearing the field, cancels auto-fill.
        // Programmatic autofill handles the candidate separately below.
        if !text.is_empty(){let _=self.catalog.picker_fill_generation.next();}
        let key=self.picker_path_key(cx);self.catalog.queue_picker_path(key);
    }
    pub(super) fn select_picker_kind(&mut self,kind:AgentKind,window:&mut Window,cx:&mut Context<Self>){
        if !self.add_profile_dialog||self.catalog.job.is_some()||self.catalog.dialog.is_some(){return;}
        self.reset_profile_form(None,window,cx);
        self.catalog.picker_kind=Some(kind);self.catalog.picker_candidate=None;
        let form=self.form.program.entity_id();
        let fill=self.catalog.picker_fill_generation.next().ok();self.catalog.clear_picker_path();
        self.bind_picker_path_detection(cx);
        if self.catalog.scan.is_none(){
            self.fill_detected_picker(kind,window,cx);
        }else{
            // The Add window starts its own metadata scan in AgentWindow::new.
            // Poll that exact scan with the owning window so a late completion
            // can populate the input, without mutating InputState in render.
            let scan=self.catalog.scan_generation.0;
            let executor=cx.background_executor().clone();
            cx.spawn_in(window,async move|weak,cx|{for _ in 0..600{
                executor.timer(Duration::from_millis(100)).await;
                let mut keep=false;
                let updated=cx.update(|window,app|{
                    let _=weak.update(app,|this,cx|{
                        if !this.add_profile_dialog||this.form.program.entity_id()!=form
                            ||this.catalog.picker_kind!=Some(kind)||!this.catalog.scan_generation.current(scan)
                            ||!fill.is_some_and(|g|this.catalog.picker_fill_generation.current(g))
                            ||this.closing.load(Ordering::Acquire){return;}
                        if !this.form.program.read(cx).value().is_empty()||this.catalog.dialog.is_some(){return;}
                        if this.catalog.scan.is_some(){keep=true;return;}
                        this.fill_detected_picker(kind,window,cx);cx.notify();
                    });
                });
                if updated.is_err()||!keep{break;}
            }}).detach();
        }
        cx.notify();
    }
    fn browse_picker_program(&mut self,folder:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let kind=self.catalog.picker_kind;
        let original=self.form.program.read(cx).value().to_string();
        // A late automatic scan must not race an explicitly opened picker.
        let _=self.catalog.picker_fill_generation.next();
        let request=if folder{
            crate::file_picker::Request::folder().title(i18n::text("agent.picker.program-folder"))
        }else{crate::file_picker::Request::file()};
        self.pick_agent_path(request,window,cx,move|this,path,window,cx|{
            anyhow::ensure!(this.add_profile_dialog&&this.catalog.picker_kind==kind
                &&this.catalog.job.is_none()&&this.catalog.dialog.is_none()
                &&this.form.program.read(cx).value().as_str()==original,i18n::text("agent.review-expired"));
            let display=crate::path_display::visible_path(&path);
            if kind.is_none()&&this.form.name.read(cx).value().trim().is_empty(){
                let stem=path.file_stem().and_then(|n|n.to_str()).unwrap_or("Agent");
                let name=this.registry.next_profile_name(stem);
                this.form.name.update(cx,|v,cx|v.set_value(name,window,cx));
            }
            this.catalog.picker_candidate=None;
            this.form.program_path=Some(path.clone());
            this.form.program.update(cx,|v,cx|v.set_value(display,window,cx));
            this.refresh_picker_path_detection(cx); // metadata only, no modal
            Ok(())
        })
    }
    fn prepare_picker_selection(&mut self,kind:AgentKind,cx:&Context<Self>)->Result<()>{
        anyhow::ensure!(self.add_profile_dialog&&self.catalog.picker_kind==Some(kind),i18n::text("agent.review-expired"));
        let text=self.form.program.read(cx).value().to_string();
        if text.is_empty(){
            return self.catalog.select(kind);
        }
        // A discovered npm entrypoint may be launched by Node. Retain the
        // complete detected candidate (including argv), instead of treating
        // its displayed Node executable as a newly selected package path.
        if let Some(candidate)=self.catalog.picker_candidate.as_ref().filter(|c|
            c.kind==kind&&crate::path_display::visible_path(&c.program)==text
        ).cloned(){
            return self.catalog.select_target(kind,SelectionTarget::Detected(candidate));
        }
        let path=self.form.program_path.as_ref().filter(|p|crate::path_display::visible_path(p)==text)
            .cloned().unwrap_or_else(||PathBuf::from(text));
        let key=PickerPathKey{path,kind:Some(kind)};
        anyhow::ensure!(self.catalog.selected_path(&key).is_some_and(|o|o.candidates.iter().any(|c|c.kind==kind)),"{}",i18n::text("agent.catalog.path-not-recognized"));
        // Metadata is not an approval. Resolve the actual explicit locator
        // again for the exact candidate review, never substitute PATH.
        self.catalog.select_target(kind,SelectionTarget::Selected(key.path))
    }
    fn prepare_manual_detected(&mut self,key:&PickerPathKey,generation:u64,kind:AgentKind,cx:&Context<Self>)->Result<()>{
        anyhow::ensure!(self.add_profile_dialog&&self.catalog.picker_kind.is_none()&&self.picker_path_key(cx).as_ref()==Some(key),i18n::text("agent.review-expired"));
        anyhow::ensure!(self.catalog.selected_path(key).is_some_and(|o|o.generation==generation&&o.candidates.iter().any(|c|c.kind==kind)),"{}",i18n::text("agent.review-expired"));
        self.catalog.select_target(kind,SelectionTarget::Selected(key.path.clone()))
    }
    /// Only mounted inside the explicitly opened Add window. Discovery is
    /// metadata-only. A selected executable is verified before it is run.
    pub(super) fn render_add_agent_picker(&self,cx:&mut Context<Self>)->Div {
        if self.add_committed{
            return div().size_full().min_w_0().min_h_0().flex().flex_col().p_4().gap_3()
                .child(div().text_sm().child(i18n::text("agent.settings.saved")))
                .child(div().flex_1())
                .child(div().flex().justify_end().child(Button::new("add-agent-saved-close").small().label(i18n::compact("close-services"))
                    .on_click(cx.listener(|this,_,window,cx|this.request_add_owned_close(window,cx)))));
        }
        let state=&self.catalog;
        let weak=cx.weak_entity();
        let manual=state.picker_kind.is_none();let selected_key=self.picker_path_key(cx);
        let selected=selected_key.as_ref().and_then(|key|state.selected_path(key));
        let choose=Button::new("add-agent-preset").small().label(state.picker_kind.map(title).unwrap_or_else(||i18n::text("agent.picker.custom").into()))
            .dropdown_menu(move|menu,_,_|{
                let manual=weak.clone();
                let mut menu=menu.item(PopupMenuItem::new(i18n::text("agent.picker.custom")).on_click(move|_,window,cx|{
                    let _=manual.update(cx,|this,cx|{if this.add_profile_dialog&&this.catalog.job.is_none()&&this.catalog.dialog.is_none()&&this.catalog.picker_kind.take().is_some(){this.catalog.picker_candidate=None;this.catalog.picker_path_subscription=None;let _=this.catalog.picker_fill_generation.next();this.reset_profile_form(None,window,cx);this.catalog.clear_picker_path();this.bind_picker_path_detection(cx);}cx.notify();});
                }));
                for entry in builtin_agent_catalog(){
                    let weak=weak.clone();let kind=entry.kind;
                    menu=menu.item(PopupMenuItem::new(entry.name).on_click(move|_,window,cx|{
                        let _=weak.update(cx,|this,cx|{
                            this.select_picker_kind(kind,window,cx);
                        });
                    }));
                }
                menu
            });
        let labelled=|key:&'static str,control:gpui::AnyElement|{
            div().min_w_0().flex().flex_col().gap_1().child(div().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text(key))).child(control)
        };
        let mut body=div().id("add-agent-fields").min_h_0().min_w_0().flex_1().overflow_y_scroll().flex().flex_col().gap_3().p_4()
            .child(labelled("agent.picker.provider",choose.into_any_element()));
        if manual{
            body=body.child(labelled("agent.profile-name",Input::new(&self.form.name).with_size(gpui_component::Size::Medium).into_any_element()));
        }
        let mut path_row=div().flex().items_center().gap_2().min_w_0()
            .child(div().flex_1().min_w_0().child(Input::new(&self.form.program).with_size(gpui_component::Size::Medium)))
            .child(picker_field_icon("add-agent-browse","document","agent.browse",20.).on_click(cx.listener(|this,_,window,cx|{
                let result=this.browse_picker_program(false,window,cx);this.report(result,cx);
            })));
        path_row=path_row.child(picker_field_icon("add-agent-browse-folder","folder","agent.picker.program-folder",20.).on_click(cx.listener(|this,_,window,cx|{
            let result=this.browse_picker_program(true,window,cx);this.report(result,cx);
        })));
        body=body.child(labelled("agent.program",path_row.into_any_element()));
        if manual{
            if let Some(key)=selected_key.as_ref(){
                if let Some(found)=selected{
                    if !found.candidates.is_empty(){
                        body=body.child(div().flex().flex_col().gap_1().child(muted(i18n::text("agent.catalog.path-recognized"))).children(found.candidates.iter().map(|candidate|{
                            let kind=candidate.kind;let key=key.clone();let generation=found.generation;
                            div().flex().items_center().gap_2().child(div().flex_1().min_w_0().text_sm().child(title(kind)))
                                .child(Button::new(("add-agent-known-path",kind as usize)).small().label(i18n::compact("agent.test")).disabled(state.job.is_some()).on_click(cx.listener(move|this,_,_,cx|{
                                    let result=this.prepare_manual_detected(&key,generation,kind,cx);this.report(result,cx);
                                })))
                        })));
                    }else{
                        let label=match found.shape{PickerPathShape::File=>"agent.catalog.path-custom-file",PickerPathShape::Directory=>"agent.catalog.path-not-recognized",PickerPathShape::Unavailable=>"agent.catalog.selected-path-invalid"};body=body.child(muted(i18n::text(label)));
                    }
                }else{body=body.child(chip("agent.catalog.scanning"));}
            }
            let mut argv=div().flex().flex_col().gap_1();
            for (index,arg) in self.form.args.iter().enumerate(){
                argv=argv.child(div().min_w_0().flex().items_center().gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(arg).with_size(gpui_component::Size::Medium)))
                    .child(picker_field_icon(("add-agent-unarg",index),"close","agent.remove",20.).on_click(cx.listener(move|this,_,_,cx|{
                        if index<this.form.args.len(){this.form.args.remove(index);this.form.observe(cx);}cx.notify();
                    }))));
            }
            let add_arg=picker_field_icon("add-agent-arg","add","agent.settings.add-arg",22.)
                .on_click(cx.listener(|this,_,window,cx|{
                    if this.form.args.len()<128{this.form.args.push(input(window,cx,1,""));this.form.observe(cx);}cx.notify();
                }));
            // The add action belongs beside its label, not in a full-width
            // ghost-button row. Existing argument fields stay aligned.
            body=body.child(div().min_w_0().flex().flex_col().gap_1()
                .child(div().flex().items_center().gap_2()
                    .child(div().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("agent.settings.argv")))
                    .child(add_arg))
                .children((!self.form.args.is_empty()).then_some(argv)));
        }else if let Some(kind)=state.picker_kind{
            let hit=state.entries.iter().find(|d|d.entry.kind==kind);
            let path_present=!self.form.program.read(cx).value().is_empty();
            let detected_path=state.picker_candidate.as_ref().is_some_and(|c|
                crate::path_display::visible_path(&c.program)==self.form.program.read(cx).value().as_str()
            );
            let recognized=selected.is_some_and(|o|o.candidates.iter().any(|c|c.kind==kind));
            let status=if path_present&&!detected_path{if recognized{"agent.catalog.found"}else if selected.is_some(){"agent.catalog.path-not-recognized"}else{"agent.catalog.scanning"}}else if state.scan.is_some(){"agent.catalog.scanning"}else if state.scan_error{"agent.catalog.scan-failed"}else{hit.map_or("agent.settings.not-tested",|d|status_key(&d.status))};
            let key=if path_present||hit.is_some_and(|d|d.candidate.is_some()){"agent.test"}else{"agent.catalog.install"};
            body=body.child(div().flex().gap_2().items_center().child(chip(status))
                .child(Button::new("add-agent-prepare").small().label(i18n::compact(key))
                    .disabled(state.job.is_some()||(path_present&&!detected_path&&!recognized)||(!path_present&&(state.scan.is_some()||state.scan_error||hit.is_none())))
                    .on_click(cx.listener(move|this,_,_,cx|{
                        let r=this.prepare_picker_selection(kind,cx);this.report(r,cx);
                    }))));
            if let Some((issue,independent))=hit.and_then(|d|d.managed_issue.map(|issue|(issue,d.candidate.is_some()))){
                // Diagnostic only; no automatic repair, modal, probe or
                // replacement of the current saved profile.
                let notice=match (issue,independent){
                    (ManagedInstallIssue::IntegrityFailure,true)=>"agent.catalog.managed-integrity-local",
                    (ManagedInstallIssue::IntegrityFailure,false)=>"agent.catalog.managed-integrity",
                    (ManagedInstallIssue::UnsupportedLaunch,true)=>"agent.catalog.managed-unsupported-local",
                    (ManagedInstallIssue::UnsupportedLaunch,false)=>"agent.catalog.managed-unsupported",
                };
                body=body.child(muted(i18n::text(notice)));
            }
            if let Some(candidate)=state.picker_candidate.as_ref().filter(|c|
                crate::path_display::visible_path(&c.program)==self.form.program.read(cx).value().as_str()
            ){
                if !candidate.args.is_empty(){
                    body=body.child(labelled("agent.settings.argv",
                        muted(review_lines(&candidate.args)).into_any_element()));
                }
            }
            if state.scan_error{body=body.child(Button::new("add-agent-rescan").small().ghost().label(i18n::compact("agent.catalog.retry"))
                .on_click(cx.listener(|this,_,_,cx|{this.catalog.scan();cx.notify();})));}

        }
        let valid=manual&&self.form.profile(cx).is_ok()&&selected.is_some_and(|o|o.shape!=PickerPathShape::Directory);
        let controls=div().flex().justify_end().items_center().flex_shrink_0().gap_2().py_2().px_4().border_t_1().border_color(rgb(ds::LINE))
            .child(Button::new("add-agent-cancel").small().label(i18n::compact("agent.cancel")).on_click(cx.listener(|this,_,window,cx|{
                this.request_add_owned_close(window,cx);
            })))
            .children(manual.then(||Button::new("add-agent-save").small().label(i18n::compact("agent.add-agent")).disabled(!valid)
                .on_click(cx.listener(|this,_,window,cx|{
                    if !this.add_profile_dialog||this.catalog.picker_kind.is_some()||!this.picker_path_key(cx).as_ref().and_then(|k|this.catalog.selected_path(k)).is_some_and(|o|o.shape!=PickerPathShape::Directory){return;}
                    let result=this.save_profile(cx);
                    let saved=result.is_ok();this.report(result,cx);if saved{this.request_add_owned_close(window,cx);}
                }))));
        #[cfg(all(windows,feature="native-webview-host"))]
        let controls=controls.children(self.native_add_surface.details_visible().then(||{
            let label=match i18n::locale(){i18n::Locale::ZhCn=>"返回配置",i18n::Locale::EnUs=>"Back to setup"};
            Button::new("add-agent-return-form").small().label(label).on_click(cx.listener(|this,_,_,cx|{
                this.native_add_surface.return_from_details();cx.notify();
            }))
        }));
        div().size_full().flex().flex_col().min_w_0().min_h_0().bg(rgb(ds::SURFACE)).child(body).child(controls)
    }
    pub(super) fn render_catalog_dialog(&self,cx:&mut Context<Self>)->Div{
        let Some(dialog)=&self.catalog.dialog else{return div()};
        let kind=dialog.kind();
        // Every consent click is bound to the exact rendered dialog. A UI
        // callback queued before dismiss/retry cannot approve a new plan.
        let generation=self.catalog.run_generation.0;
        let mut body=div().flex().flex_col().min_h_0().min_w_0().gap_3().p_3()
            .child(div().flex().items_center().gap_2().border_b_1().border_color(rgb(ds::LINE)).pb_3()
                .child(ds::icon("agent",ds::ACCENT,28.))
                .child(div().flex_1().min_w_0().text_size(px(20.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title(kind))));
        let mut controls=div().flex().items_center().justify_end().gap_2().pt_2();
        match dialog{
            Dialog::Waiting(_,key)=>{
                body=body.child(chip(key));
            }
            Dialog::Installing(_,progress)=>{
                body=body.child(i18n::text("agent.catalog.install-running")).child(progress.clone());
                controls=controls.child(ds::action("agent-catalog-stop","close",i18n::action("agent.cancel"),true)
                    .on_click(cx.listener(move|this,_,_,cx|{
                        if this.catalog.current_dialog(generation,kind)&&matches!(this.catalog.dialog,Some(Dialog::Installing(..))){
                            this.catalog.dismiss();cx.notify();
                        }
                    })));
            }
            Dialog::Candidate(_,review)=>{
                body=body.child(muted(i18n::text("agent.catalog.review-hint")))
                    .child(candidate_review(review,if self.floating{30}else{64}));
                controls=controls.child(ds::action("agent-catalog-probe","plug",i18n::action("agent.test"),true)
                    .bg(rgb(0xE3ECFC)).on_click(cx.listener(move|this,_,_,cx|{
                        if this.catalog.current_dialog(generation,kind){let r=this.catalog.start_probe();this.report(r,cx);}
                    })));
            }
            Dialog::Install(_,plan)=>{
                body=body.child(muted(i18n::text("agent.catalog.install-hint")))
                    .child(install_review(plan,if self.floating{30}else{64}));
                controls=controls.child(ds::action("agent-catalog-do-install","download",i18n::action("agent.catalog.install"),true)
                    .bg(rgb(0xE3ECFC)).on_click(cx.listener(move|this,_,_,cx|{
                        if this.catalog.current_dialog(generation,kind){let r=this.catalog.start_install();this.report(r,cx);}
                    })));
            }
            Dialog::Probed(_,probe)=>{
                let ready=matches!(probe.status,AgentStatus::Ready);
                body=body.child(chip(status_key(&probe.status))).child(catalog_notice(&probe.message));
                if let Some(version)=&probe.version{body=body.child(safe_notice(version));}
                if let Some(version)=probe.protocol_version{body=body.child(format!("ACP v{version}"));}
                if let Some(witness)=&probe.transport_witness{body=body.child(chip(if witness.capabilities().native_v1{"agent.transport.observed-native"}else{"agent.transport.observed-xml"}));}
                if ready{
                    if !self.add_profile_dialog&&self.settings_dirty(cx){body=body.child(div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("agent.catalog.replace-draft")));}
                    controls=controls.child(ds::action("agent-catalog-apply","check",i18n::action("agent.add-agent"),true)
                        .bg(rgb(0xE3ECFC)).on_click(cx.listener(move|this,_,window,cx|{
                            if this.add_profile_dialog&&this.catalog.current_dialog(generation,kind){
                                let r=this.apply_catalog_profile(window,cx).and_then(|_|this.save_profile(cx));
                                let saved=r.is_ok();this.report(r,cx);if saved{this.request_add_owned_close(window,cx);}
                            }
                        })));
                }else{
                    controls=controls.child(ds::action("agent-catalog-retry","refresh",i18n::action("agent.catalog.retry"),true)
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.catalog.current_dialog(generation,kind){let r=this.catalog.retry();this.report(r,cx);}
                        })));
                }
            }
            Dialog::Problem(_,key,details)=>{
                body=body.child(div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text(key)));
                if !details.is_empty(){body=body.child(safe_notice(details));}
                if *key!="agent.catalog.no-install"{
                    controls=controls.child(ds::action("agent-catalog-retry","refresh",i18n::action("agent.catalog.retry"),true)
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.catalog.current_dialog(generation,kind){let r=this.catalog.retry();this.report(r,cx);}
                        })));
                }
            }
        }
        if self.catalog.job.is_none(){
            controls=controls.child(ds::action("agent-catalog-dismiss","close",i18n::action("agent.cancel"),true)
                .on_click(cx.listener(move|this,_,_,cx|{
                    if this.catalog.current_dialog(generation,kind){this.catalog.dismiss();cx.notify();}
                })));
        }
        body=body.child(controls);
        div().size_full().min_w_0().min_h_0().flex().justify_center().items_center().bg(rgb(0xF6F7F9)).p_3()
            .child(div().w_full().max_w(px(650.)).h_full().max_h(px(660.)).min_h_0().min_w_0().id("agent-catalog-dialog")
                .overflow_y_scroll().border_1().border_color(rgb(ds::LINE)).rounded_lg().bg(rgb(ds::SURFACE)).shadow_sm().child(body))
    }
    fn apply_catalog_profile(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.config_open&&self.catalog.job.is_none(),"Catalog selection changed");
        let mut p=self.catalog.next_profile()?;
        // New preset is only a draft, never an edit of existing profile.
        // Use invokes no agent launch or literature access grant.
        p.research_access=ResearchAccess::Off;p.allow_library_scope=false;
        p.research_tools=Some(BTreeSet::new());p.cwd=None;
        let mut form=ProfileForm::new(window,cx);form.populate(&p,window,cx);
        form.edit=None;
        // The catalog's builtin ID is only a discovery/probe route. Every
        // explicitly declared profile has a fresh ID, even if the provider
        // was previously deleted; no old project binding can revive.
        form.draft_id=Some(AgentProfile::new_id());
        let generated=self.registry.next_profile_name(&p.name);
        form.name.update(cx,|s,cx|s.set_value(generated,window,cx));
        self.form=form;self.settings_page=SettingsPage::Connection;
        self.settings_notice=Some(i18n::text("agent.catalog.prefilled").into());
        self.catalog.dismiss();
        Ok(())
    }
    pub(super) fn render_agent_network(&self,cx:&mut Context<Self>)->Div{
        let state=&self.catalog.proxy;
        let mut body=div().flex().flex_col().gap_2().px_3().py_2().child(muted(i18n::text("agent.proxy.hint")));
        if state.loading(){body=body.child(chip("agent.catalog.scanning"));}
        if let Some(notice)=state.notice{body=body.child(muted(i18n::text(notice)));}
        if !state.loading()&&state.edit.is_none()&&state.notice==Some("agent.proxy.failed"){
            body=body.child(Button::new("agent-proxy-retry").small().label(i18n::compact("agent.catalog.retry"))
                .on_click(cx.listener(|this,_,_,cx|{this.catalog.proxy.load();cx.notify();})));
        }
        let Some(manager)=&state.manager else{return panel("agent.proxy.title","settings",body)};
        let mut targets=vec![
            (ProxyTarget::Default,i18n::text("agent.proxy.default").to_owned()),
            (ProxyTarget::Registry,i18n::text("agent.proxy.registry").to_owned()),
            (ProxyTarget::Download,i18n::text("agent.proxy.download").to_owned()),
            (ProxyTarget::AgentDefault,i18n::text("agent.proxy.agent-default").to_owned()),
        ];
        if let Some((id,_))=&self.form.edit{
            let name=self.registry.profiles.iter().find(|p|&p.id==id).map(|p|approval_visible(&p.name)).unwrap_or_default();
            targets.push((ProxyTarget::Agent(id.clone()),format!("{} · {}",i18n::text("agent.proxy.profile"),name)));
        }
        for (i,(target,label)) in targets.into_iter().enumerate(){
            let route=manager.route(&target);
            let explicit=manager.routes().contains_key(&target);
            let display=proxy_description(&route);
            let disabled=state.loading()||state.edit.is_some();
            body=body.child(div().flex().min_w_0().items_center().gap_2().border_t_1().border_color(rgb(ds::LINE)).py_2()
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child(label))
                    .child(muted(display)))
                .children((!explicit).then(||chip("agent.proxy.inherit")))
                .child(ds::action(("agent-proxy-edit",i),"settings",i18n::action("agent.proxy.edit"),false)
                    .when(disabled,|d|d.opacity(0.45)).on_click(cx.listener(move|this,_,window,cx|{
                        if !disabled{let r=this.open_proxy_edit(target.clone(),window,cx);this.report(r,cx);}
                    }))));
        }
        if let Some(edit)=&state.edit{
            let choices=[ProxyMode::Inherit,ProxyMode::Direct,ProxyMode::System,ProxyMode::Explicit];
            let loading=state.loading();
            let cancel_token=edit.token.clone();
            let save_token=edit.token.clone();
            let mut editor=div().flex().flex_col().min_w_0().gap_2().p_3().border_1().border_color(rgb(ds::LINE)).rounded_md()
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(edit.label.clone()))
                .child(div().flex().flex_wrap().gap_1().children(choices.into_iter().enumerate().map(|(i,mode)|{
                    let token=edit.token.clone();
                    ds::action(("agent-proxy-mode",i),if mode==edit.mode{"check"}else{"settings"},i18n::action(mode.key()),true)
                        .when(edit.mode==mode,|d|d.bg(rgb(0xE3ECFC)))
                        .when(loading,|d|d.opacity(0.45)).on_click(cx.listener(move|this,_,_,cx|{
                            if !this.catalog.proxy.loading(){
                                if let Some(edit)=this.catalog.proxy.edit.as_mut().filter(|e|same_review(&e.token,&token)){
                                    edit.mode=mode;cx.notify();
                                }
                            }
                        }))
                })));
            if edit.mode==ProxyMode::Explicit{
                editor=editor.child(muted(i18n::text("agent.proxy.endpoint")))
                    .child(Input::new(&edit.endpoint).disabled(loading))
                    .child(muted(i18n::text("agent.proxy.bypass")))
                    .child(Input::new(&edit.bypass).disabled(loading));
            }else if edit.mode==ProxyMode::System{
                editor=editor.child(muted(i18n::text("agent.proxy.system-hint")));
            }
            editor=editor.child(div().flex().justify_end().gap_2()
                .child(ds::action("agent-proxy-cancel","close",i18n::action("agent.cancel"),true).when(loading,|d|d.opacity(0.45)).on_click(cx.listener(move|this,_,_,cx|{
                    if !this.catalog.proxy.loading()&&this.catalog.proxy.edit.as_ref().is_some_and(|e|same_review(&e.token,&cancel_token)){
                        this.catalog.proxy.edit=None;cx.notify();
                    }
                })))
                .child(ds::action("agent-proxy-save","check",i18n::action("agent.save"),true).when(loading,|d|d.opacity(0.45)).on_click(cx.listener(move|this,_,_,cx|{
                    if this.catalog.proxy.edit.as_ref().is_some_and(|e|same_review(&e.token,&save_token)){
                        let r=this.save_proxy_edit(cx);this.report(r,cx);
                    }
                }))));
            body=body.child(editor);
        }
        panel("agent.proxy.title","settings",body)
    }
    fn open_proxy_edit(&mut self,target:ProxyTarget,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        // Preserve the exact target even if the profile selection or tab
        // changes before the edit is saved.
        let label=match &target{
            ProxyTarget::Default=>i18n::text("agent.proxy.default").to_owned(),
            ProxyTarget::Registry=>i18n::text("agent.proxy.registry").to_owned(),
            ProxyTarget::Download=>i18n::text("agent.proxy.download").to_owned(),
            ProxyTarget::AgentDefault=>i18n::text("agent.proxy.agent-default").to_owned(),
            ProxyTarget::Agent(id)=>{
                let name=self.registry.profiles.iter().find(|p|&p.id==id).map(|p|approval_visible(&p.name)).unwrap_or_else(||id.clone());
                format!("{} · {}",i18n::text("agent.proxy.profile"),name)
            }
            _=>i18n::text("agent.proxy.edit").to_owned(),
        };
        let state=&mut self.catalog.proxy;
        anyhow::ensure!(!state.loading()&&state.edit.is_none(),i18n::text("agent.catalog.busy"));
        let manager=state.manager.as_ref().context("Proxy settings unavailable")?;
        let exact=manager.routes().get(&target);
        let (mode,endpoint,bypass)=match exact{
            None=>(ProxyMode::Inherit,String::new(),String::new()),
            Some(ProxyRoute::Direct)=>(ProxyMode::Direct,String::new(),String::new()),
            Some(ProxyRoute::System)=>(ProxyMode::System,String::new(),String::new()),
            Some(ProxyRoute::Explicit{endpoint,bypass})=>(ProxyMode::Explicit,endpoint.clone(),bypass.join(", ")),
        };
        state.notice=None;
        state.edit=Some(ProxyEdit{token:Arc::new(()),target,label,mode,endpoint:input_hint(window,cx,1,&endpoint,"http://127.0.0.1:7890"),
            bypass:input_hint(window,cx,1,&bypass,"localhost, example.org"),manager:manager.clone()});
        Ok(())
    }
    fn save_proxy_edit(&mut self,cx:&Context<Self>)->Result<()>{
        let state=&mut self.catalog.proxy;
        anyhow::ensure!(!state.loading(),i18n::text("agent.catalog.busy"));
        let edit=state.edit.as_ref().context("Proxy edit closed")?;
        if let ProxyTarget::Agent(id)=&edit.target{
            anyhow::ensure!(self.registry.profiles.iter().any(|p|&p.id==id),i18n::text("agent.settings.stale"));
        }
        let endpoint=edit.endpoint.read(cx).value().trim().to_owned();
        let bypass=edit.bypass.read(cx).value().split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_owned).collect();
        let route=match edit.mode{
            ProxyMode::Inherit=>None,
            ProxyMode::Direct=>Some(ProxyRoute::Direct),
            ProxyMode::System=>Some(ProxyRoute::System),
            ProxyMode::Explicit=>Some(ProxyRoute::Explicit{endpoint,bypass}),
        };
        let mut manager=edit.manager.clone();let target=edit.target.clone();
        state.pending=Some(background(&mut state.generation,"agent-proxy-save",move||{
            let outcome=(||->Result<ProxyManager>{
                if let Some(route)=route{manager.set_route(target,route)?;}else{let _=manager.clear_route(&target);}
                manager.save_device()?;Ok(manager)
            })();
            (true,outcome)
        })?);
        state.notice=None;Ok(())
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum ProxyMode{Inherit,Direct,System,Explicit}
impl ProxyMode{
    fn key(self)->&'static str{match self{Self::Inherit=>"agent.proxy.inherit",Self::Direct=>"agent.proxy.direct",Self::System=>"agent.proxy.system",Self::Explicit=>"agent.proxy.explicit"}}
}
fn proxy_description(route:&ProxyRoute)->String{
    match route{
        ProxyRoute::Direct=>i18n::text("agent.proxy.direct").into(),
        ProxyRoute::System=>i18n::text("agent.proxy.system").into(),
        ProxyRoute::Explicit{endpoint,..}=>format!("{} · {}",i18n::text("agent.proxy.explicit"),safe_notice(endpoint)),
    }
}
struct ProxyEdit{token:ReviewToken,target:ProxyTarget,label:String,mode:ProxyMode,endpoint:Entity<InputState>,bypass:Entity<InputState>,manager:ProxyManager}
#[derive(Default)]
struct ProxyUi{
    manager:Option<ProxyManager>,
    edit:Option<ProxyEdit>,
    generation:Generation,
    pending:Option<Pending<(bool,Result<ProxyManager>)>>,
    notice:Option<&'static str>,
}
impl ProxyUi{
    fn loading(&self)->bool{self.pending.is_some()}
    fn load(&mut self){
        if self.loading()||self.edit.is_some(){return;}
        self.pending=background(&mut self.generation,"agent-proxy-load",||(false,ProxyManager::load_device()))
            .map_err(|_|self.notice=Some("agent.proxy.failed")).ok();
    }
    fn poll(&mut self)->bool{
        let Some(pending)=&self.pending else{return false};
        match pending.rx.try_recv(){
            Ok((generation,(save,result)))=>{
                if self.generation.current(generation)&&generation==pending.id{
                    match result{
                        Ok(manager)=>{self.manager=Some(manager);self.notice=if save{Some("agent.proxy.saved")}else{None};if save{self.edit=None;}},
                        // Fixed generic error; never echo proxy credentials or
                        // environment values supplied in malformed input.
                        Err(_)=>{self.notice=Some(if save{"agent.proxy.save-failed"}else{"agent.proxy.failed"});if !save{self.manager=None;}},
                    }
                }
                self.pending=None;true
            }
            Err(mpsc::TryRecvError::Disconnected)=>{self.pending=None;self.notice=Some("agent.proxy.failed");true}
            Err(mpsc::TryRecvError::Empty)=>false,
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn catalog_reasons_translate_only_exact_known_diagnostics(){
        assert_eq!(catalog_reason_key("No local ACP agent found."),Some("agent.catalog.reason-missing"));
        assert_eq!(catalog_reason_key("Codex CLI found; a maintained codex-acp adapter is still required."),Some("agent.catalog.reason-codex"));
        assert_eq!(catalog_reason_key("No local ACP agent found. additional provider output"),None);
        assert_eq!(review_lines(&["".into(),"\"\"".into(),"a\nb".into()]),"1 [0]: \n2 [2]: \"\"\n3 [3]: a\\u{000A}b");
    }
    #[test]
    fn generation_rejects_old_worker_results(){
        let mut generation=Generation::default();
        let first=generation.next().unwrap();let second=generation.next().unwrap();
        assert!(!generation.current(first));assert!(generation.current(second));
    }
    #[cfg(unix)]
    #[test]
    fn matching_install_accepts_canonical_alias_but_not_different_program_or_arguments(){
        let dir=tempfile::tempdir().unwrap();
        let program=dir.path().join("node");std::fs::write(&program,b"binary").unwrap();
        let entry=dir.path().join("entry");std::fs::write(&entry,b"script").unwrap();
        let other_program=dir.path().join("other");std::fs::write(&other_program,b"binary").unwrap();
        let alias=dir.path().join("alias");std::os::unix::fs::symlink(&program,&alias).unwrap();
        let entry_alias=dir.path().join("entry-alias");std::os::unix::fs::symlink(&entry,&entry_alias).unwrap();
        let a=vec![entry.to_string_lossy().into_owned(),"--acp".into()];
        let b=vec![entry_alias.to_string_lossy().into_owned(),"--acp".into()];
        assert!(same_install(&program,&a,&alias,&b));
        assert!(!same_install(&program,&a,&other_program,&b));
        assert!(!same_install(&program,&a,&alias,&[]));
    }
    #[test]
    fn selected_path_failure_keeps_exact_retry_and_never_offers_fallback() {
        let mut catalog=CatalogUi::default();
        let selected=std::env::current_dir().unwrap().join("explicit-agent-selection");
        catalog.retry_target=Some(SelectionTarget::Selected(selected.clone()));
        let token=catalog.run_generation.next().unwrap();
        let (tx,rx)=mpsc::channel();
        catalog.job=Some(Job::Ordinary(Pending{id:token,rx}));
        catalog.dialog=Some(Dialog::Waiting(AgentKind::Antigravity,"agent.catalog.prepare"));
        tx.send((token,WorkerResult::SelectedCandidate(Err(anyhow::anyhow!("selected path unavailable"))))).unwrap();
        assert!(catalog.poll());
        assert!(matches!(catalog.dialog,Some(Dialog::Problem(AgentKind::Antigravity,"agent.catalog.selected-path-invalid",_))));
        assert!(matches!(&catalog.retry_target,Some(SelectionTarget::Selected(path)) if path==&selected));
        catalog.dismiss();
        assert!(catalog.retry_target.is_none()&&catalog.dialog.is_none());
        assert!(catalog.select_target(AgentKind::Antigravity,SelectionTarget::Selected(PathBuf::from("relative"))).is_err());
        assert!(catalog.job.is_none()&&catalog.dialog.is_none());
    }
    #[test]
    fn duplicate_catalog_selection_cannot_replace_confirmed_dialog(){
        let mut catalog=CatalogUi::default();
        catalog.dialog=Some(Dialog::Problem(AgentKind::Gemini,"agent.catalog.no-install",String::new()));
        assert!(catalog.select(AgentKind::Codex).is_err());
        assert_eq!(catalog.dialog.as_ref().unwrap().kind(),AgentKind::Gemini);
        let generation=catalog.run_generation.0;
        assert!(catalog.current_dialog(generation,AgentKind::Gemini));
        assert!(!catalog.current_dialog(generation,AgentKind::Codex));
        catalog.dismiss();assert!(catalog.dialog.is_none());
        catalog.dialog=Some(Dialog::Problem(AgentKind::Gemini,"agent.catalog.no-install",String::new()));
        assert!(!catalog.current_dialog(generation,AgentKind::Gemini));
    }
    #[test]
    fn installation_cancel_keeps_job_reserved_until_result(){
        let mut catalog=CatalogUi::default();
        let token=catalog.run_generation.next().unwrap();
        let (tx,rx)=mpsc::channel();let (_progress_tx,progress)=mpsc::channel();
        let cancel=Arc::new(AtomicBool::new(false));
        catalog.job=Some(Job::Install(InstallJob{pending:Pending{id:token,rx},cancel:cancel.clone(),progress}));
        catalog.dialog=Some(Dialog::Installing(AgentKind::Gemini,String::new()));
        assert!(!catalog.prepare_close());assert!(cancel.load(Ordering::Acquire));assert!(catalog.job.is_some());
        assert!(!catalog.prepare_close());
        assert!(catalog.start_install().is_err());assert!(catalog.select(AgentKind::Codex).is_err());
        tx.send((token,WorkerResult::Installed(Err(anyhow::anyhow!("cancelled"))))).unwrap();
        assert!(catalog.poll());assert!(catalog.job.is_none());
        assert!(matches!(catalog.dialog,Some(Dialog::Problem(..))));assert!(catalog.prepare_close());
    }
    #[test]
    fn close_waits_for_exact_candidate_probe_or_review_worker(){
        let mut catalog=CatalogUi::default();
        let token=catalog.run_generation.next().unwrap();
        let (tx,rx)=mpsc::channel();
        catalog.job=Some(Job::Ordinary(Pending{id:token,rx}));
        catalog.dialog=Some(Dialog::Waiting(AgentKind::Gemini,"agent.catalog.probing"));
        assert!(!catalog.prepare_close());assert!(catalog.job.is_some());
        assert!(catalog.current_dialog(token,AgentKind::Gemini));
        tx.send((token,WorkerResult::Probe(Err(anyhow::anyhow!("probe failed"))))).unwrap();
        assert!(catalog.poll());assert!(catalog.job.is_none());assert!(catalog.prepare_close());
    }
    #[test]
    fn stale_scan_cannot_overwrite_installed_candidate_snapshot(){
        let mut catalog=CatalogUi::default();
        let scan_id=catalog.scan_generation.next().unwrap();
        let (scan_tx,scan_rx)=mpsc::channel();
        catalog.scan=Some(Pending{id:scan_id,rx:scan_rx});
        let run_id=catalog.run_generation.next().unwrap();
        let (tx,rx)=mpsc::channel();let (_progress_tx,progress)=mpsc::channel();
        catalog.job=Some(Job::Install(InstallJob{pending:Pending{id:run_id,rx},cancel:Arc::new(AtomicBool::new(false)),progress}));
        catalog.dialog=Some(Dialog::Installing(AgentKind::Gemini,String::new()));
        tx.send((run_id,WorkerResult::Installed(Ok((vec![],None))))).unwrap();
        catalog.poll();assert!(catalog.scan.is_none());assert!(!catalog.scan_generation.current(scan_id));
        assert!(scan_tx.send((scan_id,Ok(vec![]))).is_err());
    }
}

#[cfg(test)]
mod picker_path_identification_tests{
    use super::*;
    #[test]
    fn selected_metadata_old_generation_cannot_open_dialog_or_replace_new_path(){
        let dir=tempfile::tempdir().unwrap();let old=PickerPathKey{path:dir.path().join("old"),kind:Some(AgentKind::Antigravity)};
        let new=PickerPathKey{path:dir.path().join("new"),kind:None};let mut ui=CatalogUi::default();
        ui.queue_picker_path(Some(old.clone()));let generation=ui.path_generation.0;let(tx,rx)=mpsc::channel();
        ui.path_queue=None;ui.path_pending=Some(PickerPathPending{key:old.clone(),generation,rx});
        ui.queue_picker_path(Some(new.clone()));let current=ui.path_generation.0;assert_ne!(generation,current);
        tx.send(PickerPathObservation{key:old.clone(),generation,shape:PickerPathShape::Directory,candidates:vec![]}).unwrap();
        ui.path_queue.as_mut().unwrap().due=std::time::Instant::now()+Duration::from_secs(10);
        assert!(ui.poll_picker_path());assert!(ui.selected_path(&old).is_none()&&ui.selected_path(&new).is_none()&&ui.job.is_none()&&ui.dialog.is_none());
        let(tx,rx)=mpsc::channel();ui.path_queue=None;ui.path_pending=Some(PickerPathPending{key:new.clone(),generation:current,rx});
        tx.send(PickerPathObservation{key:new.clone(),generation:current,shape:PickerPathShape::File,candidates:vec![]}).unwrap();
        assert!(ui.poll_picker_path());assert_eq!(ui.selected_path(&new).unwrap().shape,PickerPathShape::File);assert!(ui.dialog.is_none()&&ui.job.is_none());
        ui.clear_picker_path();assert!(ui.selected_path(&new).is_none());
    }
    #[test]
    fn selected_unknown_file_or_directory_are_metadata_only(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();let file=root.join("unrecognized-custom-application.txt");std::fs::write(&file,b"not an executable").unwrap();
        let path=inspect_picker_path(PickerPathKey{path:file,kind:None},1);assert_eq!(path.shape,PickerPathShape::File);assert!(path.candidates.is_empty());
        let folder=inspect_picker_path(PickerPathKey{path:root,kind:None},2);assert_eq!(folder.shape,PickerPathShape::Directory);assert!(folder.candidates.is_empty());
        assert!(!picker_local_path(Path::new("relative/unknown")));
        #[cfg(windows)]assert!(!picker_local_path(Path::new(r"\\host\share\unknown.exe")));
    }
}

#[path="native_add_agent_draft.rs"]
pub(super) mod native_add_agent_draft;
