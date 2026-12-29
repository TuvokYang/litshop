//! Windows UIA one-shot helper. Rooted strictly at the exact foreground
//! top-level HWND. No desktop enumeration, input injection, ValuePattern,
//! TextPattern, browser cookies, screenshots, clipboard, or cross-window calls.
use super::*;
use anyhow::{anyhow, bail, Context};
use std::{
    ffi::c_void,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null_mut,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, HWND, POINT, RECT, WAIT_TIMEOUT},
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        Security::{
            EqualSid, GetTokenInformation, IsValidSid, TokenIntegrityLevel, TokenSessionId,
            TokenUser, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            Threading::{
                GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
                WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
                IUIAutomationTreeWalker, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
                UIA_EditControlTypeId, UIA_HeaderControlTypeId, UIA_HeaderItemControlTypeId,
                UIA_TextControlTypeId, UIA_WindowControlTypeId,
            },
            WindowsAndMessaging::{
                GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, IsChild, IsWindow, IsWindowVisible, WindowFromPoint,
                GA_ROOT,
            },
        },
    },
};
const MAX_NODES: usize = 256;
const MAX_DEPTH: usize = 32;
const WORKER_DEADLINE: Duration = Duration::from_secs(8);
const OWNER_DEADLINE: Duration = Duration::from_secs(60);
const CREATE_NO_WINDOW: u32 = 0x08000000;

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
struct Apartment;
impl Apartment {
    fn enter() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
struct AutoChild(Child);
impl Drop for AutoChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn from_rect(r: RECT) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}
fn hwnd(target: &WindowIdentity) -> HWND {
    HWND(target.hwnd as *mut c_void)
}
fn token(process: HANDLE) -> Result<Process> {
    let mut h = HANDLE::default();
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut h)?;
    }
    Ok(Process(h))
}
fn token_data(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<usize>> {
    let mut length = 0u32;
    unsafe {
        let _ = GetTokenInformation(token, class, None, 0, &mut length);
    }
    ensure!(
        length > 0 && length <= 4096,
        "token information unavailable"
    );
    let bytes = length;
    let mut aligned = vec![0usize; (length as usize).div_ceil(std::mem::size_of::<usize>())];
    unsafe {
        GetTokenInformation(
            token,
            class,
            Some(aligned.as_mut_ptr().cast()),
            bytes,
            &mut length,
        )?;
    }
    ensure!(length <= bytes, "token information changed");
    Ok(aligned)
}
/// Compare local security identity only. Never retain or disclose token contents.
fn same_user_session_integrity(target: HANDLE) -> Result<()> {
    let own = token(unsafe { GetCurrentProcess() })?;
    let target = token(target)?;
    let own_user = token_data(own.0, TokenUser)?;
    let target_user = token_data(target.0, TokenUser)?;
    let own_integrity = token_data(own.0, TokenIntegrityLevel)?;
    let target_integrity = token_data(target.0, TokenIntegrityLevel)?;
    let own_session = token_data(own.0, TokenSessionId)?;
    let target_session = token_data(target.0, TokenSessionId)?;
    ensure!(
        own_user.len() * std::mem::size_of::<usize>() >= std::mem::size_of::<TOKEN_USER>()
            && target_user.len() * std::mem::size_of::<usize>()
                >= std::mem::size_of::<TOKEN_USER>()
            && own_integrity.len() * std::mem::size_of::<usize>()
                >= std::mem::size_of::<TOKEN_MANDATORY_LABEL>()
            && target_integrity.len() * std::mem::size_of::<usize>()
                >= std::mem::size_of::<TOKEN_MANDATORY_LABEL>(),
        "invalid security identity"
    );
    unsafe {
        let a = (&*own_user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let b = (&*target_user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let ia = (&*own_integrity.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
            .Label
            .Sid;
        let ib = (&*target_integrity.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
            .Label
            .Sid;
        ensure!(
            IsValidSid(a).as_bool()
                && IsValidSid(b).as_bool()
                && IsValidSid(ia).as_bool()
                && IsValidSid(ib).as_bool()
                && EqualSid(a, b).is_ok()
                && EqualSid(ia, ib).is_ok()
                && *own_session.as_ptr().cast::<u32>() == *target_session.as_ptr().cast::<u32>(),
            "cross-user/session/integrity window denied"
        );
    }
    Ok(())
}
fn identity(h: HWND) -> Result<(WindowIdentity, Process)> {
    ensure!(!h.0.is_null(), "no owner-selected window");
    unsafe {
        ensure!(
            h == GetForegroundWindow()
                && h == GetAncestor(h, GA_ROOT)
                && IsWindow(Some(h)).as_bool()
                && IsWindowVisible(h).as_bool(),
            "window must be the visible foreground top-level selection"
        );
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4)?;
        ensure!(cloaked == 0, "selected window is cloaked");
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(h, Some(&mut pid));
        ensure!(pid != 0 && tid != 0, "selected window process absent");
        let process = Process(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?);
        ensure!(
            WaitForSingleObject(process.0, 0) == WAIT_TIMEOUT,
            "selected window process exited"
        );
        same_user_session_integrity(process.0)?;
        let (mut creation, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        GetProcessTimes(process.0, &mut creation, &mut exit, &mut kernel, &mut user)?;
        let creation = ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
        let mut title = [0u16; 1025];
        let title_len = GetWindowTextW(h, &mut title);
        let mut class = [0u16; 257];
        let class_len = GetClassNameW(h, &mut class);
        ensure!(
            title_len > 0 && title_len < 1024 && class_len > 0 && class_len < 256,
            "selected window title/class missing or truncated"
        );
        let title = String::from_utf16(&title[..title_len as usize])?;
        let class = String::from_utf16(&class[..class_len as usize])?;
        ensure!(
            safe_label(&title) && safe_label(&class),
            "private or invalid selected window"
        );
        let mut rect = RECT::default();
        GetWindowRect(h, &mut rect)?;
        let rect = from_rect(rect);
        ensure!(rect.valid(), "invalid selected window geometry");
        let mut current_pid = 0;
        ensure!(
            h == GetForegroundWindow()
                && GetWindowThreadProcessId(h, Some(&mut current_pid)) == tid
                && current_pid == pid,
            "selected window changed during identity review"
        );
        Ok((
            WindowIdentity {
                hwnd: h.0 as usize,
                pid,
                tid,
                creation,
                title,
                class,
                rect,
            },
            process,
        ))
    }
}
fn recheck(target: &WindowIdentity) -> Result<()> {
    let (current, _process) = identity(hwnd(target))?;
    ensure!(&current == target, "selected window identity changed");
    Ok(())
}

/// Experimental owner-side initial review. Actual native picker is mandatory
/// before shipping; this API merely captures the already owner-focused window.
pub struct ForegroundReview {
    target: WindowIdentity,
    process: Process,
    deadline: Instant,
}
impl ForegroundReview {
    pub fn prepare_foreground() -> Result<Self> {
        let (target, process) = identity(unsafe { GetForegroundWindow() })?;
        Ok(Self {
            target,
            process,
            deadline: Instant::now() + OWNER_DEADLINE,
        })
    }
    pub fn title(&self) -> &str {
        &self.target.title
    }
    pub fn class(&self) -> &str {
        &self.target.class
    }
    /// Fixed helper path must be validated by future trusted installer and
    /// picker (never accept an Agent-supplied executable or arbitrary HWND).
    /// A window changed by opening the approval dialog is refused unless the
    /// owner manually returns focus to the originally reviewed window.
    pub fn collect(self, approved: bool, installed_worker: &Path) -> Result<StaticLabelReview> {
        ensure!(
            approved && Instant::now() < self.deadline,
            "owner selection denied or expired"
        );
        ensure!(
            unsafe { WaitForSingleObject(self.process.0, 0) } == WAIT_TIMEOUT,
            "selected process exited"
        );
        recheck(&self.target)?;
        let canonical = installed_worker.canonicalize()?;
        ensure!(
            canonical.is_file()
                && canonical
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "invalid installed helper"
        );
        let mut child = AutoChild(
            Command::new(canonical)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let deadline = Instant::now() + WORKER_DEADLINE;
        let request = serde_json::to_vec(&self.target)?;
        ensure!(request.len() < 4096, "window selection exceeds IPC bounds");
        let mut input = child.0.stdin.take().context("worker input missing")?;
        input.write_all(&request)?;
        drop(input);
        let output = child.0.stdout.take().context("worker output missing")?;
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let r = output
                .take((MAX_WIRE + 1) as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            let _ = tx.send(r);
        });
        let result = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        if result.is_err() {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = reader.join();
            bail!("window worker timed out");
        }
        let bytes = result??;
        let _ = reader.join();
        ensure!(bytes.len() <= MAX_WIRE, "window worker oversized response");
        loop {
            if let Some(status) = child.0.try_wait()? {
                ensure!(status.success(), "window worker refused");
                break;
            }
            ensure!(Instant::now() < deadline, "window worker did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        let snapshot: Snapshot = serde_json::from_slice(&bytes)?;
        ensure!(
            snapshot.target == self.target,
            "window worker returned unrelated target"
        );
        recheck(&self.target)?;
        ensure!(
            unsafe { WaitForSingleObject(self.process.0, 0) } == WAIT_TIMEOUT,
            "selected process exited"
        );
        let sha = digest(&snapshot)?;
        Ok(StaticLabelReview {
            snapshot,
            sha,
            deadline: Instant::now() + OWNER_DEADLINE,
        })
    }
}
/// Owner-only immutable disclosure. No native/ACP tool registration, and no
/// method returns data to an Agent until picker/consent/runtime integration.
pub struct StaticLabelReview {
    snapshot: Snapshot,
    sha: String,
    deadline: Instant,
}
impl StaticLabelReview {
    pub fn title(&self) -> &str {
        &self.snapshot.target.title
    }
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.snapshot.labels.iter().map(|l| l.text.as_str())
    }
    pub fn sha256(&self) -> &str {
        &self.sha
    }
    pub fn is_current(&self) -> bool {
        Instant::now() < self.deadline && recheck(&self.snapshot.target).is_ok()
    }
}

// Direct ABI call distinguishes S_OK + null (no child) from a real provider
// failure, rather than treating every error as a safe end of the subtree.
unsafe fn related(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    first: bool,
) -> Result<Option<IUIAutomationElement>> {
    let table = walker.vtable();
    let f = if first {
        table.GetFirstChildElement
    } else {
        table.GetNextSiblingElement
    };
    let mut result = null_mut();
    f(walker.as_raw(), element.as_raw(), &mut result).ok()?;
    if result.is_null() {
        Ok(None)
    } else {
        Ok(Some(IUIAutomationElement::from_raw(result)))
    }
}
fn within_selected_window(hwnd: HWND, rect: &Rect) -> bool {
    if !rect.valid() {
        return false;
    }
    // Conservative native top-level hit tests, only to validate label
    // containment. They are not screenshot or visual occlusion proof.
    let mid_x = ((rect.left as i64 + rect.right as i64) / 2) as i32;
    let mid_y = ((rect.top as i64 + rect.bottom as i64) / 2) as i32;
    [
        (mid_x, mid_y),
        (rect.left, rect.top),
        (rect.right - 1, rect.bottom - 1),
    ]
    .into_iter()
    .all(|(x, y)| unsafe {
        let hit = WindowFromPoint(POINT { x, y });
        !hit.0.is_null() && GetAncestor(hit, GA_ROOT) == hwnd
    })
}
struct Walker<'a> {
    target: &'a WindowIdentity,
    walker: IUIAutomationTreeWalker,
    deadline: Instant,
    nodes: usize,
    labels: Vec<Label>,
}
impl Walker<'_> {
    fn check(&self) -> Result<()> {
        ensure!(Instant::now() < self.deadline, "UIA deadline exceeded");
        recheck(self.target)
    }
    fn visit(&mut self, e: &IUIAutomationElement, depth: usize) -> Result<()> {
        self.check()?;
        self.nodes += 1;
        ensure!(
            self.nodes <= MAX_NODES && depth <= MAX_DEPTH,
            "selected UIA tree exceeds bounds"
        );
        unsafe {
            // Never read name/control values of unrelated provider elements.
            ensure!(
                e.CurrentProcessId()? == i32::try_from(self.target.pid)?,
                "cross-process accessibility element denied"
            );
            let native = e.CurrentNativeWindowHandle()?;
            let root = hwnd(self.target);
            ensure!(
                native.0.is_null() || native == root || IsChild(root, native).as_bool(),
                "cross-window accessibility element denied"
            );
            ensure!(
                !e.CurrentIsPassword()?.as_bool(),
                "password accessibility element denied"
            );
            let role = e.CurrentControlType()?;
            // Reject the entire snapshot if any document/edit/combobox node
            // exists, even if offscreen. No live arbitrary application data.
            ensure!(
                role != UIA_EditControlTypeId
                    && role != UIA_DocumentControlTypeId
                    && role != UIA_ComboBoxControlTypeId,
                "editable/document accessibility subtree denied"
            );
            let visible = !e.CurrentIsOffscreen()?.as_bool();
            if visible
                && (role == UIA_TextControlTypeId
                    || role == UIA_HeaderControlTypeId
                    || role == UIA_HeaderItemControlTypeId)
            {
                let rect = from_rect(e.CurrentBoundingRectangle()?);
                if self.target.rect.contains(&rect) && within_selected_window(root, &rect) {
                    ensure!(
                        !e.CurrentIsKeyboardFocusable()?.as_bool()
                            && e.CurrentIsContentElement()?.as_bool(),
                        "interactive accessibility label denied"
                    );
                    let bstr = e.CurrentName()?;
                    ensure!(
                        bstr.len() <= MAX_LABEL_BYTES,
                        "accessible label exceeds limit"
                    );
                    let name = String::from_utf16(&bstr)?;
                    if !name.trim().is_empty() {
                        ensure!(
                            safe_label(&name),
                            "credential-like or ambiguous static label"
                        );
                        self.labels.push(Label { text: name, rect });
                        ensure!(
                            self.labels.len() <= MAX_LABELS
                                && self.labels.iter().map(|l| l.text.len()).sum::<usize>()
                                    <= MAX_TEXT_BYTES,
                            "static label budget exceeded"
                        );
                    }
                }
            }
            let mut child = related(&self.walker, e, true)?;
            while let Some(element) = child {
                self.visit(&element, depth + 1)?;
                self.check()?;
                child = related(&self.walker, &element, false)?;
            }
        }
        Ok(())
    }
}
fn capture(target: &WindowIdentity) -> Result<Snapshot> {
    let deadline = Instant::now() + WORKER_DEADLINE;
    let (current, process) = identity(hwnd(target))?;
    ensure!(&current == target, "selected window identity mismatch");
    let _com = Apartment::enter()?;
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let automation2: IUIAutomation2 = automation.cast()?;
        automation2.SetAutoSetFocus(false)?;
        automation2.SetConnectionTimeout(500)?;
        automation2.SetTransactionTimeout(500)?;
        let root = automation.ElementFromHandle(hwnd(target))?;
        ensure!(
            root.CurrentNativeWindowHandle()? == hwnd(target)
                && root.CurrentProcessId()? == i32::try_from(target.pid)?
                && root.CurrentControlType()? == UIA_WindowControlTypeId,
            "UIA root is not the exact selected window"
        );
        let mut walker = Walker {
            target,
            walker: automation.RawViewWalker()?,
            deadline,
            nodes: 0,
            labels: Vec::new(),
        };
        walker.visit(&root, 0)?;
        walker.check()?;
        let again = automation.ElementFromHandle(hwnd(target))?;
        ensure!(
            automation.CompareElements(&root, &again)?.as_bool(),
            "UIA root changed during capture"
        );
        ensure!(
            WaitForSingleObject(process.0, 0) == WAIT_TIMEOUT,
            "selected process exited"
        );
        recheck(target)?;
        let result = Snapshot {
            target: target.clone(),
            labels: walker.labels,
        };
        validate(&result)?;
        Ok(result)
    }
}
/// One bounded request on stdin. Called only by separate prototype worker.
pub fn run_worker() -> Result<()> {
    let mut request = Vec::new();
    std::io::stdin()
        .lock()
        .take(4097)
        .read_to_end(&mut request)?;
    ensure!(request.len() <= 4096, "worker request exceeded limit");
    let target: WindowIdentity =
        serde_json::from_slice(&request).map_err(|_| anyhow!("invalid window identity"))?;
    let snapshot = capture(&target)?;
    std::io::stdout()
        .lock()
        .write_all(&serde_json::to_vec(&snapshot)?)?;
    Ok(())
}
