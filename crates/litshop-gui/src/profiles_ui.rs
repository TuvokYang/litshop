//! Owner-controlled library location. Every window owns one independent
//! Core writer, device identity, sync credentials, plugins and tool grants.
//! Copy-migration and merge are reviewed snapshot operations, not SQLite moves.
use super::*;
use crate::design_system as ds;
use litshop_core::{
    LibraryLocationConfig as Config, LibraryLocationProfile as Profile,
    MAX_LIBRARY_LOCATIONS as MAX_PROFILES, library_location_config_path as profile_path,
    read_library_location_config_at as read_config_at,
};
use litshop_core::{
    LibraryRestoreReport, LibraryTransferApplied, LibraryTransferMode as Mode,
    LibraryTransferReview,
};
/// Compact chooser; existing libraries get a separate merge review.
pub(super) const LOCATION_CHOOSER_HEIGHT: f32 = 166.;
pub(super) const LOCATION_REVIEW_HEIGHT: f32 = 440.;
pub struct Profiles {
    pub show: bool,
    owner: gpui::AnyWindowHandle,
    config: Config,
    error: Option<String>,
    target: Entity<InputState>,
    target_picked: Option<PickedLibraryPath>,
    _target_subscription: gpui::Subscription,
    active: bool,
    review: Option<LibraryTransferReview>,
    #[cfg(all(windows,feature="native-webview-host"))]
    native_transfer:Option<PendingNativeTransfer>,
    last_report: Option<LibraryRestoreReport>,
    notice: Option<String>,
    // A successful handoff supersedes this source window. Preserve research
    // and external-session UI if needed, but never let it reopen or mutate
    // the old library after the selected location became authoritative.
    superseded: Option<PathBuf>,
}
#[cfg(all(windows,feature="native-webview-host"))]
struct PendingNativeTransfer{review:LibraryTransferReview,epoch:Arc<()>,root:PathBuf,deadline:Instant}
/// A native picker supplies the exact selected path, independently of its
/// human-facing spelling. In particular, do not derive a Windows verbatim
/// path's authority from the displayed DOS or UNC text.
struct PickedLibraryPath {
    shown: String,
    exact: PathBuf,
}
impl PickedLibraryPath {
    fn new(exact: PathBuf) -> Result<Self> {
        let shown=crate::path_display::visible_text(exact.to_str().context("Target location cannot be represented as text")?);
        Ok(Self{shown,exact})
    }
    fn resolve(picked:Option<&Self>, input:&str)->PathBuf{
        picked.filter(|p|p.shown==input).map(|p|p.exact.clone()).unwrap_or_else(||PathBuf::from(input))
    }
    fn changed(picked:&mut Option<Self>,input:&str){
        // Once manually edited, even retyping the old visible spelling is
        // an explicit path rather than resurrection of the prior picker.
        if picked.as_ref().is_some_and(|p|p.shown!=input){*picked=None;}
    }
}
fn ordinary(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
fn localized_location_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<litshop_core::NestedLibraryTarget>().is_some() {
        anyhow::anyhow!("{}", crate::i18n::text("library.transfer.nested-target"))
    } else {
        error
    }
}
fn read_config() -> Result<Config> {
    litshop_core::read_library_location_config()
}
fn persist_preferred(root: &Path) -> Result<Config> {
    let path = profile_path()?.context("Local configuration directory unavailable")?;
    // Read the canonical file or recognized old environment-specific file
    // before saving; retain remembered profiles from the old format.
    let config = read_config()?;
    persist_preferred_with_config(&path, root, config)
}
#[cfg(test)]
fn persist_preferred_at(path: &Path, root: &Path) -> Result<Config> {
    persist_preferred_with_config(path, root, read_config_at(path)?)
}
fn persist_preferred_with_config(path: &Path, root: &Path, mut cfg: Config) -> Result<Config> {
    let root = litshop_core::validate_existing_library_root(root)?;
    if cfg.profiles.len() < MAX_PROFILES && !cfg.profiles.iter().any(|p| p.root == root) {
        let label = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !label.is_empty() && label.len() <= 1024 {
            cfg.profiles.push(Profile {
                label,
                root: root.clone(),
            });
        }
    }
    cfg.preferred = Some(root);
    let dir = path.parent().context("Missing configuration directory")?;
    std::fs::create_dir_all(dir)?;
    let md = std::fs::symlink_metadata(dir)?;
    anyhow::ensure!(
        ordinary(&md) && md.is_dir(),
        "Unsafe configuration directory"
    );
    let rows = cfg
        .profiles
        .iter()
        .map(|p| serde_json::json!({"label":p.label,"root":p.root}))
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec_pretty(
        &serde_json::json!({"version":2,"profiles":rows,"preferred":cfg.preferred}),
    )?;
    anyhow::ensure!(
        bytes.len() <= 1024 * 1024,
        "Configuration exceeds byte budget"
    );
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()?;
    }
    let saved = read_config_at(path)?;
    anyhow::ensure!(
        saved.preferred == cfg.preferred,
        "Saved library location differs from the selected destination"
    );
    Ok(saved)
}
/// Explicit invocation overrides are useful for isolated libraries, but a
/// preference cannot take effect on the next launch if the same environment
/// still redirects it elsewhere. Reject before touching either library.
fn check_environment_override(override_path: Option<PathBuf>, target: &Path) -> Result<()> {
    if let Some(path) = override_path {
        let actual = path.canonicalize().ok();
        let selected = target.canonicalize().ok();
        anyhow::ensure!(
            path == target || (actual.is_some() && actual == selected),
            "{}",
            crate::i18n::text("library.transfer.env-override")
        );
    }
    Ok(())
}
impl Profiles {
    pub(super) fn superseded_target(&self) -> Option<&Path> {
        self.superseded.as_deref()
    }
    pub(super) fn require_current(&self) -> Result<()> {
        if let Some(path) = self.superseded_target() {
            anyhow::bail!("{}", crate::i18n::format_text("library.transfer.superseded", &[("path", crate::path_display::visible_path(path))]));
        }
        Ok(())
    }
    pub(super) fn has_transfer_review(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn transfer_active(&self) -> bool {
        #[cfg(all(windows,feature="native-webview-host"))]
        if self.native_transfer.is_some(){return true;}
        self.active
    }
    pub(super) fn finish_transfer_job(&mut self) {
        self.active = false;
    }
    pub(super) fn cancel_transfer_review(&mut self) {
        if let Some(review) = self.review.take() {
            // A large private snapshot may take time to remove. Never clean
            // it synchronously in the dialog's native click/close callback.
            std::thread::spawn(move || drop(review));
        }
    }
    fn subscribe_target(
        input: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) -> gpui::Subscription {
        cx.subscribe_in(
            input,
            window,
            |this, _, event: &gpui_component::input::InputEvent, window, cx| {
                if matches!(event,gpui_component::input::InputEvent::Change){
                    let input=this.profiles.target.read(cx).value().to_string();
                    PickedLibraryPath::changed(&mut this.profiles.target_picked,&input);
                }
                if matches!(event, gpui_component::input::InputEvent::PressEnter { .. })
                    && this.profiles.show
                    && !this.profiles.active
                    && this.profiles.review.is_none()
                {
                    this.submit_library_location(window, cx);
                }
            },
        )
    }
    pub(super) fn rebind_inputs(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        // Other independently opened library windows can save the shared
        // startup preference. Refresh it when this owner dialog is opened.
        match read_config() {
            Ok(config) => {
                self.config = config;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
            }
        }
        crate::operation_dialog::rebind_input(
            &mut self.target,
            window,
            cx,
            crate::i18n::text("library.transfer.path"),
            false,
        );
        if self.review.is_none() {
            self.target_picked=None;
            self.target.update(cx, |state, cx| state.set_value(String::new(), window, cx));
            self.last_report = None;
            self.notice = None;
        }
        self._target_subscription = Self::subscribe_target(&self.target, window, cx);
    }
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let (config, error) = match read_config() {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("{e:#}"))),
        };
        let target = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::text("library.transfer.path"))
        });
        let target_subscription = Self::subscribe_target(&target, window, cx);
        Self {
            show: false,
            owner: window.window_handle(),
            config,
            error,
            target,
            target_picked:None,
            _target_subscription: target_subscription,
            active: false,
            review: None,
            #[cfg(all(windows,feature="native-webview-host"))]
            native_transfer:None,
            last_report: None,
            notice: None,
            superseded: None,
        }
    }
}

impl Drop for Profiles {
    fn drop(&mut self) {
        #[cfg(all(windows,feature="native-webview-host"))]
        if let Some(pending)=self.native_transfer.take(){std::thread::spawn(move||drop(pending.review));}
        self.cancel_transfer_review();
    }
}

pub fn open_library_window(root: PathBuf, startup: Option<PathBuf>, cx: &mut App) -> Result<()> {
    open_library_window_with(root, startup, None, cx)
}
fn open_library_window_with(
    root: PathBuf,
    startup: Option<PathBuf>,
    prepared: Option<Library>,
    cx: &mut App,
) -> Result<()> {
    let label = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    #[cfg(all(windows,feature="native-webview-host"))]
    let titlebar={let mut t=crate::window_chrome::titlebar(format!("litshop · {label}"));t.appears_transparent=false;t};
    #[cfg(not(all(windows,feature="native-webview-host")))]
    let titlebar=crate::window_chrome::titlebar(format!("litshop · {label}"));
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(1060.), px(650.))),
            titlebar: Some(titlebar),
            app_id: Some("org.litshop.desktop".into()),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| Workbench::new(root, startup, prepared, window, cx));
            let weak=view.downgrade();
            window.on_window_should_close(cx,move|window,cx|{
                if !weak.update(cx,|view,cx|view.editable_text_window_may_close(cx)).unwrap_or(true){return false;}
                let agent=weak.upgrade().and_then(|view|view.read(cx).embedded_agent.clone());
                if !agent.is_none_or(|agent|agent.update(cx,|agent,cx|agent.may_close_filed_window(window,cx))){return false;}
                #[cfg(all(windows,feature="native-webview-host"))]
                if !weak.update(cx,|view,_|view.native_webview_owner.close_may_proceed()).unwrap_or(true){return false;}
                true
            });
            cx.new(|cx| crate::native_theme::root(view, window, cx))
        },
    )?;
    cx.activate(true);
    Ok(())
}

/// Recovery is only entered when default resolution failed. Never manufacture
/// a replacement Documents library. The user may explicitly select a verified
/// existing library, and either repair the stored preference or open it once
/// (for example, when a corrupt configuration must be preserved).
struct StartupLibraryRecovery {
    original_error: String,
    error: Option<String>,
    input: Entity<InputState>,
    picked: Option<PickedLibraryPath>,
    startup: Option<PathBuf>,
    busy: bool,
}
impl StartupLibraryRecovery {
    fn open_selected(&mut self, persist: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || crate::file_picker::active(window) {
            return;
        }
        let input = self.input.read(cx).value().to_string();
        let path=PickedLibraryPath::resolve(self.picked.as_ref(),&input);
        if !path.is_absolute() {
            self.error = Some(crate::i18n::text("library.recovery.absolute").into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let task = cx.background_executor().spawn(async move {
            let root = litshop_core::validate_existing_library_root(&path).map_err(localized_location_error)?;
            Library::open_metadata_ready(&root)
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = weak.update(app, |this, cx| {
                    this.busy = false;
                    let result = result.and_then(|lib| {
                        let root = lib.root().to_owned();
                        if persist {
                            persist_preferred(&root)?;
                        }
                        open_library_window_with(root, this.startup.clone(), Some(lib), cx)
                    });
                    match result {
                        Ok(()) => window.remove_window(),
                        Err(error) => {this.error = Some(format!("{error:#}")); cx.notify();}
                    }
                });
            });
        }).detach();
        cx.notify();
    }
}
impl gpui::Render for StartupLibraryRecovery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picking = crate::file_picker::active(window);
        div().size_full().bg(rgb(BG)).text_color(rgb(INK)).flex().flex_col().p_4().gap_3()
            .child(heading(crate::i18n::text("library.recovery.title")))
            .child(div().id("library-recovery-original-error").max_h(px(86.)).overflow_y_scroll()
                .text_sm().text_color(rgb(0xB42318)).child(self.original_error.clone()))
            .child(muted(crate::i18n::text("library.recovery.hint")))
            .child(div().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.input).disabled(self.busy || picking)))
                .children((!self.busy && !picking).then(|| ds::action("library-recovery-browse","folder",crate::i18n::action("library.transfer.browse"),false)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let request = crate::file_picker::Request::folder().title(crate::i18n::text("library.recovery.title"));
                        if let Err(error) = crate::file_picker::request(request, window, cx, |this, result, window, cx| {
                            match result {
                                Ok(Some(paths)) if paths.len()==1 => {
                                    match PickedLibraryPath::new(paths[0].clone()) {
                                        Ok(picked) => {
                                            let shown=picked.shown.clone();
                                            this.picked=Some(picked);
                                            this.input.update(cx, |input,cx| input.set_value(shown,window,cx));
                                            this.error=None;
                                        }
                                        Err(_) => this.error=Some(crate::i18n::text("library.recovery.absolute").into()),
                                    }
                                }
                                Ok(_) => {}
                                Err(error) => this.error=Some(format!("{error:#}")),
                            }
                            cx.notify();
                        }) {this.error=Some(format!("{error:#}")); cx.notify();}
                    })))))
            .children(self.error.as_ref().map(|error|div().id("library-recovery-error").max_h(px(100.)).overflow_y_scroll()
                .text_sm().text_color(rgb(0xB42318)).child(error.clone())))
            .children(self.busy.then(||muted(crate::i18n::text("status.open-library"))))
            .children((!self.busy && !picking).then(||div().flex().gap_2()
                .child(button("library-recovery-save",crate::i18n::action("library.recovery.save"))
                    .on_click(cx.listener(|this,_,window,cx|this.open_selected(true,window,cx))))
                .child(button("library-recovery-once",crate::i18n::action("library.recovery.once"))
                    .on_click(cx.listener(|this,_,window,cx|this.open_selected(false,window,cx))))))
    }
}
pub(super) fn open_library_recovery_window(error: String, startup: Option<PathBuf>, cx: &mut App) -> Result<()> {
    let bounds=Bounds::centered(None,size(px(720.),px(410.)),cx);
    cx.open_window(WindowOptions{
        window_bounds:Some(WindowBounds::Windowed(bounds)),
        window_min_size:Some(size(px(540.),px(350.))),
        titlebar:Some(TitlebarOptions {title:Some(crate::i18n::text("library.recovery.title").into()),appears_transparent:false,traffic_light_position:None}),
        app_id:Some("org.litshop.desktop".into()),
        ..Default::default()
    },move|window,cx|{
        let view=cx.new(|cx|{
            let input=cx.new(|cx|InputState::new(window,cx).placeholder(crate::i18n::text("library.transfer.path")));
            cx.subscribe(&input,|this:&mut StartupLibraryRecovery,_,event,cx|{
                if matches!(event,gpui_component::input::InputEvent::Change){
                    let input=this.input.read(cx).value().to_string();
                    PickedLibraryPath::changed(&mut this.picked,&input);
                }
            }).detach();
            StartupLibraryRecovery{original_error:error,error:None,input,picked:None,startup,busy:false}
        });
        cx.new(|cx|crate::native_theme::root(view,window,cx))
    })?;
    cx.activate(true);
    Ok(())
}

fn report_panel(report: &LibraryRestoreReport) -> Div {
    let s = crate::i18n::format_text(
        "library.transfer.counts",
        &[
            ("added", report.installed_or_advanced.len().to_string()),
            ("same", report.unchanged.len().to_string()),
            ("only", report.local_only.len().to_string()),
            ("conflicts", report.conflicts.len().to_string()),
        ],
    );
    let mut panel = div().flex().flex_col().gap_1().child(muted(s));
    if let Some(e) = report.organization_conflict.as_ref() {
        panel = panel.child(div().text_color(rgb(0xB42318)).text_sm().child(
            crate::i18n::format_text("library.transfer.org-conflict", &[("error", e.clone())]),
        ));
    }
    if !report.conflicts.is_empty() {
        panel = panel.child(
            div()
                .id("library-transfer-conflicts-scroll")
                .max_h(px(170.))
                .overflow_y_scroll()
                .children(report.conflicts.iter().map(|(id, error)| {
                    div()
                        .text_sm()
                        .text_color(rgb(0xB42318))
                        .child(format!("{id} · {error}"))
                })),
        );
    }
    panel
}

impl Workbench {
    fn choose_library_transfer_path(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.job.is_none() && self.profiles.review.is_none(),
            "Finish the current library operation"
        );
        self.pick_path(
            crate::file_picker::Request::folder().title(crate::i18n::text("library.transfer.path")),
            window,
            cx,
            |this, path, window, cx| {
                anyhow::ensure!(
                    this.job.is_none() && this.profiles.review.is_none(),
                    "Library operation changed"
                );
                // Browsing stages a path only. Applying is the sole action
                // that authorizes a transfer or saves the default.
                anyhow::ensure!(this.profiles.show && !this.desktop.close_operation_for_review,
                    "Library location dialog closed");
                let picked=PickedLibraryPath::new(path)?;
                let shown=picked.shown.clone();
                this.profiles.target_picked=Some(picked);
                this.profiles.target.update(cx, |state, cx| state.set_value(shown, window, cx));
                Ok(())
            },
        )
    }
    fn submit_library_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.profiles.show || self.desktop.close_operation_for_review { return; }
        if let Err(error) = self.begin_library_transfer(window, cx) {
            self.report(Err(error), "");
        }
        // Close the configuration window, even for rejected input. Errors
        // and ongoing transfers belong to the owner's normal feedback.
        self.desktop.close_operation_for_review = true;
        self.profiles.show = false;
        cx.notify();
    }
    fn begin_library_transfer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let input=self.profiles.target.read(cx).value().to_string();
        let entered=PickedLibraryPath::resolve(self.profiles.target_picked.as_ref(),&input);
        self.begin_library_transfer_to(entered, window, cx)
    }
    fn begin_library_transfer_to(
        &mut self,
        entered: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        // Ordinary text drafts are retained across normal navigation, but
        // replacing the library owner can destroy its window directly.
        self.require_clean_editable_text_for_relocation(cx)?;
        anyhow::ensure!(
            self.guard_switch(cx),
            "Save or discard current drafts before changing libraries"
        );
        anyhow::ensure!(
            self.profiles.review.is_none(),
            "Cancel the previous library review first"
        );
        self.profiles.require_current()?;
        anyhow::ensure!(
            self.external_active.is_empty(),
            "{}",
            crate::i18n::text("library.transfer.external-active")
        );
        let path = litshop_core::normalize_library_location(&entered)?;
        check_environment_override(std::env::var_os("LIT_LIBRARY").map(PathBuf::from), &path)?;
        let text = crate::path_display::visible_text(path
            .to_str()
            .context("Target location cannot be represented as text")?);
        self.profiles
            .target
            .update(cx, |state, cx| state.set_value(text, window, cx));
        // A user who started via an explicit path may choose that same
        // directory to make it the default. No snapshot or merge is needed.
        if path.canonicalize().ok().as_deref() == Some(self.lib()?.root()) {
            let config = persist_preferred(self.lib()?.root())?;
            self.profiles.config = config;
            self.profiles.error = None;
            let text = crate::i18n::format_text(
                "library.transfer.default-saved",
                &[("path", crate::path_display::visible_path(self.lib()?.root()))],
            );
            self.profiles.notice = Some(text.clone());
            self.report(Ok(()), text);
            return Ok(());
        }
        self.profiles.last_report = None;
        self.profiles.notice = None;
        self.start_job(
            crate::i18n::text("library.transfer.preparing"),
            false,
            move |source, _| {
                let review = LibraryTransferReview::prepare_location(source, &path).map_err(localized_location_error)?;
                if review.mode() == Mode::Migrate {
                    // Choosing the absolute empty/new location already authorizes
                    // the verified copy. Only an existing library needs merge review.
                    let result = review.apply(source, true).map_err(localized_location_error)?;
                    Ok(jobs::Outcome {
                        library_transfer_applied: Some(result),
                        skip_refresh: true,
                        ..Default::default()
                    })
                } else {
                    Ok(jobs::Outcome {
                        library_transfer_review: Some(review),
                        skip_refresh: true,
                        message: crate::i18n::text("library.transfer.review").into(),
                        ..Default::default()
                    })
                }
            },
            cx,
        )?;
        self.profiles.active = true;
        self.freeze_editable_text_for_relocation(cx);
        Ok(())
    }
    pub(super) fn receive_library_transfer_review(&mut self, review: LibraryTransferReview) {
        // A review completed after the dialog was closed is not implicitly
        // approved. It remains inert and requires an explicit second click.
        self.profiles.review = Some(review);
        // The chooser is already closing or closed. Queue a *new* modal,
        // rather than re-expanding the closed chooser.
        self.desktop.pending_operation = Some(crate::operation_dialog::OperationKind::Profiles);
    }
    fn apply_library_transfer(&mut self, cx: &mut Context<Self>) -> Result<()> {
        // Ordinary text drafts are retained across normal navigation, but
        // replacing the library owner can destroy its window directly.
        self.require_clean_editable_text_for_relocation(cx)?;
        anyhow::ensure!(
            self.guard_switch(cx),
            "Save or discard current drafts before changing libraries"
        );
        self.profiles.require_current()?;
        anyhow::ensure!(self.external_active.is_empty(), "{}", crate::i18n::text("library.transfer.external-active"));
        if let Some(review) = self.profiles.review.as_ref() {
            check_environment_override(std::env::var_os("LIT_LIBRARY").map(PathBuf::from), review.target())?;
        }
        let review = self
            .profiles
            .review
            .take()
            .context("Missing current transfer review")?;
        #[cfg(all(windows,feature="native-webview-host"))]
        if !self.native_webview_owner.may_remove(){
            // The user already applied this exact move-only review. Do not
            // cancel it because the actual WebView/read worker needs to reap.
            // No transfer effect is admitted before the original preflight,
            // owner epoch and Core review CAS are checked again on completion.
            let root=self.library.as_ref().context("Current library unavailable")?.root().to_path_buf();
            self.profiles.native_transfer=Some(PendingNativeTransfer{review,epoch:self.library_open_epoch.clone(),root,deadline:Instant::now()+Duration::from_secs(30)});
            self.profiles.active=true;self.freeze_editable_text_for_relocation(cx);
            self.native_webview_owner.retire_owner();
            return Ok(())
        }
        self.profiles.notice = None;
        self.start_job(
            crate::i18n::text("library.transfer.applying"),
            false,
            move |source, _| {
                let result = review.apply(source, true).map_err(localized_location_error)?;
                Ok(jobs::Outcome {
                    library_transfer_applied: Some(result),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.profiles.active = true;
        self.freeze_editable_text_for_relocation(cx);
        Ok(())
    }
    #[cfg(all(windows,feature="native-webview-host"))]
    pub(super) fn cancel_native_transfer_wait(&mut self,reason:&str,cx:&mut Context<Self>){
        if let Some(pending)=self.profiles.native_transfer.take(){
            // No effects admitted: discard only the actual reviewed private
            // receipt on a background thread, as ordinary review cancellation.
            std::thread::spawn(move||drop(pending.review));
            self.profiles.active=false;
            self.report(Err(anyhow!(reason.to_owned())),"");cx.notify();
        }
    }
    #[cfg(all(windows,feature="native-webview-host"))]
    pub(super) fn poll_native_transfer_wait(&mut self,reaped:bool,closing:bool,cx:&mut Context<Self>){
        let Some(p)=self.profiles.native_transfer.as_ref()else{return};
        let stale=!Arc::ptr_eq(&p.epoch,&self.library_open_epoch)
            ||self.library.as_ref().is_some_and(|lib|lib.root()!=p.root);
        if closing||stale||self.pending_native_review()||!self.research_writes.is_empty()||Instant::now()>=p.deadline||self.native_webview_owner.cleanup_uncertain(){
            let reason=match crate::i18n::locale(){
                crate::i18n::Locale::ZhCn=>"文献库切换未执行：操作已取消、所有者已变化或阅读窗口尚未安全关闭",
                crate::i18n::Locale::EnUs=>"Library transfer not applied: cancelled, owner changed, or native view cleanup unavailable",
            };
            self.cancel_native_transfer_wait(reason,cx);return
        }
        if !reaped{return}
        let pending=self.profiles.native_transfer.take().expect("one admitted transfer");
        if !self.native_webview_owner.may_remove()||self.library.as_ref().is_none_or(|lib|lib.root()!=pending.root){
            std::thread::spawn(move||drop(pending.review));
            self.profiles.active=false;self.report(Err(anyhow!("Library transfer owner changed; review again")),"");cx.notify();return
        }
        // Reuse the original move-only approved review, not a new selection
        // or an inferred approval. Existing apply checks current drafts,
        // external activity, environment and exact Core snapshot/manifest CAS.
        self.profiles.review=Some(pending.review);
        if let Err(error)=self.apply_library_transfer(cx){
            self.profiles.active=false;self.profiles.cancel_transfer_review();
            self.report(Err(error),"");
        }
        cx.notify();
    }
    #[cfg(all(windows,feature="native-webview-host"))]
    pub(super) fn native_transfer_wait_banner(&self,cx:&mut Context<Self>)->Option<Div>{
        self.profiles.native_transfer.as_ref()?;
        let label=match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>"正在关闭阅读工作台，文献库尚未迁移",crate::i18n::Locale::EnUs=>"Closing the reading workbench; library transfer not yet applied"};
        Some(div().w_full().flex().items_center().gap_2().px_2()
            .child(div().flex_1().child(muted(label)))
            .child(button("native-webview-transfer-cancel",crate::i18n::action("library.transfer.dismiss")).on_click(cx.listener(|this,_,_,cx|{
                let reason=match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>"已取消文献库切换（尚未执行）",crate::i18n::Locale::EnUs=>"Library transfer cancelled before applying"};
                this.cancel_native_transfer_wait(reason,cx);
            }))))
    }
    fn submit_library_merge(&mut self, cx: &mut Context<Self>) {
        if !self.profiles.show || self.desktop.close_operation_for_review { return; }
        if let Err(error) = self.apply_library_transfer(cx) {
            self.report(Err(error), "");
            self.profiles.cancel_transfer_review();
        }
        self.desktop.close_operation_for_review = true;
        self.profiles.show = false;
        cx.notify();
    }
    pub(super) fn receive_library_transfer_result(
        &mut self,
        applied: LibraryTransferApplied,
        cx: &mut Context<Self>,
    ) {
        self.profiles.last_report = applied.report;
        if let Some(library) = applied.library {
            let root = library.root().to_owned();
            // The old source remains intact. If an already queued editor
            // event bypassed presentation freeze, the copy is not permission
            // to supersede or destroy this window. Recheck actual Rope and
            // save state before the durable location preference is committed.
            if self.require_clean_editable_text_for_relocation(cx).is_err(){
                let message=crate::i18n::text("reader.text.relocation-copy-not-activated").to_owned();
                self.profiles.notice=Some(message.clone());
                self.report(Err(anyhow!(message)),"");
                return;
            }
            // Commit and verify the persistent preference BEFORE activating
            // the target. A failed save must not present a target window that
            // appears selected while the next startup goes back to Documents.
            let config = match persist_preferred(&root) {
                Ok(config) => config,
                Err(e) => {
                    let text = format!(
                        "{}: {e:#}",
                        crate::i18n::text("library.transfer.default-failed")
                    );
                    self.profiles.notice = Some(text.clone());
                    self.report(Err(anyhow!(text)), "");
                    return;
                }
            };
            self.profiles.config = config;
            self.profiles.error = None;
            // Same GPUI owner event as the clean preflight and committed
            // preference. Retire only the checked clean tab, so stale
            // InputState callbacks cannot create a new draft before the
            // direct deferred window removal or the superseded view.
            self.retire_clean_editable_text_for_relocation(cx);
            self.native_settings_epoch_live.store(false,std::sync::atomic::Ordering::Release);
            self.profiles.superseded = Some(root.clone());
            self.stop_browser_connector();
            self.stop_mcp();
            self.services.open = false;
            let had_research = self.embedded_agent.is_some() || self.research_host.is_some();
            if let Some(agent) = self.embedded_agent.as_ref() {
                agent.update(cx, |agent, cx| {
                    agent.set_research_control(None);
                    cx.notify();
                });
            }
            for pending in self.research_writes.drain(..) {
                pending.deny("library location changed");
            }
            self.research_rx.take();
            if let Some(host) = self.research_host.take() {
                host.revoke_all();
            }
            // Drop the old writer after committing the pointer. A retained
            // research window can show its transcript, not continue writing
            // unpublished changes into the old Documents library.
            drop(self.library.take());
            self.index_autocomplete = false;
            self.picker_epoch = self.picker_epoch.wrapping_add(1);
            let opened = open_library_window_with(root.clone(), None, Some(library), cx);
            let text = match opened {
                Ok(()) => crate::i18n::format_text(
                    "library.transfer.opened", &[("path", crate::path_display::visible_path(&root))]),
                Err(ref e) => format!(
                    "{}: {e:#}",
                    crate::i18n::format_text("library.transfer.restart-target", &[("path", crate::path_display::visible_path(&root))])
                ),
            };
            self.profiles.notice = Some(text.clone());
            if opened.is_ok() {
                self.report(Ok(()), text);
                if !had_research && self.external_active.is_empty() && !self.pending_native_review() {
                    #[cfg(all(windows,feature="native-webview-host"))]
                    if !self.native_webview_owner.may_remove(){self.profiles.show=false;return;}
                    let owner = self.profiles.owner;
                    #[cfg(all(windows,feature="native-webview-host"))]
                    let native=self.native_webview_owner.clone();
                    cx.defer(move |cx| {
                        #[cfg(all(windows,feature="native-webview-host"))]
                        if !native.may_remove(){return;}
                        let _ = owner.update(cx, |_, window, _| window.remove_window());
                    });
                }
            } else {
                // The verified destination remains the startup default.
                // Keep this window visible with the exact restart path.
                self.report(Err(anyhow!(text)), "");
            }
            self.profiles.show = false;
        } else {
            // A compatible partial merge has completed, but reviewed or new
            // conflicts remain. The source stays active and default unchanged.
            let text = crate::i18n::text("library.transfer.partial").to_owned();
            self.profiles.notice = Some(text.clone());
            self.report(Ok(()), text);
        }
    }
    pub fn profiles_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.profiles.show {
            return None;
        }
        let p = &self.profiles;
        let busy = self.job.is_some();
        let current = self
            .library
            .as_ref()
            .map(|library| library.root())
            .unwrap_or(self.root.as_path());
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(muted(crate::i18n::format_text(
                "dynamic.library.current",
                &[("path", crate::path_display::visible_path(current))],
            )))
            .children(
                p.config
                    .preferred
                    .as_ref()
                    .filter(|saved| saved.as_path() != current)
                    .map(|saved| {
                        muted(crate::i18n::format_text(
                            "library.transfer.saved-default",
                            &[("path", crate::path_display::visible_path(saved))],
                        ))
                    }),
            )
            .children(p.error.as_ref().map(|e| muted(e.clone())))
            .children(p.notice.as_ref().map(|e| muted(e.clone())))
            .children(p.last_report.as_ref().map(report_panel));
        let footer;
        if let Some(review) = p.review.as_ref() {
            let partial = review.has_conflicts();
            let box_ = div()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .p_3()
                .child(heading(crate::i18n::text(
                    "library.transfer.merge-question",
                )))
                .child(muted(crate::i18n::format_text(
                    "library.transfer.direction",
                    &[
                        ("source", crate::path_display::visible_path(review.source())),
                        ("target", crate::path_display::visible_path(review.target())),
                    ],
                )))
                .child(muted(crate::i18n::format_text(
                    "library.transfer.scope",
                    &[
                        ("source", review.source_count().to_string()),
                        ("target", review.target_count().to_string()),
                    ],
                )))
                .children(review.preview().map(report_panel))
                .child(muted(crate::i18n::text(if partial {
                    "library.transfer.partial-review"
                } else {
                    "library.transfer.safe-review"
                })));
            footer = div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2()
                .children((!p.transfer_active()).then(|| ds::dialog_button("library-transfer-cancel", crate::i18n::action("library.transfer.dismiss"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.profiles.transfer_active(){
                            this.profiles.cancel_transfer_review();
                            this.profiles.show = false;
                        }
                        cx.notify();
                    }))))
                .children((!busy).then(|| ds::dialog_button("library-transfer-approve", crate::i18n::action("library.transfer.apply"))
                    .on_click(cx.listener(|this, _, _, cx| this.submit_library_merge(cx)))));
            panel = panel.child(box_);
        } else {
            let mut row = div().flex().gap_2().items_center().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&p.target).disabled(busy)),
            );
            if !busy {
                row = row
                    .child(
                        ds::dialog_field_icon(
                            "library-transfer-browse",
                            "folder-open",
                            crate::i18n::action("library.transfer.browse"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Err(e) = this.choose_library_transfer_path(window, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    );
            }
            panel = panel.child(row);
            footer = div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2()
                    .children((!p.transfer_active()).then(|| ds::dialog_button("library-transfer-dismiss", crate::i18n::action("library.transfer.dismiss"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.profiles.transfer_active(){this.profiles.show = false;}
                            cx.notify();
                        }))))
                    .children((!busy).then(|| ds::dialog_button("library-transfer-apply", crate::i18n::action("library.transfer.apply"))
                        .on_click(cx.listener(|this, _, window, cx| this.submit_library_location(window, cx)))));

        }
        Some(div().size_full().flex().flex_col().gap_2()
            .child(div().id("library-location-body").flex_1().min_h_0().overflow_y_scroll()
                .child(panel)
                .children((!self.status.is_empty() || busy).then(|| self.render_operation_status(cx))))
            .child(footer.flex_shrink_0().pt_2().border_t_1().border_color(rgb(BORDER))))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_picker_path_is_used_only_until_visible_input_is_edited(){
        // Literal Windows witnesses exercise the authority boundary on
        // every test platform; path_display tests separately verify the
        // actual DOS/UNC display transformation.
        for (exact,shown) in [
            (r"\\?\C:\Documents\litshop",r"C:\Documents\litshop"),
            (r"\\?\UNC\server\share\litshop",r"\\server\share\litshop"),
        ]{
            let exact=PathBuf::from(exact);
            let mut picked=Some(PickedLibraryPath{shown:shown.into(),exact:exact.clone()});
            PickedLibraryPath::changed(&mut picked,shown);
            assert_eq!(PickedLibraryPath::resolve(picked.as_ref(),shown),exact);
            let different=format!("{shown}-manual");
            assert_eq!(PickedLibraryPath::resolve(picked.as_ref(),&different),PathBuf::from(&different));
            PickedLibraryPath::changed(&mut picked,&different);
            assert!(picked.is_none());
            assert_eq!(PickedLibraryPath::resolve(picked.as_ref(),shown),PathBuf::from(shown));
        }
    }
    #[test]
    fn preferred_is_saved_only_by_explicit_persistence_and_invalid_config_preserved() -> Result<()>
    {
        let t = tempfile::tempdir()?;
        let base = t.path().canonicalize()?;
        let root = base.join("target");
        let _library = Library::open(&root)?;
        let path = base.join("config").join("profiles.json");
        assert!(read_config_at(&path)?.preferred.is_none());
        assert!(persist_preferred_at(&path, &root)?.preferred.is_some());
        assert_eq!(read_config_at(&path)?.preferred, Some(root.clone()));
        assert_eq!(
            litshop_core::preferred_library_root_at(&path)?,
            Some(root.clone())
        );
        std::fs::write(&path, b"invalid")?;
        assert!(persist_preferred_at(&path, &base.join("target")).is_err());
        assert_eq!(std::fs::read(&path)?, b"invalid");
        Ok(())
    }
    #[test]
    fn migrated_location_survives_reopen_and_old_data_is_unchanged() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let old = base.join("Documents").join("litshop");
        let target = base.join("Chosen library");
        let pointer = base.join("config").join("profiles.json");
        let mut source = Library::open(&old)?;
        let id = source.create("Original document")?;
        persist_preferred_at(&pointer, source.root())?;
        let before = std::fs::read(&pointer)?;
        let review = LibraryTransferReview::prepare_location(&source, &target)?;
        let transferred = review.apply(&source, true)?.library.context("target library")?;
        assert_eq!(std::fs::read(&pointer)?, before);
        persist_preferred_at(&pointer, transferred.root())?;
        assert_eq!(litshop_core::preferred_library_root_at(&pointer)?, Some(transferred.root().to_owned()));
        drop(transferred);
        drop(source);
        let reopened = Library::open(litshop_core::preferred_library_root_at(&pointer)?.unwrap())?;
        assert_eq!(reopened.load(&id)?.title, "Original document");
        let original = Library::open(&old)?;
        assert_eq!(original.load(&id)?.title, "Original document");
        Ok(())
    }
    #[test]
    fn explicit_environment_override_cannot_silently_defeat_persistent_setting() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("Documents").join("litshop");
        let chosen = temp.path().join("Chosen library");
        std::fs::create_dir_all(&old)?;
        std::fs::create_dir_all(&chosen)?;
        assert!(check_environment_override(Some(old.clone()), &chosen).is_err());
        check_environment_override(None, &chosen)?;
        check_environment_override(Some(chosen.clone()), &chosen)?;
        check_environment_override(Some(chosen.canonicalize()?), &chosen)?;
        Ok(())
    }

}
