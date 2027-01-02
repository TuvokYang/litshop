//! Separate, owner-bound operation windows. A single generation per owner
//! guards every callback; operation views never own a second library writer.
//! Windows uses an actual owned HWND and disables its parent until teardown.
//! Linux/macOS use a GPUI floating window and an application input shield;
//! they do not claim compositor/OS-wide native modality.
use anyhow::{Result, anyhow, ensure};
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Div, Entity, FocusHandle, Global, IntoElement, Pixels, Render,
    SharedString, Subscription, WeakEntity, Window, WindowBounds, WindowOptions, div, prelude::*,
    point, px, size,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub(crate) struct DialogSpec {
    title: SharedString,
    icon: &'static str,
    width: f32,
    height: f32,
    min_width: f32,
    min_height: f32,
    top_offset: Option<f32>,
}
impl DialogSpec {
    pub(crate) fn new(title: impl Into<SharedString>, width: f32, height: f32) -> Self {
        Self {
            title: title.into(),
            icon: "app-mark",
            width,
            height,
            min_width: width.min(440.),
            min_height: height.min(320.),
            top_offset:None,
        }
    }
    pub(crate) fn icon(mut self, icon: &'static str) -> Self {
        self.icon = icon;
        self
    }
    /// Anchor quick-pick style owned windows beneath the owner chrome rather
    /// than at the owner centre. Other modal dialogs centre on the owner.
    pub(crate) fn under_titlebar(mut self)->Self {self.top_offset=Some(34.);self}
    pub(crate) fn min_size(mut self, width: f32, height: f32) -> Self {
        self.min_width = width;
        self.min_height = height;
        self
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            [self.width, self.height, self.min_width, self.min_height]
                .into_iter()
                .all(|n| n.is_finite() && (100. ..=4096.).contains(&n)),
            "invalid dialog dimensions"
        );
        ensure!(
            self.min_width <= self.width && self.min_height <= self.height,
            "dialog minimum exceeds initial size"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    parent: u64,
    generation: u64,
}
struct Entry {
    binding: Binding,
    parent: AnyWindowHandle,
    child: Option<AnyWindowHandle>,
    shield_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    on_closed: Option<Box<dyn FnOnce(&mut App)>>,
    owner_release: Option<Subscription>,
    native: native::Owner,
}
#[derive(Default)]
struct Registry {
    last_generation: u64,
    entries: HashMap<u64, Entry>,
    _closed: Option<Subscription>,
    _keystrokes: Option<Subscription>,
}
impl Global for Registry {}
fn id(window: &Window) -> u64 {
    window.window_handle().window_id().as_u64()
}
fn handle_id(handle: AnyWindowHandle) -> u64 {
    handle.window_id().as_u64()
}
fn entry(cx: &App, binding: Binding) -> Option<&Entry> {
    cx.try_global::<Registry>()?
        .entries
        .get(&binding.parent)
        .filter(|e| e.binding == binding)
}
fn ready(cx: &App, binding: Binding) -> bool {
    entry(cx, binding).and_then(|e| e.child).is_some()
}
fn registry(cx: &mut App) {
    if cx.has_global::<Registry>() {
        return;
    }
    cx.set_global(Registry::default());
    let closed = cx.on_window_closed(cleanup_closed);
    let keys = cx.intercept_keystrokes(|_, window, cx| {
        let shield = cx
            .try_global::<Registry>()
            .and_then(|r| r.entries.get(&id(window)))
            .map(|e| e.shield_focus.clone());
        if let Some(shield) = shield {
            // Prevent keymap dispatch before any Workbench action; keep the
            // parent's active input field from accepting keystrokes/IME.
            if !shield.is_focused(window) {
                window.focus(&shield);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    });
    let r = cx.global_mut::<Registry>();
    r._closed = Some(closed);
    r._keystrokes = Some(keys);
}

/// A weak owner and one immutable dialog generation. The handle does not
/// prolong either window's lifetime. Every callback fails after teardown or
/// if a newer dialog has started. During initial synchronous construction the
/// owner is still leased by the invoking click handler: updates are denied.
pub(crate) struct DialogOwner<T: 'static> {
    binding: Binding,
    parent: AnyWindowHandle,
    model: WeakEntity<T>,
}
impl<T: 'static> Clone for DialogOwner<T> {
    fn clone(&self) -> Self {
        Self {
            binding: self.binding,
            parent: self.parent,
            model: self.model.clone(),
        }
    }
}
impl<T: 'static> DialogOwner<T> {
    pub(crate) fn weak_entity(&self) -> WeakEntity<T> {
        self.model.clone()
    }
    pub(crate) fn is_current(&self, cx: &App) -> bool {
        ready(cx, self.binding) && self.model.upgrade().is_some()
    }
    pub(crate) fn update<R>(
        &self,
        cx: &mut App,
        update: impl FnOnce(&mut T, &mut Window, &mut Context<T>) -> R,
    ) -> Result<R> {
        ensure!(
            self.is_current(cx),
            "operation dialog owner is closed or not ready"
        );
        self.parent.update(cx, |_, window, cx| {
            ensure!(self.is_current(cx), "operation dialog owner changed");
            self.model.update(cx, |model, cx| update(model, window, cx))
        })?
    }
    pub(crate) fn update_entity<R>(
        &self,
        cx: &mut App,
        update: impl FnOnce(&mut T, &mut Context<T>) -> R,
    ) -> Result<R> {
        ensure!(
            self.is_current(cx),
            "operation dialog owner is closed or not ready"
        );
        self.model.update(cx, update)
    }
    /// During an explicit owner-bound dialog handoff, return Linux keyboard
    /// focus to the exact live parent before destroying the active child.
    /// Never activate the parent for an inactive/stale child or a background
    /// update. The new floating dialog must still pass `open`'s focus guard.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) fn return_active_child_focus(&self, child: &Window, cx: &mut App) {
        let child_id = id(child);
        if !self.is_current(cx)
            || !entry(cx, self.binding).and_then(|e| e.child).is_some_and(|h| handle_id(h) == child_id)
            || !cx.active_window().is_some_and(|h| handle_id(h) == child_id)
        {
            return;
        }
        let _ = self.parent.update(cx, |_, parent, _| parent.activate_window());
    }
    /// Register one cleanup callback, including during construction. It runs
    /// after the actual child closes, only when the exact owner remains live
    /// and no new modal has replaced this generation. Not a close veto.
    pub(crate) fn on_closed(
        &self,
        cx: &mut App,
        callback: impl FnOnce(&mut T, &mut Window, &mut Context<T>) + 'static,
    ) -> Result<()> {
        ensure!(
            entry(cx, self.binding).is_some(),
            "operation dialog owner is closed"
        );
        let parent = self.parent;
        let model = self.model.clone();
        let entry = cx
            .global_mut::<Registry>()
            .entries
            .get_mut(&self.binding.parent)
            .filter(|e| e.binding == self.binding)
            .ok_or_else(|| anyhow!("operation dialog owner changed"))?;
        ensure!(
            entry.on_closed.is_none(),
            "operation dialog already has a close callback"
        );
        entry.on_closed = Some(Box::new(move |cx| {
            let _ = parent.update(cx, |_, window, cx| {
                let _ = model.update(cx, |model, cx| callback(model, window, cx));
            });
        }));
        Ok(())
    }
}

/// The live parent content stays present. Only input is blocked, with a
/// transparent mouse shield and isolated focus; clicking the disabled content
/// redirects focus to that same operation window, never another app/window.
pub(crate) fn guard_content(body: impl IntoElement, window: &Window, cx: &mut App) -> Div {
    let shell = div().relative().size_full();
    let Some((binding, shield)) = cx
        .try_global::<Registry>()
        .and_then(|r| r.entries.get(&id(window)))
        .map(|e| (e.binding, e.shield_focus.clone()))
    else {
        return shell.child(body);
    };
    // GPUI dispatches capture handlers in paint registration order. A
    // transparent capture canvas is painted *before* the live body, so
    // capture-any/outside handlers below it cannot react to owner input.
    // The physical overlay then blocks hit-testing and supplies focus.
    let trap = gpui::canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event::<gpui::MouseDownEvent>(move |_, phase, window, cx| {
                if phase.capture() && entry(cx, binding).is_some() {
                    window.prevent_default();
                    cx.stop_propagation();
                    focus_active(window, cx);
                }
            });
            window.on_mouse_event::<gpui::MouseUpEvent>(move |_, phase, window, cx| {
                if phase.capture() && entry(cx, binding).is_some() {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event::<gpui::MouseMoveEvent>(move |_, phase, window, cx| {
                if phase.capture() && entry(cx, binding).is_some() {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event::<gpui::ScrollWheelEvent>(move |_, phase, window, cx| {
                if phase.capture() && entry(cx, binding).is_some() {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0();
    shell
        .capture_key_down(|_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_key_up(|_, _, cx| cx.stop_propagation())
        .on_modifiers_changed(|_, _, cx| cx.stop_propagation())
        .child(trap)
        .child(body)
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&shield)
                .capture_any_mouse_down(|_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    focus_active(window, cx);
                })
                .capture_any_mouse_up(|_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .capture_key_down(|_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_key_up(|_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation()),
        )
}
pub(crate) fn active(window: &Window, cx: &App) -> bool {
    cx.try_global::<Registry>()
        .is_some_and(|r| r.entries.contains_key(&id(window)))
}
/// Identity of the exact live registered child for a pointer-triggered
/// nested owner action. No activation or ownership inference is performed.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(crate) fn incoming_child_identity(window: &Window, cx: &App) -> Option<(u64,u64)> {
    let child = id(window);
    cx.try_global::<Registry>()?.entries.values().find_map(|entry| {
        entry.child.filter(|h| handle_id(*h)==child)
            .map(|_| (entry.binding.parent,entry.binding.generation))
    })
}
pub(crate) fn focus_active(window: &Window, cx: &mut App) -> bool {
    let Some(binding) = cx
        .try_global::<Registry>()
        .and_then(|r| r.entries.get(&id(window)))
        .map(|e| e.binding)
    else {
        return false;
    };
    // Avoid nested platform activation inside the parent's mouse dispatch.
    cx.defer(move |cx| {
        if let Some(child) = entry(cx, binding).and_then(|e| e.child) {
            let _ = child.update(cx, |_, window, _| window.activate_window());
        }
    });
    true
}

/// Restore the exact owner *before* destroying its owned HWND. Windows
/// otherwise chooses a different active window while its owner is disabled.
/// The registry/shield stays alive until actual child closure.
pub(crate) fn prepare_child_close(window: &Window, cx: &mut App) -> bool {
    let child = id(window);
    let binding = cx.try_global::<Registry>().and_then(|r| r.entries.values()
        .find(|e| e.child.is_some_and(|h| handle_id(h) == child)).map(|e| e.binding));
    let Some(binding) = binding else { return true; };
    cx.global_mut::<Registry>().entries.get_mut(&binding.parent)
        .filter(|e| e.binding == binding)
        .is_none_or(|e| e.native.prepare_child_close(window))
}

struct Frame<D: Render + 'static> {
    binding: Binding,
    title: SharedString,
    icon: &'static str,
    body: Entity<D>,
}
impl<D: Render + 'static> Render for Frame<D> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // App::open_window does an eager first draw before it returns to
        // the parent event handler. Do not render model-backed content while
        // that owner is borrowed; first real paint follows publication.
        let ready = ready(cx, self.binding);
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .child(crate::window_chrome::standalone_header_with_icon(
                window,
                self.title.clone(),
                self.icon,
                false,
                false,
            ))
            .children(ready.then(|| {
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.body.clone())
            }));
        guard_content(content, window, cx)
    }
}

/// Place an owned dialog relative to the actual owner, including negative
/// monitor coordinates. Keep every edge visible when the owner is near an
/// edge or a small display is selected. Quick pickers keep their titlebar offset.
fn owner_dialog_bounds(owner:Bounds<Pixels>, screen:Bounds<Pixels>, spec:&DialogSpec)->Bounds<Pixels>{
    let width=px(spec.width).min(screen.size.width);
    let height=px(spec.height).min(screen.size.height);
    let x=owner.center().x-width/2.;
    let y=spec.top_offset.map(|offset|owner.origin.y+px(offset)).unwrap_or_else(||owner.center().y-height/2.);
    Bounds{origin:point(
        x.max(screen.origin.x).min((screen.origin.x+screen.size.width-width).max(screen.origin.x)),
        y.max(screen.origin.y).min((screen.origin.y+screen.size.height-height).max(screen.origin.y))),
        size:size(width,height)}
}

/// Only called from a specific owner's user action. One active operation
/// window is allowed per owner. A child may install its own close-veto callback
/// (e.g. an uninterruptible conversion phase); cleanup follows actual closure,
/// not merely a close request. Any creation/ownership error leaves the parent
/// enabled and removes the failed child.
pub(crate) fn open<T: 'static, D: Render + 'static>(
    parent: &mut Window,
    cx: &mut Context<T>,
    spec: DialogSpec,
    build: impl FnOnce(DialogOwner<T>, &mut Window, &mut Context<D>) -> D + 'static,
) -> Result<AnyWindowHandle> {
    spec.validate()?;
    registry(cx);
    if active(parent, cx) {
        focus_active(parent, cx);
        return Err(anyhow!("another operation dialog is already open"));
    }
    #[cfg(all(windows,feature="native-webview-host"))]
    crate::native_webview_owner::before_owned_modal(parent,cx)?;
    #[cfg(all(windows,feature="native-webview-host"))]
    crate::agent_ui::native_settings_surface::before_owned_modal(parent,cx)?;
    // GPUI X11/Wayland floating transients select the keyboard-focused
    // parent at construction. Refuse to assign another application's
    // window as this dialog's logical owner.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    ensure!(
        cx.active_window()
            .is_some_and(|h| handle_id(h) == id(parent)),
        "operation dialog requires its focused owner window"
    );
    let parent_handle = parent.window_handle();
    let parent_id = id(parent);
    let native = native::Owner::capture(parent)?;
    let previous_focus = parent.focused(cx);
    let shield_focus = cx.focus_handle();
    let binding = {
        let r = cx.global_mut::<Registry>();
        r.last_generation = r
            .last_generation
            .checked_add(1)
            .ok_or_else(|| anyhow!("dialog generation exhausted"))?;
        let binding = Binding {
            parent: parent_id,
            generation: r.last_generation,
        };
        r.entries.insert(
            parent_id,
            Entry {
                binding,
                parent: parent_handle,
                child: None,
                shield_focus: shield_focus.clone(),
                previous_focus,
                on_closed: None,
                owner_release: None,
                native,
            },
        );
        binding
    };
    let release = cx.on_release(move |_, cx| owner_released(cx, binding));
    if let Some(entry) = cx.global_mut::<Registry>().entries.get_mut(&parent_id) {
        entry.owner_release = Some(release);
    }
    let owner = DialogOwner {
        binding,
        parent: parent_handle,
        model: cx.weak_entity(),
    };
    let display = parent.display(cx).map(|d| d.id());
    let title = spec.title.clone();
    let icon = spec.icon;
    let bounds = parent.display(cx).map(|monitor|owner_dialog_bounds(parent.bounds(),monitor.bounds(),&spec))
        .unwrap_or_else(||Bounds::centered(display,size(px(spec.width),px(spec.height)),cx));
    let min_size=size(px(spec.min_width).min(bounds.size.width),px(spec.min_height).min(bounds.size.height));
    let child_result = cx.open_window(
        WindowOptions {
            titlebar: Some(crate::window_chrome::titlebar(spec.title.clone())),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(min_size),
            display_id: display,
            kind: gpui::WindowKind::Floating,
            // Windows initial placement is applied by asynchronous
            // activate_window only *after* native owner assignment.
            show: !cfg!(windows),
            focus: !cfg!(windows),
            is_minimizable: false,
            is_resizable: true,
            app_id: Some("org.litshop.desktop".into()),
            ..Default::default()
        },
        move |window, cx| {
            let body = cx.new(|cx| build(owner, window, cx));
            let frame = cx.new(|_| Frame {
                binding,
                title,
                icon,
                body,
            });
            cx.new(|cx| crate::native_theme::root(frame, window, cx))
        },
    );
    let child = match child_result {
        Ok(child) => AnyWindowHandle::from(child),
        Err(e) => {
            remove_entry(cx, binding);
            parent.refresh();
            return Err(e);
        }
    };
    // Apply the exact Win32 ownership relation, including HWND generation
    // cookie, before publishing the child to any operation callbacks.
    let native_result = child.update(cx, |_, window, cx| {
        let e = cx
            .global_mut::<Registry>()
            .entries
            .get_mut(&binding.parent)
            .filter(|e| e.binding == binding)
            .ok_or_else(|| anyhow!("dialog owner closed during creation"))?;
        e.native.bind(window)
    });
    match native_result {
        Ok(Ok(())) => {}
        Ok(Err(e)) | Err(e) => {
            remove_entry(cx, binding);
            let _ = child.update(cx, |_, window, _| window.remove_window());
            parent.refresh();
            return Err(e);
        }
    }
    let Some(e) = cx
        .global_mut::<Registry>()
        .entries
        .get_mut(&parent_id)
        .filter(|e| e.binding == binding)
    else {
        let _ = child.update(cx, |_, window, _| window.remove_window());
        return Err(anyhow!("operation dialog lost its owner during creation"));
    };
    e.child = Some(child);
    parent.focus(&shield_focus);
    parent.refresh();
    // A real second paint occurs after the caller's Workbench lease returns.
    cx.defer(move |cx| {
        if ready(cx, binding) {
            let _ = child.update(cx, |_, window, _| {
                window.refresh();
                #[cfg(windows)]
                window.activate_window();
            });
        }
    });
    cx.notify();
    Ok(child)
}

fn remove_entry(cx: &mut App, binding: Binding) -> Option<Entry> {
    if entry(cx, binding).is_none() {
        return None;
    }
    cx.global_mut::<Registry>().entries.remove(&binding.parent)
}
fn owner_released(cx: &mut App, binding: Binding) {
    let Some(e) = remove_entry(cx, binding) else {
        return;
    };
    let parent = e.parent;
    let child = e.child;
    let prior = e.previous_focus.clone();
    let shield = e.shield_focus.clone();
    drop(e);
    cx.defer(move |cx| {
        if let Some(child) = child {
            let _ = child.update(cx, |_, window, _| window.remove_window());
        }
        if !cx
            .try_global::<Registry>()
            .is_some_and(|r| r.entries.contains_key(&binding.parent))
        {
            let _ = parent.update(cx, |_, window, _| {
                if shield.is_focused(window) {
                    if let Some(prior) = prior {
                        window.focus(&prior)
                    } else {
                        window.blur()
                    }
                }
                window.refresh();
            });
        }
    });
}
fn closing_bindings(
    entries: impl IntoIterator<Item = (Binding, Option<u64>)>,
    live: &HashSet<u64>,
) -> Vec<Binding> {
    entries
        .into_iter()
        .filter(|(binding, child)| {
            !live.contains(&binding.parent) || child.is_some_and(|h| !live.contains(&h))
        })
        .map(|(binding, _)| binding)
        .collect()
}
fn cleanup_closed(cx: &mut App) {
    let live: HashSet<u64> = cx.windows().into_iter().map(handle_id).collect();
    let closing = cx
        .try_global::<Registry>()
        .map(|r| {
            closing_bindings(
                r.entries
                    .values()
                    .map(|e| (e.binding, e.child.map(handle_id))),
                &live,
            )
        })
        .unwrap_or_default();
    for binding in closing {
        let Some(mut e) = remove_entry(cx, binding) else {
            continue;
        };
        let owner_live = live.contains(&binding.parent);
        let child = e.child;
        let parent = e.parent;
        let previous = e.previous_focus.clone();
        let shield = e.shield_focus.clone();
        let on_closed = if child.is_some() {
            e.on_closed.take()
        } else {
            None
        };
        // Restore Win32 parent before the closed child's native object drops.
        // If that exact child was foreground, return native focus to the
        // still-live parent. Never activate unrelated/background windows.
        let focus_return = e.native.release(owner_live);
        drop(e);
        cx.defer(move |cx| {
            if owner_live {
                if cx
                    .try_global::<Registry>()
                    .is_some_and(|r| r.entries.contains_key(&binding.parent))
                {
                    return;
                }
                let _ = parent.update(cx, |_, window, _| {
                    if shield.is_focused(window) {
                        if let Some(previous) = previous {
                            window.focus(&previous);
                        } else {
                            window.blur();
                        }
                    }
                    window.refresh();
                    if let Some(focus_return) = focus_return {
                        focus_return.apply(window);
                    }
                });
                if let Some(on_closed) = on_closed {
                    on_closed(cx);
                }
            } else if let Some(child) = child {
                // Closing a parent invalidates its weak callback authority
                // first. A forced child removal cannot mutate the dead owner.
                let _ = child.update(cx, |_, window, _| window.remove_window());
            }
        });
    }
}

#[cfg(not(windows))]
mod native {
    use super::*;
    pub(super) struct Owner;
    pub(super) struct FocusReturn;
    impl FocusReturn {
        pub(super) fn apply(self, _: &Window) {}
    }
    impl Owner {
        pub(super) fn capture(_: &Window) -> Result<Self> {
            Ok(Self)
        }
        pub(super) fn bind(&mut self, _: &Window) -> Result<()> {
            Ok(())
        }
        pub(super) fn prepare_child_close(&mut self, _: &Window) -> bool { true }
        pub(super) fn release(&mut self, _restore_focus: bool) -> Option<FocusReturn> {
            None
        }
    }
}
#[cfg(windows)]
mod native {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;
    type Hwnd = *mut c_void;
    const GWLP_HWNDPARENT: i32 = -8;
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WS_CHILD: isize = 0x40000000;
    const WS_EX_APPWINDOW: isize = 0x00040000;
    const GW_OWNER: u32 = 4;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindow(hwnd: Hwnd) -> i32;
        fn IsWindowEnabled(hwnd: Hwnd) -> i32;
        fn IsIconic(hwnd: Hwnd) -> i32;
        fn SetActiveWindow(hwnd: Hwnd) -> Hwnd;
        fn EnableWindow(hwnd: Hwnd, enabled: i32) -> i32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        fn SetPropW(hwnd: Hwnd, name: *const u16, value: *mut c_void) -> i32;
        fn GetPropW(hwnd: Hwnd, name: *const u16) -> *mut c_void;
        fn RemovePropW(hwnd: Hwnd, name: *const u16) -> *mut c_void;
        #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
        fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
        #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
        fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;

    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetLastError(code: u32);
        fn GetLastError() -> u32;
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
    }
    fn prop() -> Vec<u16> {
        "Litshop.OwnedDialog.ParentLease.v1"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }
    fn hwnd(window: &Window) -> Result<Hwnd> {
        match HasWindowHandle::window_handle(window)
            .map_err(|e| anyhow!("native window handle unavailable: {e:?}"))?
            .as_raw()
        {
            RawWindowHandle::Win32(h) => Ok(h.hwnd.get() as Hwnd),
            _ => Err(anyhow!("expected Win32 window")),
        }
    }
    fn identity(h: Hwnd) -> Result<()> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(h, &mut process) };
        ensure!(
            unsafe { IsWindow(h) } != 0
                && thread != 0
                && process == unsafe { GetCurrentProcessId() }
                && thread == unsafe { GetCurrentThreadId() },
            "window identity changed"
        );
        ensure!(
            read_long(h, GWL_STYLE)? & WS_CHILD == 0,
            "expected a top-level window"
        );
        Ok(())
    }
    fn read_long(h: Hwnd, index: i32) -> Result<isize> {
        unsafe {
            SetLastError(0);
            let value = GetWindowLongPtrW(h, index);
            let err = GetLastError();
            ensure!(value != 0 || err == 0, "GetWindowLongPtrW failed: {err}");
            Ok(value)
        }
    }
    fn write_long(h: Hwnd, index: i32, value: isize) -> Result<()> {
        unsafe {
            SetLastError(0);
            let prior = SetWindowLongPtrW(h, index, value);
            let err = GetLastError();
            ensure!(prior != 0 || err == 0, "SetWindowLongPtrW failed: {err}");
            Ok(())
        }
    }
    pub(super) struct Owner {
        parent: Hwnd,
        child: Hwnd,
        // Unique allocation used only as a Win32 window-property cookie.
        // Destruction/reuse of HWND cannot preserve the old property.
        cookie: Box<u8>,
        restore_enabled: bool,
    }
    impl Owner {
        fn cookie_ptr(&self) -> *mut c_void {
            (&*self.cookie as *const u8).cast_mut().cast()
        }
        fn current(&self) -> bool {
            identity(self.parent).is_ok()
                && unsafe { GetPropW(self.parent, prop().as_ptr()) } == self.cookie_ptr()
        }
        pub(super) fn capture(parent: &Window) -> Result<Self> {
            let parent = hwnd(parent)?;
            identity(parent)?;
            ensure!(
                unsafe { IsWindowEnabled(parent) } != 0,
                "dialog owner is already disabled"
            );
            ensure!(
                unsafe { GetPropW(parent, prop().as_ptr()) }.is_null(),
                "dialog owner already leased"
            );
            let owner = Self {
                parent,
                child: std::ptr::null_mut(),
                cookie: Box::new(0),
                restore_enabled: false,
            };
            ensure!(
                unsafe { SetPropW(parent, prop().as_ptr(), owner.cookie_ptr()) } != 0,
                "could not tag dialog owner"
            );
            ensure!(owner.current(), "dialog owner identity changed");
            Ok(owner)
        }
        pub(super) fn bind(&mut self, dialog: &Window) -> Result<()> {
            ensure!(self.current(), "dialog owner changed");
            let child = hwnd(dialog)?;
            identity(child)?;
            let existing = unsafe { GetWindow(child, GW_OWNER) };
            ensure!(
                child != self.parent && (existing.is_null() || existing == self.parent),
                "unexpected dialog owner"
            );
            if existing.is_null() {
                write_long(child, GWLP_HWNDPARENT, self.parent as isize)?;
            }
            ensure!(
                unsafe { GetWindow(child, GW_OWNER) } == self.parent,
                "native owner assignment failed"
            );
            let ex = read_long(child, GWL_EXSTYLE)?;
            write_long(child, GWL_EXSTYLE, ex & !WS_EX_APPWINDOW)?;
            // Child is still hidden. Updating its owner/exstyle requires
            // no frame-size change here. Synchronous SWP_FRAMECHANGED
            // could deliver WM_SIZE and reenter the leased GPUI App.
            ensure!(
                self.current()
                    && unsafe { IsWindowEnabled(self.parent) } != 0
                    && unsafe { GetWindow(child, GW_OWNER) } == self.parent,
                "dialog owner changed during setup"
            );
            self.child = child;
            // EnableWindow's return describes previous state, not success.
            // Arm rollback before calling; verify the actual disabled state.
            self.restore_enabled = true;
            unsafe {
                EnableWindow(self.parent, 0);
            }
            ensure!(
                self.current() && unsafe { IsWindowEnabled(self.parent) } == 0,
                "native dialog could not disable its owner"
            );
            Ok(())
        }
    }
    impl Owner {
        pub(super) fn prepare_child_close(&mut self, dialog: &Window) -> bool {
            if !self.current() || hwnd(dialog).ok() != Some(self.child)
                || identity(self.child).is_err()
                || unsafe { GetWindow(self.child, GW_OWNER) } != self.parent
            {
                return false;
            }
            if self.restore_enabled {
                // Re-enable while both HWNDs still exist. Never minimize,
                // change maximized placement, or activate another window.
                unsafe { EnableWindow(self.parent, 1); }
                if !self.current() || unsafe { IsWindowEnabled(self.parent) } == 0 {
                    eprintln!("litshop: cannot restore modal owner before close");
                    return false;
                }
                self.restore_enabled = false;
            }
            // If the closing child still owns the foreground, activate its
            // exact enabled parent while both are live. GPUI's WM_ACTIVATE
            // handler dispatches asynchronously. Do not call activate_window
            // (which also reapplies window placement and simulates Alt).
            if self.current()
                && unsafe { GetForegroundWindow() } == self.child
                && unsafe { IsWindowEnabled(self.parent) } != 0
                && unsafe { IsIconic(self.parent) } == 0
            {
                unsafe { SetActiveWindow(self.parent); }
            }
            true
        }
    }
    pub(super) struct FocusReturn {
        parent: Hwnd,
        child: Hwnd,
    }
    impl FocusReturn {
        pub(super) fn apply(self, window: &Window) {
            // Child may have been destroyed by now. If another app/window
            // took foreground, leave it alone. GPUI activation schedules
            // native placement/focus asynchronously, never reentrantly.
            if hwnd(window).ok() == Some(self.parent)
                && identity(self.child).is_ok()
                && unsafe { GetWindow(self.child, GW_OWNER) } == self.parent
                && unsafe { GetForegroundWindow() } == self.child
                && unsafe { IsWindowEnabled(self.parent) } != 0
            {
                window.activate_window();
            }
        }
    }
    impl Owner {
        pub(super) fn release(&mut self, restore_focus: bool) -> Option<FocusReturn> {
            if !self.current() {
                return None;
            }
            let foreground = restore_focus
                && !self.child.is_null()
                && identity(self.child).is_ok()
                && unsafe { GetWindow(self.child, GW_OWNER) } == self.parent
                && unsafe { GetForegroundWindow() } == self.child;
            if self.restore_enabled {
                unsafe {
                    EnableWindow(self.parent, 1);
                }
                // Verify effect, not EnableWindow's prior-state return.
                if self.current() && unsafe { IsWindowEnabled(self.parent) } == 0 {
                    unsafe {
                        EnableWindow(self.parent, 1);
                    }
                }
                if self.current() && unsafe { IsWindowEnabled(self.parent) } == 0 {
                    // Keep the generation cookie for Drop's last retry; no
                    // claim that native re-enable succeeded on this failure.
                    eprintln!("litshop: owned dialog could not re-enable its owner");
                    return None;
                }
                self.restore_enabled = false;
            }
            if self.current() {
                unsafe {
                    RemovePropW(self.parent, prop().as_ptr());
                }
                if foreground && unsafe { IsWindowEnabled(self.parent) } != 0 {
                    return Some(FocusReturn {
                        parent: self.parent,
                        child: self.child,
                    });
                }
            }
            None
        }
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.release(false);
            // Should Win32 refuse even the fallback attempts, remove the
            // cookie only while still ours: it must not outlive the allocation.
            // The native restoration failure was explicitly logged above.
            if self.current() {
                unsafe {
                    RemovePropW(self.parent, prop().as_ptr());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_spec_rejects_invalid_dimensions() {
        assert!(
            DialogSpec::new("Title", 640., 480.)
                .min_size(420., 320.)
                .validate()
                .is_ok()
        );
        for (w, h) in [(0., 500.), (f32::NAN, 300.), (10000., 500.)] {
            assert!(DialogSpec::new("Title", w, h).validate().is_err());
        }
        assert!(
            DialogSpec::new("Title", 600., 400.)
                .min_size(700., 300.)
                .validate()
                .is_err()
        );
    }
    #[test]
    fn owned_dialog_centres_on_owner_not_monitor_and_clamps_all_edges(){
        let screen=Bounds{origin:point(px(-1600.),px(0.)),size:size(px(1600.),px(900.))};
        let owner=Bounds{origin:point(px(-1300.),px(100.)),size:size(px(900.),px(660.))};
        let spec=DialogSpec::new("Settings",600.,400.);
        let b=owner_dialog_bounds(owner.clone(),screen.clone(),&spec);
        assert_eq!(b.center(),owner.center());
        let picker=owner_dialog_bounds(owner.clone(),screen.clone(),&spec.clone().under_titlebar());
        assert_eq!(picker.origin.y,px(134.));
        let edge=Bounds{origin:point(px(-230.),px(780.)),size:size(px(200.),px(100.))};
        let b=owner_dialog_bounds(edge,screen.clone(),&spec);
        assert_eq!(b.origin,point(px(-600.),px(500.)));
        let full=owner_dialog_bounds(owner,screen.clone(),&DialogSpec::new("Large",1900.,1200.));
        assert_eq!(full,screen);
    }
    #[test]
    fn only_actual_parent_or_child_removal_ends_generation() {
        let a = Binding {
            parent: 1,
            generation: 1,
        };
        let b = Binding {
            parent: 3,
            generation: 2,
        };
        let opening = Binding {
            parent: 5,
            generation: 3,
        };
        let entries = [(a, Some(2)), (b, Some(4)), (opening, None)];
        assert!(closing_bindings(entries, &HashSet::from([1, 2, 3, 4, 5, 6])).is_empty());
        assert_eq!(
            closing_bindings(entries, &HashSet::from([1, 3, 4, 5, 6])),
            vec![a]
        );
        assert_eq!(
            closing_bindings(entries, &HashSet::from([1, 2, 4, 5, 6])),
            vec![b]
        );
        assert_eq!(
            closing_bindings(entries, &HashSet::from([1, 2, 3, 4, 6])),
            vec![opening]
        );
    }
    #[test]
    fn recycled_window_id_cannot_match_stale_generation() {
        assert_ne!(
            Binding {
                parent: 3,
                generation: 1
            },
            Binding {
                parent: 3,
                generation: 2
            }
        );
        assert_ne!(
            Binding {
                parent: 3,
                generation: 1
            },
            Binding {
                parent: 4,
                generation: 1
            }
        );
    }
}
