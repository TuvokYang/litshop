//! Owner-reviewed, offline-first Microsoft MXC project execution.
//! This crate is a separate native runtime component, not an ACP tool or a
//! shell API. The default build has no execution backend. The optional runtime
//! uses the official pinned SDK for a fixed synthetic native diagnostic.
//! Production workload admission remains held on all backends.
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    net::IpAddr,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use uuid::Uuid;

pub const MXC_SDK_VERSION: &str = "1.3.0";
pub const MXC_SDK_SHA256: &str = "1b9508c18a318faae087d16f71a58136308078dd9ea6a381236958b72fd5fba4";
pub const MXC_CONTRACT: &str = "1.0.0";
const MAX_PROGRAM_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_INPUT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_INPUTS: usize = 64;
const MAX_ARGS: usize = 128;
const MAX_ARG_BYTES: usize = 8192;
const MAX_COMMAND_BYTES: usize = 24 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Bubblewrap,
    ProcessContainer,
}
// The legacy self-test checks direct networking and the child process
// environment, not every mediated host-service or persistent registry path.
// Upstream open Windows issues #1930 and #1670 must be resolved and the
// exact native backend independently accepted before admitting workloads.
// This is deliberately separate from backend capability discovery.
pub const WINDOWS_PSEC_SECURITY_HOLD: &str =
    "Windows PSEC execution held pending host-mediated network and credential-isolation acceptance";
pub const LINUX_NATIVE_ACCEPTANCE_HOLD: &str =
    "Linux MXC execution held pending native containment acceptance";
#[cfg(any(feature = "runtime", test))]
fn workload_backend_accepted(_backend: Backend) -> bool {
    // A single legacy canary probe neither proves containment for arbitrary
    // workloads nor demonstrates process-tree termination or mediated network
    // isolation. Hold admission in this source checkpoint; no runtime flag,
    // environment variable or caller-authored report can lift it.
    false
}
#[cfg(feature = "runtime")]
fn workload_hold_reason(backend: Backend) -> &'static str {
    match backend {
        Backend::Bubblewrap => LINUX_NATIVE_ACCEPTANCE_HOLD,
        Backend::ProcessContainer => WINDOWS_PSEC_SECURITY_HOLD,
    }
}
impl Backend {
    pub fn host() -> Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self::Bubblewrap);
        #[cfg(windows)]
        return Ok(Self::ProcessContainer);
        #[allow(unreachable_code)]
        Err(anyhow::anyhow!(
            "MXC project execution is not verified on this host platform"
        ))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum NetworkIntent {
    Denied,
    /// Host review can represent a single direct public TCP destination.
    /// Alpha implementation refuses execution of this mode until the
    /// selected backend has an actually verified allowlist enforcement path.
    DirectTcp {
        address: IpAddr,
        port: u16,
    },
}
impl Default for NetworkIntent {
    fn default() -> Self {
        Self::Denied
    }
}
impl NetworkIntent {
    fn validate(&self) -> Result<()> {
        if let Self::DirectTcp { address, port } = self {
            ensure!(*port > 0, "invalid destination TCP port");
            let public = match address {
                IpAddr::V4(a) => {
                    !(a.is_private()
                        || a.is_loopback()
                        || a.is_link_local()
                        || a.is_multicast()
                        || a.is_unspecified()
                        || a.is_broadcast()
                        || a.is_documentation()
                        || a.octets()[0] == 0
                        || a.octets()[0] >= 240
                        || (a.octets()[0] == 100 && (64..=127).contains(&a.octets()[1])))
                }
                IpAddr::V6(a) => {
                    !(a.is_loopback()
                        || a.is_unspecified()
                        || a.is_multicast()
                        || a.is_unique_local()
                        || a.is_unicast_link_local()
                        || a.to_ipv4_mapped().is_some())
                        && a.segments()[0] & 0xe000 == 0x2000
                }
            };
            ensure!(
                public,
                "only one explicit public IP destination is reviewable"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity(u64, u64);
#[cfg(unix)]
fn identity(meta: &Metadata, _file: Option<&File>) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    Ok(Identity(meta.dev(), meta.ino()))
}
#[cfg(windows)]
fn identity(_meta: &Metadata, file: Option<&File>) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let file = file.context("Windows identity requires open handle")?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0,
        "Windows identity query failed: {}",
        std::io::Error::last_os_error()
    );
    Ok(Identity(
        info.dwVolumeSerialNumber as u64,
        ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    ))
}
#[cfg(not(any(unix, windows)))]
fn identity(_: &Metadata, _: Option<&File>) -> Result<Identity> {
    bail!("file identity unavailable")
}
fn safe_metadata(path: &Path) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.file_type().is_symlink(), "symlink path rejected");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Windows reparse path rejected"
        );
    }
    Ok(meta)
}
fn checked_path(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir)),
        "absolute normalized path required"
    );
    for ancestor in path.ancestors().filter(|p| p.has_root()) {
        safe_metadata(ancestor)?;
    }
    let canonical = path.canonicalize()?;
    // Windows canonicalization uses a verbatim prefix; all policy and
    // command-line paths use that one reviewed canonical representation.
    for ancestor in canonical.ancestors().filter(|p| p.has_root()) {
        safe_metadata(ancestor)?;
    }
    Ok(canonical)
}
fn open_checked(path: &Path, dir: bool) -> Result<(File, Metadata)> {
    let before = safe_metadata(path)?;
    ensure!(
        if dir {
            before.is_dir()
        } else {
            before.is_file()
        },
        "unexpected file type"
    );
    #[cfg(target_os = "linux")]
    let file = {
        use std::os::unix::{
            ffi::OsStrExt,
            io::{AsRawFd, FromRawFd},
        };
        // Resolve the complete absolute path relative to a pinned root fd;
        // O_NOFOLLOW alone protects only the last component.
        let root = File::open("/")?;
        let relative = path
            .strip_prefix("/")
            .context("absolute Linux path required")?;
        let c = std::ffi::CString::new(if relative.as_os_str().is_empty() {
            b".".to_vec()
        } else {
            relative.as_os_str().as_bytes().to_vec()
        })?;
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
        const RESOLVE_NO_SYMLINKS: u64 = 0x04;
        const RESOLVE_BENEATH: u64 = 0x08;
        let how = OpenHow {
            flags: (libc::O_RDONLY
                | libc::O_CLOEXEC
                | libc::O_NOFOLLOW
                | if dir { libc::O_DIRECTORY } else { 0 }) as u64,
            mode: 0,
            resolve: RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                c.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        ensure!(
            fd >= 0,
            "Linux no-symlink openat2 required: {}",
            std::io::Error::last_os_error()
        );
        unsafe { File::from_raw_fd(fd as i32) }
    };
    #[cfg(not(target_os = "linux"))]
    let file = {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };
            options.custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 },
            );
            // Pin the exact Windows filename/directory against ordinary
            // replacement while held. Directory children remain writable.
            options.share_mode(if dir {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            } else {
                FILE_SHARE_READ
            });
        }
        options.open(path)?
    };
    let meta = file.metadata()?;
    ensure!(
        if dir { meta.is_dir() } else { meta.is_file() },
        "opened identity type changed"
    );
    #[cfg(unix)]
    ensure!(
        identity(&before, None)? == identity(&meta, Some(&file))?,
        "file identity changed"
    );
    // Repeat pathname metadata after opening. On Windows reparse-point
    // handles are never followed by this helper.
    let after = safe_metadata(path)?;
    ensure!(before.len() == after.len(), "file changed during open");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        let mut options = OpenOptions::new();
        options.read(true);
        options.custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 },
        );
        options.share_mode(if dir {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        });
        let second = options.open(path)?;
        ensure!(
            identity(&meta, Some(&file))? == identity(&second.metadata()?, Some(&second))?,
            "Windows path identity changed"
        );
    }
    Ok((file, meta))
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Directory {
    path: PathBuf,
    id: Identity,
    #[cfg(target_os = "linux")]
    mount_id: u64,
}
impl Directory {
    fn review(path: &Path) -> Result<Self> {
        let path = checked_path(path)?;
        let (file, meta) = open_checked(&path, true)?;
        Ok(Self {
            #[cfg(target_os = "linux")]
            mount_id: linux_mount_id(&path)?,
            path,
            id: identity(&meta, Some(&file))?,
        })
    }
    fn reverify(&self) -> Result<()> {
        ensure!(
            Self::review(&self.path)? == *self,
            "reviewed directory identity changed"
        );
        Ok(())
    }
    #[cfg(feature = "runtime")]
    fn pin(&self) -> Result<File> {
        self.reverify()?;
        let (handle, meta) = open_checked(&self.path, true)?;
        ensure!(
            identity(&meta, Some(&handle))? == self.id,
            "reviewed directory changed while pinning"
        );
        self.reverify()?;
        Ok(handle)
    }
}
#[cfg(target_os = "linux")]
fn linux_mount_id(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut out: libc::statx = unsafe { std::mem::zeroed() };
    ensure!(
        unsafe {
            libc::statx(
                libc::AT_FDCWD,
                c.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
                libc::STATX_MNT_ID,
                &mut out,
            )
        } == 0,
        "cannot verify Linux mount identity: {}",
        std::io::Error::last_os_error()
    );
    ensure!(
        out.stx_mask & libc::STATX_MNT_ID != 0,
        "Linux mount identity unavailable"
    );
    Ok(out.stx_mnt_id)
}
fn ensure_within_mount(root: &Directory, path: &Path) -> Result<()> {
    ensure!(
        path.starts_with(&root.path),
        "path escapes reviewed workspace"
    );
    #[cfg(target_os = "linux")]
    for ancestor in path.ancestors().take_while(|p| p.starts_with(&root.path)) {
        ensure!(
            linux_mount_id(ancestor)? == root.mount_id,
            "workspace mount boundary crossed"
        );
    }
    #[cfg(windows)]
    {
        let (file, meta) = open_checked(path, safe_metadata(path)?.is_dir())?;
        ensure!(
            identity(&meta, Some(&file))?.0 == root.id.0,
            "workspace volume boundary crossed"
        );
    }
    Ok(())
}
fn disjoint(a: &Path, b: &Path) -> bool {
    !a.starts_with(b) && !b.starts_with(a)
}
/// The platform policy is not a file-read/write audit. SDK v1.3.0
/// denial-only capture does not establish coverage of allowed operations.
pub const fn verified_file_access_audit_available()->bool{false}
pub fn require_verified_file_access_audit()->Result<()>{
    bail!("Complete verified file access audit unavailable")
}

/// Host-only project binding. The application must construct this from its
/// existing StudyProject (not caller/agent-provided absolute tool paths) and
/// retain its project workspace lease during staging and execution.
#[derive(Clone, Debug)]
pub struct ProjectBinding {
    project_id: Uuid,
    project: Directory,
    workspace: Directory,
    library: Directory,
}
impl ProjectBinding {
    pub fn review(
        project_id: Uuid,
        project_root: &Path,
        workspace: &Path,
        library: &Path,
    ) -> Result<Self> {
        ensure!(!project_id.is_nil(), "invalid project identifier");
        let project = Directory::review(project_root)?;
        let workspace = Directory::review(workspace)?;
        let library = Directory::review(library)?;
        ensure!(
            project.path.file_name().and_then(|s| s.to_str())
                == Some(project_id.to_string().as_str()),
            "project identity directory mismatch"
        );
        ensure!(
            workspace.path == project.path.join("workspace"),
            "only the project-owned workspace may be reviewed"
        );
        ensure_within_mount(&project, &workspace.path)?;
        ensure!(
            disjoint(&project.path, &library.path),
            "project and literature roots overlap"
        );
        ensure!(
            project.id != library.id && workspace.id != library.id,
            "project/library path alias"
        );
        Ok(Self {
            project_id,
            project,
            workspace,
            library,
        })
    }
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
    pub fn workspace(&self) -> &Path {
        &self.workspace.path
    }
    pub fn reverify(&self) -> Result<()> {
        self.project.reverify()?;
        self.workspace.reverify()?;
        self.library.reverify()?;
        ensure!(
            self.workspace.path == self.project.path.join("workspace")
                && disjoint(&self.project.path, &self.library.path),
            "project boundary changed"
        );
        ensure_within_mount(&self.project, &self.workspace.path)?;
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileReview {
    path: PathBuf,
    id: Identity,
    size: u64,
    sha256: [u8; 32],
}
fn hash_stream(mut reader: impl Read, limit: u64) -> Result<(u64, [u8; 32])> {
    let mut h = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).context("byte count overflow")?;
        ensure!(total <= limit, "reviewed file exceeds size limit");
        h.update(&buffer[..n]);
    }
    Ok((total, h.finalize().into()))
}
impl FileReview {
    fn review(path: &Path, limit: u64) -> Result<Self> {
        let path = checked_path(path)?;
        let (file, meta) = open_checked(&path, false)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(meta.nlink() == 1, "hard-linked file rejected");
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            };
            let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
            ensure!(
                unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                    && info.nNumberOfLinks == 1,
                "hard-linked or unverified Windows file"
            );
        }
        ensure!(meta.len() <= limit, "file exceeds review byte budget");
        let id = identity(&meta, Some(&file))?;
        let (size, sha256) = hash_stream(&file, limit)?;
        ensure!(
            size == meta.len() && file.metadata()?.len() == size,
            "file changed while hashing"
        );
        Ok(Self {
            path,
            id,
            size,
            sha256,
        })
    }
    fn reverify(&self, limit: u64) -> Result<()> {
        ensure!(
            Self::review(&self.path, limit)? == *self,
            "reviewed file changed"
        );
        Ok(())
    }
    #[cfg(feature = "runtime")]
    fn pin(&self, limit: u64) -> Result<File> {
        self.reverify(limit)?;
        let (file, meta) = open_checked(&self.path, false)?;
        let (size, digest) = hash_stream(&file, limit)?;
        ensure!(
            identity(&meta, Some(&file))? == self.id && size == self.size && digest == self.sha256,
            "reviewed file changed while pinning"
        );
        self.reverify(limit)?;
        Ok(file)
    }
}
fn validate_program(path: &Path) -> Result<FileReview> {
    let review = FileReview::review(path, MAX_PROGRAM_BYTES)?;
    let name = review
        .path
        .file_name()
        .and_then(|x| x.to_str())
        .context("program name is not UTF-8")?
        .to_ascii_lowercase();
    ensure!(
        ![
            "sh",
            "bash",
            "dash",
            "zsh",
            "fish",
            "ksh",
            "csh",
            "tcsh",
            "cmd.exe",
            "powershell.exe",
            "pwsh",
            "pwsh.exe",
            "wscript.exe",
            "cscript.exe"
        ]
        .contains(&name.as_str()),
        "direct command interpreters are not supported"
    );
    let (mut f, meta) = open_checked(&review.path, false)?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            &magic == b"\x7fELF" && meta.permissions().mode() & 0o111 != 0,
            "native executable required"
        );
    }
    #[cfg(windows)]
    {
        let _ = meta;
        ensure!(
            &magic[..2] == b"MZ"
                && review
                    .path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
            "native .exe required"
        );
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (meta, magic);
        bail!("native execution unsupported");
    }
    Ok(review)
}
fn normalize_input(relative: &str) -> Result<PathBuf> {
    ensure!(
        !relative.is_empty()
            && relative.len() <= 1024
            && !relative.contains(['\\', ':', '\0'])
            && !relative.chars().any(char::is_control),
        "invalid workspace-relative input"
    );
    let parts = relative.split('/').collect::<Vec<_>>();
    ensure!(
        parts.len() <= 32
            && parts.iter().all(|p| !p.is_empty()
                && *p != "."
                && *p != ".."
                && !p.eq_ignore_ascii_case(".litshop-workspace")
                && !p.ends_with([' ', '.'])
                && !p.contains(['<', '>', '"', '|', '?', '*'])
                && !reserved_device_name(p)),
        "invalid or reserved input path"
    );
    Ok(parts.iter().collect())
}
fn reserved_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
fn native_path(path: &Path) -> Result<String> {
    let value = path.to_str().context("MXC requires UTF-8 paths")?;
    ensure!(
        !value.is_empty() && !value.chars().any(char::is_control),
        "invalid native path"
    );
    #[cfg(windows)]
    {
        // Win32 ordinary local-drive path, not a device/UNC namespace.
        let v = value.strip_prefix("\\\\?\\").unwrap_or(value);
        ensure!(
            v.as_bytes().get(1) == Some(&b':') && v.as_bytes().get(2) == Some(&b'\\'),
            "local Windows drive path required"
        );
        return Ok(v.to_owned());
    }
    #[cfg(not(windows))]
    Ok(value.to_owned())
}
fn validate_args(program: &str, args: &[String]) -> Result<()> {
    ensure!(
        !program.is_empty() && !program.chars().any(char::is_control) && args.len() <= MAX_ARGS,
        "invalid command vector"
    );
    let mut size = program.len();
    for arg in args {
        ensure!(
            arg.len() <= MAX_ARG_BYTES && !arg.chars().any(char::is_control),
            "invalid command argument (control characters are rejected)"
        );
        size = size
            .checked_add(arg.len() + 8)
            .context("command size overflow")?;
    }
    ensure!(size <= MAX_COMMAND_BYTES, "command vector exceeds budget");
    Ok(())
}
/// Fixed serializer for the *verified SDK backend's parser*, not a shell
/// interface. Bubblewrap internally invokes /bin/sh -c; every token is
/// single-quoted and a fixed exec builtin precedes the absolute executable.
pub fn serialize_argv(backend: Backend, program: &str, args: &[String]) -> Result<String> {
    validate_args(program, args)?;
    let quote_linux = |s: &str| format!("'{}'", s.replace('\'', "'\"'\"'"));
    fn quote_windows(s: &str) -> String {
        let mut result = String::from("\"");
        let mut slashes = 0usize;
        for c in s.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            if c == '"' {
                result.extend(std::iter::repeat('\\').take(slashes * 2 + 1));
                result.push('"');
            } else {
                result.extend(std::iter::repeat('\\').take(slashes));
                result.push(c);
            }
            slashes = 0;
        }
        result.extend(std::iter::repeat('\\').take(slashes * 2));
        result.push('"');
        result
    }
    let mut tokens = std::iter::once(program).chain(args.iter().map(String::as_str));
    let line = match backend {
        Backend::Bubblewrap => {
            let args = tokens.by_ref().map(quote_linux).collect::<Vec<_>>();
            format!("exec {}", args.join(" "))
        }
        Backend::ProcessContainer => tokens.map(quote_windows).collect::<Vec<_>>().join(" "),
    };
    ensure!(
        line.len() <= MAX_COMMAND_BYTES,
        "serialized command exceeds budget"
    );
    Ok(line)
}

#[derive(Clone, Debug)]
struct InputReview {
    relative: PathBuf,
    file: FileReview,
}
/// Exact immutable review, created by the native owner UI only. Dropping
/// before approval does not create any workspace files or start a process.
pub struct RunReview {
    id: Uuid,
    binding: ProjectBinding,
    temp_root: Directory,
    program: FileReview,
    staged_program: Option<PathBuf>,
    args: Vec<String>,
    inputs: Vec<InputReview>,
    timeout: Duration,
    network: NetworkIntent,
}
#[derive(Clone, Debug, Serialize)]
pub struct ReviewSummary {
    pub review_id: Uuid,
    pub project_id: Uuid,
    pub executable: String,
    pub executable_sha256: String,
    pub staged_executable: Option<String>,
    pub argv: Vec<String>,
    pub input_files: Vec<(String, String)>,
    pub timeout_ms: u64,
    pub network: NetworkIntent,
    pub writable_scope: String,
}
pub struct NetworkGrant {
    review: Uuid,
    intent: NetworkIntent,
}
/// This token cannot be constructed by deserializing an agent tool call.
pub struct ApprovedRun {
    review: RunReview,
}
fn reviewed_temporary_root(binding:&ProjectBinding)->Result<Directory>{
    // Directory creation is the owner's reviewed WorkspaceLease operation,
    // not this helper. Never create, select an alias or implicitly fall back.
    let expected=binding.workspace.path.join("tmp");
    let dir=Directory::review(&expected)?;
    ensure!(dir.path==expected,"Reviewed workspace/tmp path changed");
    ensure_within_mount(&binding.workspace,&dir.path)?;
    #[cfg(unix)]{
        use std::os::unix::fs::{MetadataExt,PermissionsExt};
        let m=safe_metadata(&dir.path)?;
        ensure!(m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o700,"workspace/tmp must be the owner-reviewed private directory");
    }
    // Native Windows security acceptance remains held. Structural identity
    // checks do not claim complete ACL isolation on Windows.
    dir.reverify()?;Ok(dir)
}
impl RunReview {
    pub fn prepare(
        binding: ProjectBinding,
        program: &Path,
        args: Vec<String>,
        input_paths: &[String],
        timeout: Duration,
        network: NetworkIntent,
    ) -> Result<Self> {
        binding.reverify()?;
        let temp_root=reviewed_temporary_root(&binding)?;
        network.validate()?;
        ensure!(
            timeout > Duration::ZERO && timeout <= MAX_TIMEOUT,
            "invalid execution timeout"
        );
        let program = validate_program(program)?;
        ensure!(
            !program.path.starts_with(&binding.library.path),
            "literature library executable rejected"
        );
        let staged_program = if program.path.starts_with(&binding.project.path) {
            let relative = program
                .path
                .strip_prefix(&binding.workspace.path)
                .context("project metadata/control executable rejected")?;
            let relative = relative
                .components()
                .map(|c| c.as_os_str().to_str().context("program path is not UTF-8"))
                .collect::<Result<Vec<_>>>()?
                .join("/");
            ensure_within_mount(&binding.workspace, &program.path)?;
            Some(normalize_input(&relative)?)
        } else {
            None
        };
        validate_args(&native_path(&program.path)?, &args)?;
        ensure!(
            input_paths.len() <= MAX_INPUTS,
            "input count exceeds review budget"
        );
        let mut total = 0u64;
        let mut seen = std::collections::BTreeSet::new();
        let mut inputs = Vec::new();
        for relative in input_paths {
            let relative = normalize_input(relative)?;
            ensure!(seen.insert(relative.clone()), "duplicate staged input");
            let file =
                FileReview::review(&binding.workspace.path.join(&relative), MAX_INPUT_BYTES)?;
            ensure_within_mount(&binding.workspace, &file.path)?;
            total = total
                .checked_add(file.size)
                .context("input byte budget overflow")?;
            ensure!(total <= MAX_TOTAL_INPUT_BYTES, "input byte budget exceeded");
            inputs.push(InputReview { relative, file });
        }
        if let Some(relative) = &staged_program {
            // Compiled project executables may be run, but only as exact
            // reviewed copies in this fresh execution directory. Never
            // execute a mutable original project file directly.
            let existing = inputs.iter().find(|input| &input.relative == relative);
            if let Some(input) = existing {
                ensure!(
                    input.file == program,
                    "staged program differs from reviewed executable"
                );
            } else {
                ensure!(
                    inputs.len() < MAX_INPUTS && program.size <= MAX_INPUT_BYTES,
                    "staged executable exceeds input limits"
                );
                total = total
                    .checked_add(program.size)
                    .context("input byte budget overflow")?;
                ensure!(total <= MAX_TOTAL_INPUT_BYTES, "input byte budget exceeded");
                inputs.push(InputReview {
                    relative: relative.clone(),
                    file: program.clone(),
                });
            }
        }
        binding.reverify()?;
        Ok(Self {
            id: Uuid::new_v4(),
            binding,
            temp_root,
            program,
            staged_program,
            args,
            inputs,
            timeout,
            network,
        })
    }
    pub fn summary(&self) -> ReviewSummary {
        ReviewSummary{
            review_id:self.id,project_id:self.binding.project_id,
            executable:self.program.path.to_string_lossy().into_owned(),executable_sha256:hex_digest(&self.program.sha256),
            staged_executable:self.staged_program.as_ref().map(|p|p.to_string_lossy().into_owned()),
            argv:self.args.clone(),input_files:self.inputs.iter().map(|i|(i.relative.to_string_lossy().into_owned(),hex_digest(&i.file.sha256))).collect(),
            timeout_ms:self.timeout.as_millis() as u64,network:self.network.clone(),writable_scope:"workspace/tmp/run-*; reviewed private tmp root and fresh run directory; selected inputs copied, no library or project control writes".into()
        }
    }
    /// Distinct consent; binds only the exact current review and destination.
    pub fn approve_network(&self, approved: bool) -> Result<NetworkGrant> {
        ensure!(
            approved && self.network != NetworkIntent::Denied,
            "separate explicit network approval required"
        );
        Ok(NetworkGrant {
            review: self.id,
            intent: self.network.clone(),
        })
    }
    pub fn approve(self, approved: bool, network: Option<NetworkGrant>) -> Result<ApprovedRun> {
        ensure!(approved, "owner execution approval required");
        ensure!(reviewed_temporary_root(&self.binding)?==self.temp_root,"Reviewed workspace/tmp identity changed");
        match (&self.network, network) {
            (NetworkIntent::Denied, None) => {}
            (NetworkIntent::DirectTcp { .. }, Some(grant))
                if grant.review == self.id && grant.intent == self.network => {}
            _ => bail!("exact separate network review required"),
        }
        Ok(ApprovedRun { review: self })
    }
}
fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[derive(Debug, Clone, Serialize)]
pub struct CapabilityReport {
    pub sdk_version: &'static str,
    pub contract: &'static str,
    pub backend: Option<Backend>,
    pub ready: bool,
    pub detail: String,
}
impl CapabilityReport {
    fn unavailable(detail: impl Into<String>) -> Self {
        Self {
            sdk_version: MXC_SDK_VERSION,
            contract: MXC_CONTRACT,
            backend: Backend::host().ok(),
            ready: false,
            detail: detail.into(),
        }
    }
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitKind {
    Exited(i32),
    TimedOut,
    Cancelled,
}
#[derive(Debug, Clone, Serialize)]
pub struct RunResult {
    pub review_id: Uuid,
    pub output_directory: PathBuf,
    pub outcome: ExitKind,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}
#[cfg(feature = "runtime")]
mod runtime;
#[cfg(feature = "runtime")]
pub use runtime::{capability_probe, selftest_child, Runtime};
#[cfg(not(feature = "runtime"))]
pub struct Runtime;
#[cfg(not(feature = "runtime"))]
pub fn capability_probe() -> (CapabilityReport, Option<Runtime>) {
    (
        CapabilityReport::unavailable("MXC SDK runtime feature not built; execution disabled"),
        None,
    )
}
#[cfg(not(feature = "runtime"))]
impl Runtime {
    pub fn execute(&self, _approved: ApprovedRun, _cancel: &AtomicBool) -> Result<RunResult> {
        bail!("MXC runtime feature not built; no fallback")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_backend_legacy_probe_can_authorize_workload() {
        assert!(!workload_backend_accepted(Backend::ProcessContainer));
        assert!(!workload_backend_accepted(Backend::Bubblewrap));
    }

    #[test]
    fn review_rejects_bad_paths_and_control_arguments() {
        for s in [
            "../outside",
            "/absolute",
            "foo/../bar",
            "a\\b",
            "a/.litshop-workspace/x",
            "a//b",
        ] {
            assert!(normalize_input(s).is_err(), "{s}");
        }
        assert!(serialize_argv(Backend::Bubblewrap, "/bin/echo", &["line\nbreak".into()]).is_err());
        assert!(serialize_argv(Backend::ProcessContainer, "tool", &["\0".into()]).is_err());
        assert!(NetworkIntent::DirectTcp {
            address: "127.0.0.1".parse().unwrap(),
            port: 443
        }
        .validate()
        .is_err());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exact_literal_argv_roundtrip_no_shell_expansion() {
        // Test the documented SDK parser locally with harmless literal data,
        // not the runtime's actual untrusted-workload path.
        let args = vec![
            "".into(),
            "white space".into(),
            "; echo BAD".into(),
            "$(echo BAD)".into(),
            "a'b\"c".into(),
            "a\\b".into(),
            "<>&|*?".into(),
            "中文".into(),
        ];
        let mut requested = vec!["%s\\0".to_owned()];
        requested.extend(args.clone());
        let s = serialize_argv(Backend::Bubblewrap, "/usr/bin/printf", &requested).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(s)
            .env_clear()
            .output()
            .unwrap();
        assert!(out.status.success());
        let expected = args
            .iter()
            .flat_map(|arg| arg.as_bytes().iter().copied().chain(std::iter::once(0)))
            .collect::<Vec<_>>();
        assert_eq!(out.stdout, expected);
    }
    #[test]
    fn windows_standard_quoting_cases() {
        let s = serialize_argv(
            Backend::ProcessContainer,
            r"C:\Program Files\tool.exe",
            &[
                "".into(),
                "two words".into(),
                r#"a"b"#.into(),
                r"C:\ends\".into(),
                "&|%x%".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            s,
            r#""C:\Program Files\tool.exe" "" "two words" "a\"b" "C:\ends\\" "&|%x%""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_command_line_roundtrip() {
        use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
        let program = r"C:\Program Files\tool.exe";
        let args: Vec<String> = vec![
            "".into(),
            "two words".into(),
            r#"x"y"#.into(),
            r"C:\tail\".into(),
            "&|%value%".into(),
            "中文".into(),
        ];
        let line = serialize_argv(Backend::ProcessContainer, program, &args).unwrap();
        let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
        let mut count = 0;
        let pointer = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
        assert!(!pointer.is_null());
        let items = unsafe { std::slice::from_raw_parts(pointer, count as usize) };
        let parsed = items
            .iter()
            .map(|p| {
                let mut n = 0;
                unsafe {
                    while *(*p).add(n) != 0 {
                        n += 1;
                    }
                    String::from_utf16(std::slice::from_raw_parts(*p, n)).unwrap()
                }
            })
            .collect::<Vec<_>>();
        unsafe {
            LocalFree(pointer.cast());
        }
        let expected = std::iter::once(program.to_owned())
            .chain(args)
            .collect::<Vec<_>>();
        assert_eq!(parsed, expected);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn review_stages_compiled_project_program_and_refuses_links_or_mutation() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let project = t.path().join(id.to_string());
        let workspace = project.join("workspace");
        let library = t.path().join("library");
        fs::create_dir_all(&workspace).unwrap();
        {use std::os::unix::fs::DirBuilderExt;let mut b=fs::DirBuilder::new();b.mode(0o700);b.create(workspace.join("tmp")).unwrap();}
        fs::create_dir(&library).unwrap();
        let program = workspace.join("experiment");
        fs::copy("/usr/bin/printf", &program).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let data = workspace.join("input.txt");
        fs::write(&data, b"sample").unwrap();
        let binding = ProjectBinding::review(id, &project, &workspace, &library).unwrap();
        let review = RunReview::prepare(
            binding.clone(),
            &program,
            vec!["%s".into(), "input.txt".into()],
            &["input.txt".into()],
            Duration::from_secs(2),
            NetworkIntent::Denied,
        )
        .unwrap();
        assert_eq!(
            review.summary().staged_executable.as_deref(),
            Some("experiment")
        );
        assert_eq!(review.summary().input_files.len(), 2);
        assert_eq!(fs::read_dir(&workspace).unwrap().count(), 3);
        fs::write(&data, b"changed").unwrap();
        assert!(review
            .inputs
            .iter()
            .find(|v| v.relative == Path::new("input.txt"))
            .unwrap()
            .file
            .reverify(MAX_INPUT_BYTES)
            .is_err());
        std::os::unix::fs::symlink(&data, workspace.join("alias")).unwrap();
        assert!(RunReview::prepare(
            binding.clone(),
            &program,
            vec![],
            &["alias".into()],
            Duration::from_secs(1),
            NetworkIntent::Denied
        )
        .is_err());
        fs::hard_link(&data, workspace.join("hardlink")).unwrap();
        assert!(RunReview::prepare(
            binding,
            &program,
            vec![],
            &["input.txt".into()],
            Duration::from_secs(1),
            NetworkIntent::Denied
        )
        .is_err());
        assert!(ProjectBinding::review(id, &project, &workspace, &workspace).is_err());
        assert!(normalize_input("COM1.txt").is_err());
    }
    #[cfg(not(feature = "runtime"))]
    #[test]
    fn default_runtime_unavailable_no_fallback() {
        let (report, runtime) = capability_probe();
        assert!(!report.ready && runtime.is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exact_private_tmp_must_exist_and_cannot_be_replaced_after_review(){
        use std::os::unix::fs::{symlink,DirBuilderExt};
        let t=tempfile::tempdir().unwrap();
        let id=Uuid::new_v4();let root=t.path().join(id.to_string());let w=root.join("workspace");let lib=t.path().join("library");
        fs::create_dir_all(&w).unwrap();fs::create_dir(&lib).unwrap();
        let binding=ProjectBinding::review(id,&root,&w,&lib).unwrap();
        let prepare=||RunReview::prepare(binding.clone(),Path::new("/usr/bin/printf"),vec!["fixture".into()],&[],Duration::from_secs(1),NetworkIntent::Denied);
        assert!(prepare().is_err());
        symlink(&lib,w.join("tmp")).unwrap();
        assert!(prepare().is_err());
        fs::remove_file(w.join("tmp")).unwrap();
        let mut b=fs::DirBuilder::new();b.mode(0o700);b.create(w.join("tmp")).unwrap();
        let review=prepare().unwrap();
        fs::rename(w.join("tmp"),w.join("old-tmp")).unwrap();b.create(w.join("tmp")).unwrap();
        assert!(review.approve(true,None).is_err());
        assert!(!verified_file_access_audit_available()&&require_verified_file_access_audit().is_err());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn prepared_review_does_not_write_and_network_is_separate() {
        let t = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let root = t.path().join(id.to_string());
        let workspace = root.join("workspace");
        let library = t.path().join("library");
        fs::create_dir_all(&workspace).unwrap();
        {use std::os::unix::fs::DirBuilderExt;let mut b=fs::DirBuilder::new();b.mode(0o700);b.create(workspace.join("tmp")).unwrap();}
        fs::create_dir(&library).unwrap();
        let make = || {
            RunReview::prepare(
                ProjectBinding::review(id, &root, &workspace, &library).unwrap(),
                Path::new("/usr/bin/printf"),
                vec!["hello".into()],
                &[],
                Duration::from_secs(2),
                NetworkIntent::DirectTcp {
                    address: "8.8.8.8".parse().unwrap(),
                    port: 443,
                },
            )
            .unwrap()
        };
        let a = make();
        let b = make();
        let g = a.approve_network(true).unwrap();
        assert!(b.approve(true, Some(g)).is_err());
        let a = make();
        assert!(a.approve(true, None).is_err());
        let a = make();
        let g = a.approve_network(true).unwrap();
        assert!(a.approve(true, Some(g)).is_ok());
        assert_eq!(fs::read_dir(&workspace).unwrap().count(), 1);
    }
}
