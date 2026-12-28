//! Windows lowbox process launcher for untrusted plugin code.
//! Every setup/verification failure terminates before the suspended child is
//! resumed. No ordinary-process fallback in strict mode.
#![cfg(windows)]
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{c_void, OsStr, OsString},
    fs::{self, File},
    io,
    mem::{size_of, ManuallyDrop},
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::FromRawHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, LocalFree, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE,
    },
    Security::{
        Authorization::{
            BuildTrusteeWithSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
            EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT,
        },
        EqualSid, FreeSid, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile},
        TokenAppContainerSid, TokenCapabilities, TokenIsAppContainer, ACL,
        DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
        SECURITY_CAPABILITIES, TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP,
            JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
            JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
            JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
            JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        },
        Pipes::CreatePipe,
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
            OpenProcessToken, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
            EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            STARTF_USESTDHANDLES, STARTUPINFOEXW,
        },
    },
};
fn wide(s: impl AsRef<OsStr>) -> Result<Vec<u16>> {
    let mut v = s.as_ref().encode_wide().collect::<Vec<_>>();
    ensure!(
        !v.contains(&0),
        "embedded NUL in Windows launch path or environment"
    );
    v.push(0);
    Ok(v)
}
fn check(ok: i32, context: &str) -> Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error()).with_context(|| context.to_owned())
    } else {
        Ok(())
    }
}
struct Handle(HANDLE);
impl Handle {
    fn new(h: HANDLE) -> Result<Self> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error().into())
        } else {
            Ok(Self(h))
        }
    }
    fn raw(&self) -> HANDLE {
        self.0
    }
    fn into_file(self) -> File {
        let this = ManuallyDrop::new(self);
        // SAFETY: owns a unique valid anonymous pipe handle transferred to File.
        unsafe { File::from_raw_handle(this.0) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
struct LocalMem(*mut c_void);
impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}
struct Profile {
    name: Vec<u16>,
    sid: PSID,
}
impl Profile {
    fn create(stage: &Path) -> Result<Self> {
        // Unique invocation path from OS-backed tempfile; never reuse profile
        // names (and therefore never inherit an old network exemption).
        let digest = Sha256::digest(stage.as_os_str().as_encoded_bytes());
        let suffix = digest[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let name = wide(format!("litshop.Plugin.{suffix}"))?;
        let display = wide("litshop isolated plugin")?;
        let description = wide("Ephemeral plugin runtime; no network capabilities")?;
        let mut sid: PSID = null_mut();
        let status = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                display.as_ptr(),
                description.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if status != 0 || sid.is_null() {
            if !sid.is_null() {
                unsafe { FreeSid(sid) };
            }
            bail!("Windows AppContainer profile creation refused (HRESULT {status:#x})");
        }
        Ok(Self { name, sid })
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.sid);
            let result = DeleteAppContainerProfile(self.name.as_ptr());
            if result != 0 {
                eprintln!("Ephemeral AppContainer profile cleanup failed ({result:#x}); profile is not reused.");
            }
        }
    }
}
fn checked_stage(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && !m.file_type().is_symlink()
            && (m.is_file() || m.is_dir()),
        "sandbox staging path contains reparse/special file"
    );
    Ok(())
}
fn allow_read_execute(path: &Path, sid: PSID) -> Result<()> {
    checked_stage(path)?;
    let name = wide(path)?;
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let code = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    let _desc = LocalMem(descriptor.cast());
    if code != 0 {
        bail!(
            "read sandbox staging ACL: {}",
            io::Error::from_raw_os_error(code as i32)
        )
    }
    ensure!(
        !dacl.is_null(),
        "sandbox staging must have a restrictive DACL"
    );
    let mut entry = EXPLICIT_ACCESS_W::default();
    // Explicit single-file ACE. Do not grant write/delete/owner/ACL permission.
    // Every private directory/file is granted separately; original node install
    // and actual library directories are never modified.
    entry.grfAccessPermissions = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
    entry.grfAccessMode = GRANT_ACCESS;
    entry.grfInheritance = 0;
    unsafe { BuildTrusteeWithSidW(&mut entry.Trustee, sid) };
    let mut acl: *mut ACL = null_mut();
    let code = unsafe { SetEntriesInAclW(1, &entry, dacl, &mut acl) };
    let _acl = LocalMem(acl.cast());
    if code != 0 || acl.is_null() {
        bail!(
            "construct sandbox staging ACL: {}",
            io::Error::from_raw_os_error(code as i32)
        )
    }
    let code = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    if code != 0 {
        bail!(
            "grant AppContainer read/execute to private staging: {}",
            io::Error::from_raw_os_error(code as i32)
        )
    }
    Ok(())
}
fn grant_tree(path: &Path, sid: PSID) -> Result<()> {
    checked_stage(path)?;
    allow_read_execute(path, sid)?;
    if path.is_dir() {
        for e in fs::read_dir(path)? {
            grant_tree(&e?.path(), sid)?;
        }
    }
    Ok(())
}
fn pipe() -> Result<(Handle, Handle)> {
    let mut read = null_mut();
    let mut write = null_mut();
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    check(
        unsafe { CreatePipe(&mut read, &mut write, &attrs, 0) },
        "create private worker pipe",
    )?;
    Ok((Handle::new(read)?, Handle::new(write)?))
}
fn non_inherited(h: &Handle) -> Result<()> {
    check(
        unsafe { SetHandleInformation(h.raw(), HANDLE_FLAG_INHERIT, 0) },
        "restrict parent pipe inheritance",
    )
}
struct AttributeList {
    _buf: Vec<usize>,
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
}
impl AttributeList {
    fn new(count: u32) -> Result<Self> {
        let mut bytes = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) };
        ensure!(
            bytes > 0 && bytes < 1024 * 1024,
            "invalid process attribute list size"
        );
        let words = (bytes + size_of::<usize>() - 1) / size_of::<usize>();
        let mut buf = vec![0usize; words];
        let ptr = buf.as_mut_ptr().cast();
        check(
            unsafe { InitializeProcThreadAttributeList(ptr, count, 0, &mut bytes) },
            "initialize Windows process attributes",
        )?;
        Ok(Self { _buf: buf, ptr })
    }
    fn set<T>(&self, attr: u32, value: &T) -> Result<()> {
        check(
            unsafe {
                UpdateProcThreadAttribute(
                    self.ptr,
                    0,
                    attr as usize,
                    (value as *const T).cast(),
                    size_of::<T>(),
                    null_mut(),
                    null(),
                )
            },
            "apply mandatory process isolation attribute",
        )
    }
}
impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr) };
    }
}
fn job() -> Result<Handle> {
    let job = Handle::new(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_JOB_MEMORY;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    info.ProcessMemoryLimit = 512 * 1024 * 1024;
    info.JobMemoryLimit = 512 * 1024 * 1024;
    check(
        unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        },
        "configure mandatory worker Job Object",
    )?;
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS,
    };
    check(
        unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        },
        "configure worker UI restrictions",
    )?;
    Ok(job)
}
fn verify_token(process: &Handle, profile: &Profile) -> Result<()> {
    let mut token = null_mut();
    check(
        unsafe { OpenProcessToken(process.raw(), TOKEN_QUERY, &mut token) },
        "query suspended worker token",
    )?;
    let token = Handle::new(token)?;
    let mut cb = 0u32;
    let mut actual = 0u32;
    check(
        unsafe {
            GetTokenInformation(
                token.raw(),
                TokenIsAppContainer,
                (&mut actual as *mut u32).cast(),
                size_of::<u32>() as u32,
                &mut cb,
            )
        },
        "verify suspended worker is AppContainer",
    )?;
    ensure!(actual != 0, "suspended process is not AppContainer");
    cb = 0;
    unsafe { GetTokenInformation(token.raw(), TokenAppContainerSid, null_mut(), 0, &mut cb) };
    ensure!(
        cb >= size_of::<TOKEN_APPCONTAINER_INFORMATION>() as u32 && cb < 64 * 1024,
        "invalid AppContainer SID token information"
    );
    let mut sid_data = vec![0usize; (cb as usize + size_of::<usize>() - 1) / size_of::<usize>()];
    check(
        unsafe {
            GetTokenInformation(
                token.raw(),
                TokenAppContainerSid,
                sid_data.as_mut_ptr().cast(),
                cb,
                &mut cb,
            )
        },
        "read AppContainer token SID",
    )?;
    let info = unsafe { &*(sid_data.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()) };
    ensure!(
        !info.TokenAppContainer.is_null()
            && unsafe { EqualSid(info.TokenAppContainer, profile.sid) } != 0,
        "wrong AppContainer SID"
    );
    cb = 0;
    unsafe { GetTokenInformation(token.raw(), TokenCapabilities, null_mut(), 0, &mut cb) };
    ensure!(
        cb >= 4 && cb < 64 * 1024,
        "invalid AppContainer capability info"
    );
    let mut cap_data = vec![0usize; (cb as usize + size_of::<usize>() - 1) / size_of::<usize>()];
    check(
        unsafe {
            GetTokenInformation(
                token.raw(),
                TokenCapabilities,
                cap_data.as_mut_ptr().cast(),
                cb,
                &mut cb,
            )
        },
        "verify no AppContainer capabilities granted",
    )?;
    // TOKEN_GROUPS begins with GroupCount. First field valid even for a count
    // of zero, avoiding dereferencing a trailing flexible array.
    let count = unsafe { *(cap_data.as_ptr().cast::<u32>()) };
    ensure!(
        count == 0,
        "AppContainer token unexpectedly includes capabilities"
    );
    Ok(())
}
/// Windows quoting algorithm of CommandLineToArgvW/CRT: double backslashes
/// preceding quotes or the closing quote, preserving non-ASCII UTF-16.
fn quote_arg(arg: &OsStr, out: &mut Vec<u16>) -> Result<()> {
    let raw = arg.encode_wide().collect::<Vec<_>>();
    ensure!(!raw.contains(&0), "NUL in child command argument");
    out.push(b'"' as u16);
    let mut slashes = 0;
    for c in raw {
        if c == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if c == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    Ok(())
}
fn environment(stage: &Path) -> Result<Vec<u16>> {
    // No inherited credentials, NODE_OPTIONS, proxies, PATH or home. Windows
    // system loader may require only the actual system root.
    let root = std::env::var_os("SystemRoot").context("SystemRoot unavailable")?;
    let mut block = Vec::new();
    let pairs = [
        ("SystemRoot", root.clone()),
        ("TEMP", stage.as_os_str().to_owned()),
        ("TMP", stage.as_os_str().to_owned()),
        ("WINDIR", root),
    ];
    for (key, value) in pairs {
        let mut kv = OsString::from(format!("{key}="));
        kv.push(value);
        block.extend(wide(kv)?);
    }
    block.push(0);
    Ok(block)
}
pub(crate) struct SandboxedChild {
    process: Handle,
    job: Handle,
    _profile: Profile,
}
impl SandboxedChild {
    pub fn stop(&mut self) {
        unsafe {
            let _ = TerminateJobObject(self.job.raw(), 1);
            let _ = TerminateProcess(self.process.raw(), 1);
            let _ = WaitForSingleObject(self.process.raw(), 5000);
        }
    }
}
impl Drop for SandboxedChild {
    fn drop(&mut self) {
        self.stop()
    }
}
/// Returns the mandatory isolated worker and the *parent* ends of private
/// stdin/stdout/stderr pipes. Never resumes an unverified or unjobbed child.
pub(crate) fn spawn(
    node: &Path,
    worker: &Path,
    plugin: &Path,
    stage: &Path,
) -> Result<(SandboxedChild, File, File, File)> {
    let stage = fs::canonicalize(stage)?;
    ensure!(
        worker.starts_with(&stage) || fs::canonicalize(worker)?.starts_with(&stage),
        "worker escaped private stage"
    );
    ensure!(
        plugin.starts_with(&stage) || fs::canonicalize(plugin)?.starts_with(&stage),
        "plugin escaped private stage"
    );
    checked_stage(&stage)?;
    let private_node = stage.join("lit-node-runtime.exe");
    let metadata = fs::metadata(node)?;
    ensure!(
        metadata.is_file() && metadata.len() <= 256 * 1024 * 1024,
        "invalid Node runtime file"
    );
    fs::copy(node, &private_node).context("copy Node runtime into private sandbox stage")?;
    let profile = Profile::create(&stage)?;
    grant_tree(&stage, profile.sid)?;
    let job = job()?;
    let (child_stdin, parent_stdin) = pipe()?;
    let (parent_stdout, child_stdout) = pipe()?;
    let (parent_stderr, child_stderr) = pipe()?;
    for h in [&parent_stdin, &parent_stdout, &parent_stderr] {
        non_inherited(h)?;
    }
    let attributes = AttributeList::new(2)?;
    let caps = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let handles = [child_stdin.raw(), child_stdout.raw(), child_stderr.raw()];
    attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &caps)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.ptr;
    let mut argv = vec![
        private_node.as_os_str().to_owned(),
        OsString::from("--permission"),
        OsString::from(format!("--allow-fs-read={}", worker.display())),
        OsString::from(format!("--allow-fs-read={}", plugin.display())),
        OsString::from("--max-old-space-size=128"),
        worker.as_os_str().to_owned(),
    ];
    let mut cmdline = vec![];
    for (i, arg) in argv.drain(..).enumerate() {
        if i > 0 {
            cmdline.push(b' ' as u16)
        }
        quote_arg(&arg, &mut cmdline)?;
    }
    cmdline.push(0);
    let application = wide(&private_node)?;
    let current = wide(&stage)?;
    let env = environment(&stage)?;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    check(
        unsafe {
            CreateProcessW(
                application.as_ptr(),
                cmdline.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT,
                env.as_ptr().cast(),
                current.as_ptr(),
                &startup.StartupInfo,
                &mut pi,
            )
        },
        "create suspended Windows AppContainer worker (no fallback)",
    )?;
    let process = Handle::new(pi.hProcess)?;
    let thread = Handle::new(pi.hThread)?;
    // Cleanup guard kills even if token or job validation below fails.
    struct SuspendedProcess<'a> {
        process: &'a Handle,
        armed: bool,
    }
    impl Drop for SuspendedProcess<'_> {
        fn drop(&mut self) {
            if self.armed {
                unsafe {
                    let _ = TerminateProcess(self.process.raw(), 1);
                    let _ = WaitForSingleObject(self.process.raw(), 5000);
                }
            }
        }
    }
    let mut suspended = SuspendedProcess {
        process: &process,
        armed: true,
    };
    verify_token(&process, &profile)?;
    check(
        unsafe { AssignProcessToJobObject(job.raw(), process.raw()) },
        "assign suspended worker to mandatory Job (no breakaway)",
    )?;
    let mut in_job = 0i32;
    check(
        unsafe { IsProcessInJob(process.raw(), job.raw(), &mut in_job) },
        "verify worker Job membership",
    )?;
    ensure!(in_job != 0, "worker not in required Job");
    drop(child_stdin);
    drop(child_stdout);
    drop(child_stderr);
    let resumed = unsafe { ResumeThread(thread.raw()) };
    ensure!(
        resumed == 1,
        "worker resume failed or unexpected suspend count"
    );
    suspended.armed = false;
    drop(suspended);
    drop(thread);
    Ok((
        SandboxedChild {
            process,
            job,
            _profile: profile,
        },
        parent_stdin.into_file(),
        parent_stdout.into_file(),
        parent_stderr.into_file(),
    ))
}
