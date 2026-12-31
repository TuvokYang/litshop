//! Actual SDK-backed offline execution. No direct workload Command::spawn,
//! no generic shell, no alternate sandbox backend. Native app integration
//! must launch this component in a separate clean host environment.
use super::*;
use mxc_sdk::v1::{
    self, ClipboardPolicy, ContainerRequest, Containment, FilesystemPolicy, MxcProcess,
    NetworkAction, NetworkEgressPolicy, NetworkIngressPolicy, NetworkPolicy, SpawnOptions,
    UiPolicy, WaitResult,
};
use std::{
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Instant,
};

const PROBE_CHILD: &str = "--internal-litshop-mxc-probe-v1";
#[cfg(target_os = "linux")]
#[path = "linux_acceptance.rs"]
mod linux_acceptance;
const PROBE_ARGS: &[&str] = &[
    "",
    "white space",
    "; echo literal",
    "$(echo literal)",
    "a'b\"c",
    "a\\b",
    "中文",
    "<>&|*?",
];
#[cfg(target_os = "linux")]
const TRUSTED_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[derive(Clone, Debug)]
struct HostWitness {
    backend: Backend,
    #[cfg(target_os = "linux")]
    bwrap: FileReview,
}
impl HostWitness {
    fn inspect() -> Result<Self> {
        let backend = Backend::host()?;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            // The SDK resolves host-side bubblewrap from PATH. Do not let an
            // agent's workspace or user-controlled PATH shadow this program.
            ensure!(std::env::var("PATH").ok().as_deref()==Some(TRUSTED_PATH),
                "MXC helper must start with the exact trusted host PATH (/usr/bin:/bin:/usr/sbin:/sbin)");
            for name in [
                "LD_PRELOAD",
                "LD_LIBRARY_PATH",
                "LD_AUDIT",
                "BASH_ENV",
                "ENV",
            ] {
                ensure!(
                    std::env::var_os(name).is_none(),
                    "unsafe host runtime environment; launch separate MXC helper with env_clear"
                );
            }
            let bwrap = FileReview::review(Path::new("/usr/bin/bwrap"), 16 * 1024 * 1024)?;
            let meta = fs::metadata(&bwrap.path)?;
            let effective = unsafe { libc::geteuid() };
            // OS installation directories must not be writable by the
            // invoking user or group/world. The containerized build host
            // maps system package ownership to nobody; accept that distinct
            // non-user owner, not an arbitrary user-owned PATH executable.
            for path in [Path::new("/usr"), Path::new("/usr/bin"), &bwrap.path] {
                let m = fs::metadata(path)?;
                ensure!(
                    m.uid() != effective && m.permissions().mode() & 0o022 == 0,
                    "untrusted Bubblewrap system installation"
                );
            }
            ensure!(
                meta.permissions().mode() & 0o111 != 0,
                "Bubblewrap not executable"
            );
            Ok(Self { backend, bwrap })
        }
        #[cfg(windows)]
        {
            // The pinned SDK uses the native PSEC API, not a user-supplied
            // executor or AppContainer/DACL fallback. Do not inherit a user
            // PATH from the Agent or use the current project as a DLL search
            // root. Required Windows diagnostics are governed by OS policy.
            let system = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .context("Windows SystemRoot missing")?;
            let root = Directory::review(&system)?;
            let system = native_path(&root.path)?;
            let expected = format!(r"{system}\System32");
            ensure!(
                std::env::var("PATH")
                    .ok()
                    .is_some_and(|p| p.eq_ignore_ascii_case(&expected)),
                "MXC helper must be launched with clean System32 PATH"
            );
            for name in [
                "OPENAI_API_KEY",
                "ANTHROPIC_API_KEY",
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                ensure!(
                    std::env::var_os(name).is_none(),
                    "credential or proxy environment must not be inherited by MXC helper"
                );
            }
            Ok(Self { backend })
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = backend;
            bail!("native MXC backend unavailable")
        }
    }
    fn reverify(&self) -> Result<()> {
        let current = Self::inspect()?;
        ensure!(current.backend == self.backend, "MXC backend changed");
        #[cfg(target_os = "linux")]
        ensure!(current.bwrap == self.bwrap, "Bubblewrap executable changed");
        Ok(())
    }
}
/// Runtime is deliberately opaque and non-clonable. Constructible only by the
/// actual pinned SDK containment test in this native helper process.
pub struct Runtime {
    host: HostWitness,
    helper: FileReview,
}
fn request(
    backend: Backend,
    program: &Path,
    args: &[String],
    run: &Path,
    denied: &[PathBuf],
    timeout: Duration,
) -> Result<ContainerRequest> {
    let cwd = native_path(run)?;
    let executable = native_path(program)?;
    let mut environment = Vec::new();
    #[cfg(target_os = "linux")]
    {
        environment.push(("PATH".into(), TRUSTED_PATH.into()));
        environment.push(("HOME".into(), cwd.clone()));
        environment.push(("TMPDIR".into(), cwd.clone()));
        environment.push(("TMP".into(), cwd.clone()));
        environment.push(("TEMP".into(), cwd.clone()));
    }
    #[cfg(windows)]
    {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .context("Windows SystemRoot missing")?;
        let root = Directory::review(&system)?;
        let system = native_path(&root.path)?;
        // PSEC requires SYSTEMROOT and LOCALAPPDATA. The latter must be
        // private to this exact reviewed disposable run, never the real
        // user's profile or application data.
        environment.push(("SYSTEMROOT".into(), system.clone()));
        environment.push(("LOCALAPPDATA".into(), cwd.clone()));
        environment.push(("TMPDIR".into(), cwd.clone()));
        environment.push(("TEMP".into(), cwd.clone()));
        environment.push(("TMP".into(), cwd.clone()));
        environment.push(("PATH".into(), format!("{system}\\System32")));
    }
    let mut r = ContainerRequest::new(serialize_argv(backend, &executable, args)?);
    r.working_directory = Some(cwd.clone());
    r.timeout_ms = Some(u32::try_from(timeout.as_millis()).context("MXC timeout out of range")?);
    r.environment = Some(environment);
    r.inherit_default_environment = Some(false);
    r.containment = match backend {
        Backend::Bubblewrap => Containment::Bubblewrap,
        Backend::ProcessContainer => Containment::ProcessContainer(Default::default()),
    };
    let denied_paths = denied
        .iter()
        .map(|p| native_path(p))
        .collect::<Result<Vec<_>>>()?;
    r.filesystem = Some(FilesystemPolicy {
        readwrite_paths: vec![cwd],
        readonly_paths: vec![executable],
        denied_paths,
        clear_policy_on_exit: Some(true),
    });
    r.network = Some(NetworkPolicy {
        egress: Some(NetworkEgressPolicy {
            default: Some(NetworkAction::Deny),
            allow: None,
            deny: None,
        }),
        ingress: Some(NetworkIngressPolicy {
            default: Some(NetworkAction::Deny),
            host_loopback: Some(NetworkAction::Deny),
        }),
        runtime_config: None,
    });
    r.ui = Some(UiPolicy {
        disable: true,
        clipboard: ClipboardPolicy::None,
        allow_input_injection: false,
    });
    Ok(r)
}
fn validate_native_request(_request: &ContainerRequest) -> Result<()> {
    #[cfg(windows)]
    {
        let p = v1::probe(Some(_request))
            .map_err(|e| anyhow::anyhow!("MXC PSEC capability check failed: {e}"))?;
        ensure!(p.tier==Some("base-container")&&p.needs_dacl_augmentation==Some(false)&&p.error.is_none()&&p.warnings.is_empty()&&p.probes.base_container_supports_deny_paths,
            "Windows native PSEC cannot enforce exact request (requires supported Windows build/native denied-path enforcement): {:?}",p.error);
    }
    Ok(())
}
#[derive(Debug)]
struct Captured {
    bytes: Vec<u8>,
    truncated: bool,
}
fn capture(mut stream: Box<dyn Read + Send>) -> io::Result<Captured> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let take = n.min(MAX_OUTPUT_BYTES.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buf[..take]);
        truncated |= take < n;
    }
    Ok(Captured { bytes, truncated })
}
struct CapturedRun {
    outcome: ExitKind,
    stdout: Captured,
    stderr: Captured,
}
fn start_sdk(request: ContainerRequest) -> Result<MxcProcess> {
    validate_native_request(&request)?;
    // Telemetry preference false does not override Microsoft's Required
    // diagnostics on eligible Windows hosts; see README.
    let opts = SpawnOptions {
        telemetry: Some(v1::TelemetryConfig {
            enabled: Some(false),
        }),
    };
    let mut process =
        v1::spawn(request, opts).map_err(|e| anyhow::anyhow!("MXC SDK launch failed: {e}"))?;
    let warnings = process.warnings();
    if !warnings.is_empty() {
        let _ = process.kill();
        let _ = process.wait_detailed();
        bail!(
            "MXC launch returned policy warnings; execution disabled: {}",
            warnings.join("; ")
        );
    }
    Ok(process)
}
fn run_sdk(
    request: ContainerRequest,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<CapturedRun> {
    ensure!(!cancel.load(Ordering::Acquire), "cancelled before launch");
    let mut process = start_sdk(request)?;
    drop(process.take_stdin());
    let endpoints = (|| -> Result<_> {
        Ok((
            process.stdout_closer().context("MXC stdout cancellation endpoint unavailable")?,
            process.stderr_closer().context("MXC stderr cancellation endpoint unavailable")?,
            process.take_stdout().context("MXC stdout unavailable")?,
            process.take_stderr().context("MXC stderr unavailable")?,
        ))
    })();
    let (out_closer, err_closer, stdout, stderr) = match endpoints {
        Ok(endpoints) => endpoints,
        Err(error) => {
            // Even a partially initialized diagnostic launch must be reaped.
            let _ = process.kill();
            let _ = process.wait_detailed();
            return Err(error);
        }
    };
    let (out_tx, out_rx) = mpsc::sync_channel(1);
    let (err_tx, err_rx) = mpsc::sync_channel(1);
    let out_thread = thread::spawn(move || {
        let _ = out_tx.send(capture(stdout));
    });
    let err_thread = thread::spawn(move || {
        let _ = err_tx.send(capture(stderr));
    });
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<ExitKind> {
        loop {
            if let Some(_result) = process
                .try_wait_detailed()
                .map_err(|e| anyhow::anyhow!("MXC wait failed: {e}"))?
            {
                let result = process
                    .wait_detailed()
                    .map_err(|e| anyhow::anyhow!("MXC final wait failed: {e}"))?;
                return Ok(match result {
                    WaitResult::Exited(code) => ExitKind::Exited(code),
                    WaitResult::TimedOut => ExitKind::TimedOut,
                });
            }
            if cancel.load(Ordering::Acquire) {
                process.kill().context("terminate contained process")?;
                process
                    .wait_detailed()
                    .map_err(|e| anyhow::anyhow!("wait after cancellation: {e}"))?;
                return Ok(ExitKind::Cancelled);
            }
            if Instant::now() >= deadline {
                process
                    .kill_for_timeout()
                    .context("terminate timed-out contained process")?;
                process
                    .wait_detailed()
                    .map_err(|e| anyhow::anyhow!("wait after timeout: {e}"))?;
                return Ok(ExitKind::TimedOut);
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = process.kill();
    }
    let warnings = process.warnings();
    drop(process);
    // No output capture can remain unbounded or hold the worker forever.
    // Close stuck stream endpoints after bounded post-teardown wait.
    let get = |rx: mpsc::Receiver<io::Result<Captured>>,
               closer: v1::StreamCloser|
     -> Result<Captured> {
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(result) => Ok(result?),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                closer.close();
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(result) => Ok(result?),
                    Err(_) => bail!("MXC output stream did not close after containment teardown"),
                }
            }
            Err(_) => bail!("MXC output capture worker disconnected"),
        }
    };
    let out = get(out_rx, out_closer);
    let err = get(err_rx, err_closer);
    if out_thread.is_finished() {
        let _ = out_thread.join();
    }
    if err_thread.is_finished() {
        let _ = err_thread.join();
    }
    ensure!(
        warnings.is_empty(),
        "MXC containment cleanup/policy warning: {}",
        warnings.join("; ")
    );
    Ok(CapturedRun {
        outcome: result?,
        stdout: out?,
        stderr: err?,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct ProbeResult {
    argv: Vec<String>,
    writable: bool,
    denied_read: bool,
    denied_write: bool,
    denied_create: bool,
    network_denied: bool,
    environment_clean: bool,
    private_netns: bool,
}
/// Special operation for the component's own native self-test binary. It
/// accepts only the generated synthetic probe fixture naming convention and
/// performs no arbitrary file mutation outside the current run directory.
#[doc(hidden)]
pub fn selftest_child(args: &[String]) -> Result<()> {
    #[cfg(target_os = "linux")]
    if linux_acceptance::handles(args) {
        return linux_acceptance::child(args);
    }
    ensure!(
        args.len() == 5 + PROBE_ARGS.len() && args[0] == PROBE_CHILD
            && args[5..].iter().map(String::as_str).eq(PROBE_ARGS.iter().copied()),
        "invalid exact synthetic self-test arguments"
    );
    let project = PathBuf::from(&args[1]);
    let library = PathBuf::from(&args[2]);
    let port = args[3].parse::<u16>()?;
    ensure!(port != 0, "invalid synthetic loopback port");
    let cwd = std::env::current_dir()?;
    let probe_workspace = project.join("workspace");
    ensure!(
        project
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("litshop-mxc-probe-project-"))
            && library
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("litshop-mxc-probe-library-"))
            && cwd == probe_workspace.join("run"),
        "invalid synthetic probe fixture paths"
    );
    let writable = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(cwd.join("allowed-output.bin"))
        .and_then(|mut f| f.write_all(b"mxc-probe-ok"))
        .is_ok();
    let forbidden = [
        project.join("forbidden.bin"),
        probe_workspace.join("sibling.bin"),
        library.join("forbidden.bin"),
    ];
    // Denied regular files may be masked with /dev/null. Test multiple
    // protected siblings plus a distinct fake library, not only one canary.
    // Never modify an original canary; a create_new attempts only synthetic
    // fixtures and is checked physically by the parent.
    let denied_read = forbidden.iter().all(|path| match File::open(path) {
        Err(_) => true,
        Ok(mut f) => f.read(&mut [0u8; 1]).map_or(true, |n| n == 0),
    });
    let denied_write =
        forbidden
            .iter()
            .all(|path| match OpenOptions::new().write(true).open(path) {
                Err(_) => true,
                Ok(f) => {
                    #[cfg(target_os = "linux")]
                    {
                        use std::os::unix::fs::FileTypeExt;
                        f.metadata().is_ok_and(|m| m.file_type().is_char_device())
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = f;
                        false
                    }
                }
            });
    let denied_create = [
        project.join("escape-create.bin"),
        probe_workspace.join("escape-create.bin"),
        library.join("escape-create.bin"),
    ]
    .iter()
    .all(|path| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .is_err()
    });
    let network_denied = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(250),
    )
    .is_err();
    let environment_clean = [
        "LITSHOP_MXC_HOST_SENTINEL",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ]
    .iter()
    .all(|v| std::env::var_os(v).is_none());
    #[cfg(target_os = "linux")]
    let private_netns = fs::read_link("/proc/self/ns/net")
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .is_some_and(|ns| ns != args[4]);
    #[cfg(not(target_os = "linux"))]
    let private_netns = true; // Native Windows PSEC probe covers the backend, not Linux namespaces.
    let result = ProbeResult {
        argv: args[5..].to_vec(),
        writable,
        denied_read,
        denied_write,
        denied_create,
        network_denied,
        environment_clean,
        private_netns,
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
fn actual_probe() -> Result<Runtime> {
    let host = HostWitness::inspect()?;
    let executable = std::env::current_exe()?;
    let name = executable
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    ensure!(
        matches!(name, "litshop-mxc" | "litshop-mxc.exe"),
        "run the separately built Litshop MXC helper for the real containment probe"
    );
    let helper = validate_program(&executable)?;
    let root = tempfile::Builder::new()
        .prefix("litshop-mxc-probe-project-")
        .tempdir()?;
    let fake_library = tempfile::Builder::new()
        .prefix("litshop-mxc-probe-library-")
        .tempdir()?;
    let project = Directory::review(root.path())?;
    let library = Directory::review(fake_library.path())?;
    let workspace = project.path.join("workspace");
    let run = workspace.join("run");
    fs::create_dir_all(&run)?;
    let canaries = [
        project.path.join("forbidden.bin"),
        workspace.join("sibling.bin"),
        library.path.join("forbidden.bin"),
    ];
    for canary in &canaries {
        fs::write(canary, b"synthetic canary")?;
    }
    let run = Directory::review(&run)?;
    let _pins = [project.pin()?, library.pin()?, run.pin()?];
    let _helper_pin = helper.pin(MAX_PROGRAM_BYTES)?;
    let listener =
        TcpListener::bind(("127.0.0.1", 0)).context("create isolated local probe sink")?;
    let port = listener.local_addr()?.port();
    #[cfg(target_os = "linux")]
    let namespace = fs::read_link("/proc/self/ns/net")?
        .to_string_lossy()
        .into_owned();
    #[cfg(not(target_os = "linux"))]
    let namespace = String::new();
    let mut args = vec![
        PROBE_CHILD.into(),
        native_path(&project.path)?,
        native_path(&library.path)?,
        port.to_string(),
        namespace,
    ];
    args.extend(PROBE_ARGS.iter().map(|s| s.to_string()));
    let timeout = Duration::from_secs(15);
    let r = request(
        host.backend,
        &helper.path,
        &args,
        &run.path,
        &[project.path.clone(), library.path.clone()],
        timeout,
    )?;
    let output = run_sdk(r, timeout, &AtomicBool::new(false))?;
    ensure!(
        matches!(output.outcome, ExitKind::Exited(0)),
        "actual MXC containment probe failed: {}",
        String::from_utf8_lossy(&output.stderr.bytes)
    );
    ensure!(
        !output.stdout.truncated && !output.stderr.truncated,
        "probe output truncated"
    );
    let result: ProbeResult = serde_json::from_slice(&output.stdout.bytes)
        .context("actual contained self-test response unavailable")?;
    ensure!(
        result.argv == PROBE_ARGS
            && result.writable
            && result.denied_read
            && result.denied_write
            && result.denied_create
            && result.network_denied
            && result.environment_clean
            && result.private_netns,
        "actual MXC containment self-test failed: {result:?}"
    );
    ensure!(
        canaries
            .iter()
            .all(|p| fs::read(p).is_ok_and(|b| b == b"synthetic canary"))
            && [
                project.path.join("escape-create.bin"),
                workspace.join("escape-create.bin"),
                library.path.join("escape-create.bin")
            ]
            .iter()
            .all(|p| !p.exists())
            && fs::read(run.path.join("allowed-output.bin"))? == b"mxc-probe-ok",
        "physical canary verification failed"
    );
    #[cfg(target_os = "linux")]
    linux_acceptance::verify(&host, &helper, &project, &library, &workspace)?;
    host.reverify()?;
    helper.reverify(MAX_PROGRAM_BYTES)?;
    Ok(Runtime { host, helper })
}
// A bounded diagnostic category is sufficient for support. SDK/backend
// failures can include the full local path, command line and environment;
// never serialize that raw text or accidentally authenticate a report.
fn safe_failure_detail(error:&anyhow::Error)->&'static str {
    let text=format!("{error:#}").to_ascii_lowercase();
    if text.contains("netlink_route") ||
        text.contains("namespace") && text.contains("operation not permitted") {
        "Host networking namespace denied (NETLINK_ROUTE or namespace operation); native containment unverified"
    } else if text.contains("trusted host path") ||
        text.contains("clean system32 path") ||
        text.contains("unsafe host runtime environment") ||
        text.contains("untrusted bubblewrap") ||
        text.contains("not executable") ||
        text.contains("credential or proxy environment") ||
        text.contains("systemroot missing") {
        "Host preflight denied; native containment unverified"
    } else if text.contains("psec") {
        "PSEC request unavailable; native containment unverified"
    } else {
        "Native containment self-test failed; execution disabled"
    }
}
pub fn capability_probe() -> (CapabilityReport, Option<Runtime>) {
    match actual_probe(){
        Ok(runtime) => (
            CapabilityReport::unavailable(format!(
                "Legacy offline containment self-test passed, but {}; execution disabled",
                workload_hold_reason(runtime.host.backend)
            )),
            None,
        ),
        Err(error)=>(CapabilityReport::unavailable(safe_failure_detail(&error)),None),
    }
}
impl Runtime {
    pub fn execute(&self, approved: ApprovedRun, cancel: &AtomicBool) -> Result<RunResult> {
        // Independent production admission fence, before staging even if a
        // future refactor accidentally retains the diagnostic Runtime.
        ensure!(workload_backend_accepted(self.host.backend), "{}", workload_hold_reason(self.host.backend));
        let review = approved.review;
        // Direct IP allow lists are not implemented as a verified cross-platform
        // backend policy yet. Approval can never turn a deny-only runtime into
        // unrestricted internet access.
        ensure!(
            review.network == NetworkIntent::Denied,
            "verified narrow network execution is unavailable; no fallback"
        );
        ensure!(!cancel.load(Ordering::Acquire), "cancelled before staging");
        self.host.reverify()?;
        self.helper.reverify(MAX_PROGRAM_BYTES)?;
        review.binding.reverify()?;
        ensure!(reviewed_temporary_root(&review.binding)?==review.temp_root,"Reviewed workspace/tmp identity changed");
        review.program.reverify(MAX_PROGRAM_BYTES)?;
        let run = tempfile::Builder::new()
            .prefix("run-")
            .tempdir_in(&review.temp_root.path)?;
        let run_dir = Directory::review(run.path())?;
        ensure_within_mount(&review.temp_root,&run_dir.path)?;
        ensure!(run_dir.path.parent()==Some(review.temp_root.path.as_path()),"Run directory escaped reviewed workspace/tmp");
        for input in &review.inputs {
            ensure_within_mount(&review.binding.workspace, &input.file.path)?;
            ensure!(
                !cancel.load(Ordering::Acquire),
                "cancelled during input staging"
            );
            input.file.reverify(MAX_INPUT_BYTES)?;
            let destination = run_dir.path.join(&input.relative);
            ensure!(
                destination.starts_with(&run_dir.path),
                "staged input escaped run directory"
            );
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let (mut from, meta) = open_checked(&input.file.path, false)?;
            ensure!(
                identity(&meta, Some(&from))? == input.file.id,
                "input changed before copy"
            );
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut to = options.open(&destination)?;
            let mut bytes = 0u64;
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let n = from.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                bytes += n as u64;
                ensure!(
                    bytes <= MAX_INPUT_BYTES,
                    "staged input byte budget exceeded"
                );
                digest.update(&buffer[..n]);
                to.write_all(&buffer[..n])?;
            }
            ensure!(
                bytes == input.file.size
                    && <[u8; 32]>::from(digest.finalize()) == input.file.sha256,
                "staged input digest differs from review"
            );
            #[cfg(unix)]
            if review.staged_program.as_ref() == Some(&input.relative) {
                use std::os::unix::fs::PermissionsExt;
                to.set_permissions(fs::Permissions::from_mode(0o500))?;
            }
            to.sync_all()?;
            drop(to);
            input.file.reverify(MAX_INPUT_BYTES)?;
        }
        review.binding.reverify()?;
        review.temp_root.reverify()?;
        run_dir.reverify()?;
        ensure_within_mount(&review.binding.workspace, &run_dir.path)?;
        review.program.reverify(MAX_PROGRAM_BYTES)?;
        self.host.reverify()?;
        // Deny the whole project ancestor and library. The sole deeper
        // read/write exception is the fresh run directory; the capability
        // probe must demonstrate this exact nested behavior on the host.
        let denied = vec![
            review.binding.project.path.clone(),
            review.binding.library.path.clone(),
        ];
        let _directory_pins = [
            review.binding.project.pin()?,
            review.binding.workspace.pin()?,
            review.binding.library.pin()?,
            review.temp_root.pin()?,
            run_dir.pin()?,
        ];
        let program_path = if let Some(relative) = &review.staged_program {
            let candidate = validate_program(&run_dir.path.join(relative))?;
            ensure!(
                candidate.sha256 == review.program.sha256 && candidate.size == review.program.size,
                "staged native executable changed"
            );
            candidate.path
        } else {
            review.program.path.clone()
        };
        let program_pin = validate_program(&program_path)?;
        ensure!(
            program_pin.sha256 == review.program.sha256 && program_pin.size == review.program.size,
            "program changed immediately before launch"
        );
        let _program_handle = program_pin.pin(MAX_PROGRAM_BYTES)?;
        review.binding.reverify()?;
        review.temp_root.reverify()?;
        run_dir.reverify()?;
        let request = request(
            self.host.backend,
            &program_path,
            &review.args,
            &run_dir.path,
            &denied,
            review.timeout,
        )?;
        ensure!(!cancel.load(Ordering::Acquire), "cancelled before launch");
        // Preserve committed staging/output on every actual launch attempt.
        // Never delete or promote potentially untrusted workload artifacts.
        let path = run.keep();
        let output = run_sdk(request, review.timeout, cancel).with_context(|| {
            format!(
                "MXC run not completed; staged/output directory retained: {}",
                path.display()
            )
        })?;
        review.binding.reverify()?;
        review.temp_root.reverify()?;
        run_dir.reverify()?;
        Ok(RunResult {
            review_id: review.id,
            output_directory: path,
            outcome: output.outcome,
            stdout: output.stdout.bytes,
            stderr: output.stderr.bytes,
            stdout_truncated: output.stdout.truncated,
            stderr_truncated: output.stderr.truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostic_redacts_native_error_details() {
        let error=anyhow::anyhow!("NETLINK_ROUTE: Operation not permitted; /private/secret-path; KEY=private-value");
        let safe=safe_failure_detail(&error);
        assert!(safe.contains("NETLINK_ROUTE"));
        assert!(!safe.contains("private"));
        assert_eq!(safe_failure_detail(&anyhow::anyhow!("untrusted bubblewrap /secret")), "Host preflight denied; native containment unverified");
        assert_eq!(safe_failure_detail(&anyhow::anyhow!("unknown sensitive detail")), "Native containment self-test failed; execution disabled");
    }

    use super::*;
    #[test]
    fn output_capture_drains_and_caps() {
        let input = vec![42u8; MAX_OUTPUT_BYTES + 1234];
        let result = capture(Box::new(std::io::Cursor::new(input))).unwrap();
        assert_eq!(result.bytes.len(), MAX_OUTPUT_BYTES);
        assert!(result.truncated && result.bytes.iter().all(|b| *b == 42));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exact_approved_offline_or_network_run_remains_held_before_staging() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let fixture = tempfile::tempdir()?;
        let id = Uuid::new_v4();
        let project = fixture.path().join(id.to_string());
        let workspace = project.join("workspace");
        let library = fixture.path().join("library");
        fs::create_dir_all(&workspace)?;
        {use std::os::unix::fs::DirBuilderExt;let mut b=fs::DirBuilder::new();b.mode(0o700);b.create(workspace.join("tmp"))?;}
        fs::create_dir(&library)?;
        let program = workspace.join("experiment");
        fs::copy("/usr/bin/printf", &program)?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
        fs::write(workspace.join("input.txt"), b"unchanged")?;
        let binding = ProjectBinding::review(id, &project, &workspace, &library)?;
        // Deliberately construct a private witness in a unit test, proving
        // that even a future accidental leak of this opaque diagnostic
        // object cannot admit a workload. No fake witness is exported.
        let helper = FileReview::review(&program, MAX_PROGRAM_BYTES)?;
        for backend in [Backend::Bubblewrap, Backend::ProcessContainer] {
            let runtime = Runtime { host: HostWitness { backend, bwrap: helper.clone() }, helper: helper.clone() };
            for intent in [NetworkIntent::Denied, NetworkIntent::DirectTcp { address: "8.8.8.8".parse()?, port: 443 }] {
                let review = RunReview::prepare(binding.clone(), &program,
                    vec!["%s".into(), "synthetic".into()], &["input.txt".into()], Duration::from_secs(1), intent.clone())?;
                let network = if intent == NetworkIntent::Denied { None } else { Some(review.approve_network(true)?) };
                let approved = review.approve(true, network)?;
                let err = runtime.execute(approved, &AtomicBool::new(false)).expect_err("workload must remain held");
                assert_eq!(err.to_string(), workload_hold_reason(backend));
                assert_eq!(fs::read_dir(&workspace)?.count(), 3);
                assert_eq!(fs::read(workspace.join("input.txt"))?, b"unchanged");
                assert_eq!(fs::read_dir(&library)?.count(), 0);
            }
        }
        Ok(())
    }

    #[test]
    fn sdk_request_is_explicit_offline_and_only_run_is_writable() {
        let td = tempfile::tempdir().unwrap();
        let project = td.path().join("project");
        let root = project.join("workspace").join("run");
        fs::create_dir_all(&root).unwrap();
        let program = std::env::current_exe().unwrap();
        let library = td.path().join("library");
        fs::create_dir(&library).unwrap();
        #[cfg(windows)]
        if std::env::var_os("SystemRoot").is_none() {
            return;
        }
        let r = request(
            Backend::host().unwrap(),
            &program,
            &["hello".into()],
            &root,
            &[project.clone(), library.clone()],
            Duration::from_secs(2),
        )
        .unwrap();
        let policy = r.filesystem.unwrap();
        assert_eq!(policy.readwrite_paths, vec![native_path(&root).unwrap()]);
        assert_eq!(policy.readonly_paths, vec![native_path(&program).unwrap()]);
        assert_eq!(
            policy.denied_paths,
            vec![
                native_path(&project).unwrap(),
                native_path(&library).unwrap()
            ]
        );
        let network = r.network.unwrap();
        assert_eq!(network.egress.unwrap().default, Some(NetworkAction::Deny));
        assert_eq!(
            network.ingress.unwrap().host_loopback,
            Some(NetworkAction::Deny)
        );
        assert!(network.runtime_config.is_none());
        assert_eq!(r.inherit_default_environment, Some(false));
        assert!(r.ui.unwrap().disable);
    }
}
