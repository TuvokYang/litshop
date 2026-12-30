//! Scoped macOS adapter boundary and portable owner-picker transaction fence.
//! No native Apple bridge is installed in this release: default capabilities
//! are all false. Mock tests exercise the state machine, not Apple APIs.
use crate::{
    ActionOutcome, BackendAction, BackendSnapshot, CallContext, Capabilities, CuaBackend,
    SnapshotRequest, SurfaceCandidate, SurfaceIdentity,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacosAvailability {
    UnsupportedHost,
    NativeDriverUnverified,
}

// A future native bridge retains actual native object references and uses
// these process-local tokens only to name those exact instances. Neither PID,
// CGWindowID, bundle ID, title nor bounds can recreate one of these tokens.
// Tokens may not be derived from external strings or cached after relaunch.
#[derive(Clone)]
struct PinnedWindow {
    pid: u32,
    process: Arc<()>,
    window: Arc<()>,
    picker: Arc<()>,
}
impl PinnedWindow {
    fn same(&self, other: &Self) -> bool {
        self.pid != 0
            && self.pid == other.pid
            && Arc::ptr_eq(&self.process, &other.process)
            && Arc::ptr_eq(&self.window, &other.window)
            && Arc::ptr_eq(&self.picker, &other.picker)
    }
}

#[derive(Clone)]
struct NativeObservation {
    identity: PinnedWindow,
    live: bool,
    single_window: bool,
    capture_allowed: bool,
    ax_allowed: bool,
    // Exact selected capture window and AX subtree correlation proven by
    // native bridge, never inferred from same PID/title/coordinates.
    ax_window_bound: bool,
    focused: bool,
}
impl NativeObservation {
    fn same_scope(&self, current: &Self) -> bool {
        current.live
            && current.single_window
            && self.identity.same(&current.identity)
            && self.capture_allowed == current.capture_allowed
            && self.ax_allowed == current.ax_allowed
            && self.ax_window_bound == current.ax_window_bound
    }
    fn ax(&self) -> bool {
        self.ax_allowed && self.ax_window_bound
    }
}
struct NativeSelection {
    observation: NativeObservation,
    label: String,
    application: String,
}

/// Private future Apple driver interface. The driver must obtain owner picker
/// results only on the owner entry point, keep native objects pinned, and
/// reject ambiguous identity/cross-window results. Every operation is bounded
/// by the call context. Mutation must target the *pinned* AX element, call
/// the current guard immediately before effect, and return Uncertain when
/// the effect might have been dispatched but cannot be substantiated.
/// No coordinate/global keyboard/mouse fallback.
trait NativeBridge: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn owner_pick(&self, ctx: &CallContext) -> Result<Option<NativeSelection>>;
    /// Idempotently drop only the exact pinned selection/stream. This is a
    /// local nonblocking cleanup operation, never input or another discovery.
    fn release(&self, selected: &PinnedWindow);
    fn observe(&self, selected: &PinnedWindow, ctx: &CallContext) -> Result<NativeObservation>;
    fn snapshot(
        &self,
        selected: &PinnedWindow,
        request: SnapshotRequest,
        ctx: &CallContext,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<BackendSnapshot>;
    fn perform(
        &self,
        selected: &PinnedWindow,
        action: &BackendAction,
        ctx: &CallContext,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<ActionOutcome>;
}

#[derive(Clone, Copy)]
struct ElementRights {
    enabled: bool,
    click: bool,
    edit: bool,
    scroll: bool,
}
struct NativePickGuard<'a> {
    driver: &'a dyn NativeBridge,
    identity: Option<PinnedWindow>,
}
impl Drop for NativePickGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.identity.take() {
            self.driver.release(&id);
        }
    }
}
struct Selected {
    epoch: u64,
    token: String,
    native: NativeObservation,
    revision: u64,
    elements: BTreeMap<String, ElementRights>,
    action_pending: bool,
}
#[derive(Default)]
struct State {
    epoch: u64,
    selected: Option<Selected>,
}
impl State {
    fn invalidate(&mut self) -> Result<u64> {
        self.selected = None;
        self.epoch = self
            .epoch
            .checked_add(1)
            .context("macOS selection epoch exhausted")?;
        Ok(self.epoch)
    }
}
#[derive(Clone)]
struct ExactSelection {
    epoch: u64,
    token: String,
    native: NativeObservation,
}
impl From<&Selected> for ExactSelection {
    fn from(s: &Selected) -> Self {
        Self {
            epoch: s.epoch,
            token: s.token.clone(),
            native: s.native.clone(),
        }
    }
}
#[allow(dead_code)]
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Real bridge registration is intentionally absent. On a macOS host this
/// inert entry point remains unavailable until native acceptance; on other
/// hosts it reports unsupported. The private mock constructor is test-only.
pub struct MacosBackend {
    instance: u64,
    bridge: Option<Arc<dyn NativeBridge>>,
    state: Mutex<State>,
}
impl Default for MacosBackend {
    fn default() -> Self {
        Self::new()
    }
}
impl MacosBackend {
    pub fn new() -> Self {
        Self {
            instance: 0,
            bridge: None,
            state: Mutex::new(State::default()),
        }
    }
    pub fn availability(&self) -> MacosAvailability {
        if cfg!(target_os = "macos") {
            MacosAvailability::NativeDriverUnverified
        } else {
            MacosAvailability::UnsupportedHost
        }
    }
    #[cfg(test)]
    fn with_mock(bridge: Arc<dyn NativeBridge>) -> Self {
        let instance = NEXT_INSTANCE
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1))
            .expect("mock instance exhausted");
        Self {
            instance,
            bridge: Some(bridge),
            state: Mutex::new(State::default()),
        }
    }
    fn state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| anyhow::anyhow!("macOS selection state unavailable"))
    }
    fn driver(&self, ctx: &CallContext) -> Result<&dyn NativeBridge> {
        ctx.check()?;
        self.bridge.as_deref().ok_or_else(|| {
            anyhow::anyhow!(match self.availability() {
                MacosAvailability::UnsupportedHost => "macOS CUA requires a macOS host",
                MacosAvailability::NativeDriverUnverified =>
                    "macOS scoped native CUA driver unavailable",
            })
        })
    }
    fn reset_selection(&self) -> Result<u64> {
        let (epoch, old) = {
            let mut state = self.state()?;
            let old = state.selected.take().map(|s| s.native.identity);
            (state.invalidate(), old)
        };
        if let (Some(driver), Some(old)) = (&self.bridge, old) {
            driver.release(&old);
        }
        epoch
    }
    /// Owner/picker loss can revoke immediately, including in-flight work.
    /// This does not grant native permissions or execute a compensating action.
    pub fn revoke_selection(&self) {
        let _ = self.reset_selection();
    }
    fn revoke_exact(&self, s: &ExactSelection) {
        let old = self.state().ok().and_then(|mut state| {
            if state
                .selected
                .as_ref()
                .is_some_and(|v| v.epoch == s.epoch && v.token == s.token)
            {
                let old = state.selected.take().map(|v| v.native.identity);
                let _ = state.invalidate();
                old
            } else {
                None
            }
        });
        if let (Some(driver), Some(old)) = (&self.bridge, old) {
            driver.release(&old);
        }
    }
    fn selected(&self, identity: &SurfaceIdentity) -> Result<ExactSelection> {
        let state = self.state()?;
        let s = state
            .selected
            .as_ref()
            .context("macOS owned window selection unavailable")?;
        ensure!(
            s.token == identity.as_str(),
            "macOS window selection expired"
        );
        Ok(s.into())
    }
    fn check_state(&self, s: &ExactSelection, revision: Option<u64>, action: bool) -> Result<()> {
        let state = self.state()?;
        ensure!(
            state.selected.as_ref().is_some_and(|v| {
                v.epoch == s.epoch
                    && v.token == s.token
                    && revision.is_none_or(|r| v.revision == r)
                    && (!action || v.action_pending)
            }),
            "macOS window or snapshot selection expired"
        );
        Ok(())
    }
    fn check_native(
        &self,
        driver: &dyn NativeBridge,
        s: &ExactSelection,
        ctx: &CallContext,
        revision: Option<u64>,
        action: bool,
    ) -> Result<NativeObservation> {
        ctx.check()?;
        self.check_state(s, revision, action)?;
        let observed = match driver.observe(&s.native.identity, ctx) {
            Ok(v) => v,
            Err(e) => {
                self.revoke_exact(s);
                return Err(e);
            }
        };
        if !s.native.same_scope(&observed) {
            self.revoke_exact(s);
            bail!("macOS window, permission, or picker changed");
        }
        ctx.check()?;
        self.check_state(s, revision, action)?;
        if action {
            // AX element ownership and focus are checked independently for
            // each effect, not inferred from capture permission.
            ensure!(
                observed.ax() && observed.focused,
                "macOS selected AX window is not focused"
            );
        }
        Ok(observed)
    }
}

impl Drop for MacosBackend {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        if let (Some(driver), Some(s)) = (&self.bridge, state.selected.take()) {
            driver.release(&s.native.identity);
        }
    }
}
const MAX_LABEL: usize = 512;
const MAX_ELEMENTS: usize = 512;
const MAX_KEY: usize = 512;
const MAX_SCREEN_BYTES: usize = 4 * 1024 * 1024;
const MAX_SCREEN_EDGE: u32 = 4096;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_SCROLL_DELTA: u32 = 1200;
fn non_secret_display(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LABEL && !s.chars().any(char::is_control)
}

impl CuaBackend for MacosBackend {
    fn capabilities(&self) -> Capabilities {
        // Platform-name or permission discovery cannot promote capabilities.
        // No installed bridge => always all false, including on macOS.
        self.bridge
            .as_ref()
            .map(|b| b.capabilities())
            .unwrap_or_default()
    }
    fn release_surface(&self, identity: &SurfaceIdentity) {
        // Broker revocation/expiry/drop can only release its own exact
        // selection. No waiting behind a native worker or another picker.
        if let Ok(selected) = self.selected(identity) {
            self.revoke_exact(&selected);
        }
    }
    fn owner_surfaces(&self, ctx: &CallContext) -> Result<Vec<SurfaceCandidate>> {
        let driver = self.driver(ctx)?;
        ensure!(self.instance != 0, "macOS scoped bridge unavailable");
        // An owner chooses at most one exact window at a time. Revoke the
        // old scope before asking the native picker; cancellation cannot
        // authorize the old window or release a late selection.
        let epoch = self.reset_selection()?;
        let Some(selected) = driver.owner_pick(ctx)? else {
            ctx.check()?;
            return Ok(vec![]);
        };
        let n = selected.observation;
        // Discard late, denied, or otherwise unaccepted native selections,
        // not merely the Rust token. Never release a different picker.
        let mut picked = NativePickGuard {
            driver,
            identity: Some(n.identity.clone()),
        };
        ctx.check()?;
        ensure!(
            n.live && n.single_window && n.identity.pid != 0,
            "macOS picker did not select one live window"
        );
        ensure!(
            non_secret_display(&selected.label) && non_secret_display(&selected.application),
            "macOS owner display metadata outside bounds"
        );
        let current = driver.observe(&n.identity, ctx)?;
        ensure!(
            n.same_scope(&current),
            "macOS picker selection or permission changed"
        );
        let caps = driver.capabilities();
        ensure!(
            (caps.screenshot && n.capture_allowed) || (caps.element_tree && n.ax()),
            "macOS selected window has no verified read capability"
        );
        ctx.check()?;
        let identity = format!("macos:{}:{}", self.instance, epoch);
        let surface = SurfaceIdentity::new(identity.clone())?;
        let mut state = self.state()?;
        ensure!(
            state.epoch == epoch && state.selected.is_none(),
            "macOS picker result expired"
        );
        state.selected = Some(Selected {
            epoch,
            token: identity,
            native: n,
            revision: 0,
            elements: BTreeMap::new(),
            action_pending: false,
        });
        picked.identity = None;
        Ok(vec![SurfaceCandidate {
            identity: surface,
            label: selected.label,
            application: selected.application,
        }])
    }
    fn validate_surface(
        &self,
        identity: &SurfaceIdentity,
        ctx: &CallContext,
    ) -> Result<SurfaceIdentity> {
        let driver = self.driver(ctx)?;
        let s = self.selected(identity)?;
        self.check_native(driver, &s, ctx, None, false)?;
        SurfaceIdentity::new(s.token)
    }
    fn snapshot(
        &self,
        identity: &SurfaceIdentity,
        request: SnapshotRequest,
        ctx: &CallContext,
    ) -> Result<BackendSnapshot> {
        let driver = self.driver(ctx)?;
        let s = self.selected(identity)?;
        let caps = driver.capabilities();
        let observed = self.check_native(driver, &s, ctx, None, false)?;
        let want_screen = request.screenshot;
        let want_tree = request.element_tree;
        ensure!(want_screen || want_tree, "empty macOS snapshot request");
        ensure!(
            !want_screen || (caps.screenshot && observed.capture_allowed),
            "macOS screenshot permission unavailable"
        );
        ensure!(
            !want_tree || (caps.element_tree && observed.ax()),
            "macOS exact selected AX tree unavailable"
        );
        let revision = {
            let mut state = self.state()?;
            let v = state
                .selected
                .as_mut()
                .filter(|v| v.epoch == s.epoch && v.token == s.token)
                .context("macOS selection expired")?;
            ensure!(!v.action_pending, "macOS effect already pending");
            v.elements.clear();
            v.revision = v
                .revision
                .checked_add(1)
                .context("macOS snapshot revision exhausted")?;
            v.revision
        };
        let current = || {
            self.check_native(driver, &s, ctx, Some(revision), false)
                .map(|_| ())
        };
        current()?;
        let result = driver.snapshot(&s.native.identity, request, ctx, &current)?;
        current()?;
        ensure!(
            result.screenshot.is_some() == want_screen,
            "macOS unexpected screenshot payload"
        );
        ensure!(
            want_tree || result.elements.is_empty(),
            "macOS unexpected element payload"
        );
        if let Some(img) = &result.screenshot {
            ensure!(
                img.width > 0
                    && img.height > 0
                    && img.width <= MAX_SCREEN_EDGE
                    && img.height <= MAX_SCREEN_EDGE
                    && img.png.len() <= MAX_SCREEN_BYTES,
                "macOS screenshot exceeds adapter bounds"
            );
        }
        ensure!(
            result.elements.len() <= MAX_ELEMENTS,
            "macOS selected AX tree exceeds adapter bounds"
        );
        let mut elements = BTreeMap::new();
        for e in &result.elements {
            ensure!(
                !e.key.is_empty() && e.key.len() <= MAX_KEY && !e.key.chars().any(char::is_control),
                "macOS invalid AX element key"
            );
            ensure!(
                elements
                    .insert(
                        e.key.clone(),
                        ElementRights {
                            enabled: e.enabled,
                            click: e.clickable,
                            edit: e.editable,
                            scroll: e.scrollable
                        }
                    )
                    .is_none(),
                "macOS duplicate AX element key"
            );
        }
        current()?;
        let mut state = self.state()?;
        let v = state
            .selected
            .as_mut()
            .filter(|v| {
                v.epoch == s.epoch
                    && v.token == s.token
                    && v.revision == revision
                    && !v.action_pending
            })
            .context("macOS snapshot expired")?;
        ctx.check()?;
        v.elements = elements;
        Ok(result)
    }
    fn perform(
        &self,
        identity: &SurfaceIdentity,
        action: &BackendAction,
        ctx: &CallContext,
    ) -> Result<ActionOutcome> {
        let driver = self.driver(ctx)?;
        let s = self.selected(identity)?;
        let observed = self.check_native(driver, &s, ctx, None, false)?;
        let caps = driver.capabilities();
        ensure!(
            observed.ax() && observed.focused,
            "macOS selected AX window is not focused"
        );
        let (key, capable) = match action {
            BackendAction::Click { key } => (key, caps.element_click),
            BackendAction::SetText { key, text } => {
                ensure!(
                    !text.is_empty()
                        && text.len() <= MAX_TEXT_BYTES
                        && !text
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
                    "macOS semantic text outside bounds"
                );
                (key, caps.element_set_text)
            }
            BackendAction::Scroll { key, delta } => {
                ensure!(
                    *delta != 0 && delta.unsigned_abs() <= MAX_SCROLL_DELTA,
                    "macOS semantic scroll outside bounds"
                );
                (key, caps.element_scroll)
            }
        };
        ensure!(capable, "macOS semantic action unavailable");
        let revision = {
            let mut state = self.state()?;
            let v = state
                .selected
                .as_mut()
                .filter(|v| v.epoch == s.epoch && v.token == s.token)
                .context("macOS selection expired")?;
            ensure!(!v.action_pending, "macOS effect already pending");
            let rights = v
                .elements
                .get(key)
                .context("macOS AX element not in current snapshot")?;
            let allowed = rights.enabled
                && match action {
                    BackendAction::Click { .. } => rights.click,
                    BackendAction::SetText { .. } => rights.edit,
                    BackendAction::Scroll { .. } => rights.scroll,
                };
            ensure!(
                allowed,
                "macOS semantic action unavailable on selected element"
            );
            v.action_pending = true;
            v.revision
        };
        let current = || {
            self.check_native(driver, &s, ctx, Some(revision), true)
                .map(|_| ())
        };
        let result = match current() {
            // No call to native driver was attempted.
            Err(e) => Err(e),
            Ok(()) => {
                // One effect at most per snapshot. After the native call is
                // entered its error is conservative uncertainty, not a retry.
                match driver.perform(&s.native.identity, action, ctx, &current) {
                    Ok(ActionOutcome::Denied) => Ok(ActionOutcome::Denied),
                    Ok(ActionOutcome::Applied) if current().is_ok() => Ok(ActionOutcome::Applied),
                    _ => Ok(ActionOutcome::Uncertain),
                }
            }
        };
        if matches!(&result, Ok(ActionOutcome::Uncertain)) {
            self.revoke_exact(&s);
        }
        let mut state = self.state()?;
        if let Some(v) = state
            .selected
            .as_mut()
            .filter(|v| v.epoch == s.epoch && v.token == s.token && v.revision == revision)
        {
            v.action_pending = false;
            v.elements.clear();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackendElement, Cancellation};
    use std::{
        sync::{
            Barrier,
            atomic::{AtomicBool, AtomicUsize},
        },
        thread,
        time::Duration,
    };

    type Gate = Arc<(Barrier, Barrier)>;
    struct MockBridge {
        observation: Mutex<NativeObservation>,
        picker_cancelled: AtomicBool,
        duplicate_elements: AtomicBool,
        change_focus_after_effect: AtomicBool,
        effects: AtomicUsize,
        releases: AtomicUsize,
        pick_gate: Mutex<Option<Gate>>,
        read_gate: Mutex<Option<Gate>>,
        action_gate: Mutex<Option<Gate>>,
    }
    impl MockBridge {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                observation: Mutex::new(NativeObservation {
                    identity: PinnedWindow {
                        pid: 42,
                        process: Arc::new(()),
                        window: Arc::new(()),
                        picker: Arc::new(()),
                    },
                    live: true,
                    single_window: true,
                    capture_allowed: false,
                    ax_allowed: true,
                    ax_window_bound: true,
                    focused: true,
                }),
                picker_cancelled: AtomicBool::new(false),
                duplicate_elements: AtomicBool::new(false),
                change_focus_after_effect: AtomicBool::new(false),
                effects: AtomicUsize::new(0),
                releases: AtomicUsize::new(0),
                pick_gate: Mutex::new(None),
                read_gate: Mutex::new(None),
                action_gate: Mutex::new(None),
            })
        }
        fn wait(slot: &Mutex<Option<Gate>>) {
            let gate = slot.lock().unwrap().take();
            if let Some(gate) = gate {
                gate.0.wait();
                gate.1.wait();
            }
        }
        fn gate(slot: &Mutex<Option<Gate>>) -> Gate {
            let g = Arc::new((Barrier::new(2), Barrier::new(2)));
            *slot.lock().unwrap() = Some(g.clone());
            g
        }
    }
    fn button() -> BackendElement {
        BackendElement {
            key: "pinned-button".into(),
            parent_key: None,
            role: "button".into(),
            label: "benign local fixture".into(),
            enabled: true,
            clickable: true,
            editable: false,
            scrollable: false,
        }
    }
    impl NativeBridge for MockBridge {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                screenshot: false,
                element_tree: true,
                element_click: true,
                element_set_text: false,
                element_scroll: false,
            }
        }
        fn owner_pick(&self, ctx: &CallContext) -> Result<Option<NativeSelection>> {
            ctx.check()?;
            let observation = {
                let mut n = self.observation.lock().unwrap();
                // Every mock picker instance receives a fresh native epoch,
                // just as a future real picker must.
                n.identity.picker = Arc::new(());
                n.clone()
            };
            Self::wait(&self.pick_gate);
            if self.picker_cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            Ok(Some(NativeSelection {
                observation,
                label: "Test window".into(),
                application: "Test app".into(),
            }))
        }
        fn release(&self, _: &PinnedWindow) {
            self.releases.fetch_add(1, Ordering::AcqRel);
        }
        fn observe(&self, _: &PinnedWindow, ctx: &CallContext) -> Result<NativeObservation> {
            ctx.check()?;
            Ok(self.observation.lock().unwrap().clone())
        }
        fn snapshot(
            &self,
            _: &PinnedWindow,
            request: SnapshotRequest,
            _: &CallContext,
            current: &dyn Fn() -> Result<()>,
        ) -> Result<BackendSnapshot> {
            current()?;
            ensure!(
                request.element_tree && !request.screenshot,
                "mock tree only"
            );
            Self::wait(&self.read_gate);
            // Deliberately return after the gate without a second guard:
            // adapter must independently reject late data.
            let mut elements = vec![button()];
            if self.duplicate_elements.load(Ordering::Acquire) {
                elements.push(button());
            }
            Ok(BackendSnapshot {
                screenshot: None,
                elements,
            })
        }
        fn perform(
            &self,
            _: &PinnedWindow,
            _: &BackendAction,
            _: &CallContext,
            current: &dyn Fn() -> Result<()>,
        ) -> Result<ActionOutcome> {
            Self::wait(&self.action_gate);
            if current().is_err() {
                return Ok(ActionOutcome::Denied);
            }
            self.effects.fetch_add(1, Ordering::AcqRel);
            if self.change_focus_after_effect.load(Ordering::Acquire) {
                self.observation.lock().unwrap().focused = false;
            }
            Ok(ActionOutcome::Applied)
        }
    }
    fn context() -> CallContext {
        CallContext::new(Duration::from_secs(10), Cancellation::new()).unwrap()
    }
    fn tree() -> SnapshotRequest {
        SnapshotRequest {
            screenshot: false,
            element_tree: true,
        }
    }
    fn click() -> BackendAction {
        BackendAction::Click {
            key: "pinned-button".into(),
        }
    }
    fn pick(b: &MacosBackend) -> SurfaceIdentity {
        b.owner_surfaces(&context())
            .unwrap()
            .pop()
            .unwrap()
            .identity
    }

    #[test]
    fn unimplemented_native_driver_is_inert_even_on_macos() {
        let backend = MacosBackend::new();
        let caps = backend.capabilities();
        let ctx = context();
        assert!(
            !caps.screenshot
                && !caps.element_tree
                && !caps.element_click
                && !caps.element_set_text
                && !caps.element_scroll
        );
        assert_eq!(
            backend.availability(),
            if cfg!(target_os = "macos") {
                MacosAvailability::NativeDriverUnverified
            } else {
                MacosAvailability::UnsupportedHost
            }
        );
        let id = SurfaceIdentity::new("mock-untrusted-surface".into()).unwrap();
        assert!(backend.owner_surfaces(&ctx).is_err());
        assert!(backend.validate_surface(&id, &ctx).is_err());
        assert!(backend.snapshot(&id, tree(), &ctx).is_err());
        assert!(backend.perform(&id, &click(), &ctx).is_err());
        let cancel = Cancellation::new();
        let ctx = CallContext::new(Duration::from_secs(5), cancel.clone()).unwrap();
        cancel.cancel();
        assert!(backend.owner_surfaces(&ctx).is_err());
    }
    #[test]
    fn one_pinned_window_and_one_effect_from_exact_current_snapshot() {
        let mock = MockBridge::new();
        let b = MacosBackend::with_mock(mock.clone());
        let ctx = context();
        let selected = pick(&b);
        assert!(b.validate_surface(&selected, &ctx).is_ok());
        assert!(b.perform(&selected, &click(), &ctx).is_err()); // no snapshot
        let other = SurfaceIdentity::new("other-window".into()).unwrap();
        assert!(b.snapshot(&other, tree(), &ctx).is_err());
        assert!(
            b.snapshot(
                &selected,
                SnapshotRequest {
                    screenshot: true,
                    element_tree: false
                },
                &ctx
            )
            .is_err()
        );
        assert_eq!(
            b.snapshot(&selected, tree(), &ctx).unwrap().elements.len(),
            1
        );
        assert!(
            b.perform(
                &selected,
                &BackendAction::Click {
                    key: "different".into()
                },
                &ctx
            )
            .is_err()
        );
        assert!(
            b.perform(
                &selected,
                &BackendAction::SetText {
                    key: "pinned-button".into(),
                    text: "x".into()
                },
                &ctx
            )
            .is_err()
        );
        assert!(matches!(
            b.perform(&selected, &click(), &ctx).unwrap(),
            ActionOutcome::Applied
        ));
        assert!(b.perform(&selected, &click(), &ctx).is_err()); // consumed
        assert_eq!(mock.effects.load(Ordering::Acquire), 1);
    }
    #[test]
    fn process_window_picker_and_permission_loss_never_rebind_old_identity() {
        for change in 0..5 {
            let mock = MockBridge::new();
            let b = MacosBackend::with_mock(mock.clone());
            let ctx = context();
            let selected = pick(&b);
            b.snapshot(&selected, tree(), &ctx).unwrap();
            let original = mock.observation.lock().unwrap().clone();
            {
                let mut n = mock.observation.lock().unwrap();
                match change {
                    0 => n.identity.process = Arc::new(()), // same PID, different incarnation
                    1 => n.identity.window = Arc::new(()),
                    2 => n.identity.picker = Arc::new(()),
                    3 => n.ax_allowed = false,
                    _ => n.single_window = false,
                }
            }
            assert!(b.validate_surface(&selected, &ctx).is_err());
            *mock.observation.lock().unwrap() = original;
            assert!(b.snapshot(&selected, tree(), &ctx).is_err());
            assert_eq!(mock.effects.load(Ordering::Acquire), 0);
        }
    }
    #[test]
    fn cancellation_and_new_picker_epoch_invalidate_old_window_before_return() {
        let mock = MockBridge::new();
        let b = Arc::new(MacosBackend::with_mock(mock.clone()));
        let ctx = context();
        let selected = pick(&b);
        mock.picker_cancelled.store(true, Ordering::Release);
        assert!(b.owner_surfaces(&ctx).unwrap().is_empty());
        assert!(b.validate_surface(&selected, &ctx).is_err());
        mock.picker_cancelled.store(false, Ordering::Release);
        let g = MockBridge::gate(&mock.pick_gate);
        let worker = {
            let b = b.clone();
            thread::spawn(move || b.owner_surfaces(&context()))
        };
        g.0.wait();
        b.revoke_selection();
        g.1.wait();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(mock.releases.load(Ordering::Acquire), 2); // old + late picker
        let fresh = pick(&b);
        assert_ne!(fresh.as_str(), selected.as_str());
        assert_eq!(mock.effects.load(Ordering::Acquire), 0);
    }
    #[test]
    fn broker_release_is_exact_idempotent_and_does_not_release_new_picker() {
        let mock = MockBridge::new();
        let b = MacosBackend::with_mock(mock.clone());
        let first = pick(&b);
        let second = pick(&b);
        assert_eq!(mock.releases.load(Ordering::Acquire), 1);
        b.release_surface(&first);
        assert_eq!(mock.releases.load(Ordering::Acquire), 1);
        assert!(b.validate_surface(&second, &context()).is_ok());
        b.release_surface(&second);
        b.release_surface(&second);
        assert_eq!(mock.releases.load(Ordering::Acquire), 2);
        assert!(b.validate_surface(&second, &context()).is_err());
    }

    #[test]
    fn late_read_and_duplicate_keys_fail_closed() {
        let mock = MockBridge::new();
        let b = Arc::new(MacosBackend::with_mock(mock.clone()));
        let selected = pick(&b);
        let g = MockBridge::gate(&mock.read_gate);
        let worker = {
            let b = b.clone();
            thread::spawn(move || b.snapshot(&selected, tree(), &context()))
        };
        g.0.wait();
        b.revoke_selection();
        g.1.wait();
        assert!(worker.join().unwrap().is_err());
        let selected = pick(&b);
        mock.duplicate_elements.store(true, Ordering::Release);
        assert!(b.snapshot(&selected, tree(), &context()).is_err());
        assert!(b.perform(&selected, &click(), &context()).is_err());
        assert_eq!(mock.effects.load(Ordering::Acquire), 0);
    }
    #[test]
    fn one_inflight_effect_and_revocation_before_native_guard() {
        let mock = MockBridge::new();
        let b = Arc::new(MacosBackend::with_mock(mock.clone()));
        let selected = pick(&b);
        b.snapshot(&selected, tree(), &context()).unwrap();
        let token = selected.as_str().to_owned();
        let g = MockBridge::gate(&mock.action_gate);
        let worker = {
            let b = b.clone();
            thread::spawn(move || b.perform(&selected, &click(), &context()))
        };
        g.0.wait();
        let same = SurfaceIdentity::new(token).unwrap();
        assert!(b.perform(&same, &click(), &context()).is_err());
        assert!(b.snapshot(&same, tree(), &context()).is_err());
        b.revoke_selection();
        g.1.wait();
        assert!(matches!(
            worker.join().unwrap().unwrap(),
            ActionOutcome::Denied
        ));
        assert_eq!(mock.effects.load(Ordering::Acquire), 0);
    }
    #[test]
    fn caller_cancellation_is_checked_at_delayed_native_effect() {
        let mock = MockBridge::new();
        let b = Arc::new(MacosBackend::with_mock(mock.clone()));
        let selected = pick(&b);
        b.snapshot(&selected, tree(), &context()).unwrap();
        let cancellation = Cancellation::new();
        let ctx = CallContext::new(Duration::from_secs(10), cancellation.clone()).unwrap();
        let g = MockBridge::gate(&mock.action_gate);
        let worker = {
            let b = b.clone();
            thread::spawn(move || b.perform(&selected, &click(), &ctx))
        };
        g.0.wait();
        cancellation.cancel();
        g.1.wait();
        assert!(matches!(
            worker.join().unwrap().unwrap(),
            ActionOutcome::Denied
        ));
        assert_eq!(mock.effects.load(Ordering::Acquire), 0);
    }
    #[test]
    fn focus_loss_denies_before_dispatch_and_dispatched_effect_can_be_uncertain() {
        let mock = MockBridge::new();
        let b = MacosBackend::with_mock(mock.clone());
        let selected = pick(&b);
        b.snapshot(&selected, tree(), &context()).unwrap();
        mock.observation.lock().unwrap().focused = false;
        assert!(b.perform(&selected, &click(), &context()).is_err());
        assert_eq!(mock.effects.load(Ordering::Acquire), 0);
        mock.observation.lock().unwrap().focused = true;
        mock.change_focus_after_effect
            .store(true, Ordering::Release);
        assert!(matches!(
            b.perform(&selected, &click(), &context()).unwrap(),
            ActionOutcome::Uncertain
        ));
        assert_eq!(mock.effects.load(Ordering::Acquire), 1);
        assert!(b.perform(&selected, &click(), &context()).is_err());
        assert!(b.validate_surface(&selected, &context()).is_err());
    }
}
