//! Owner-local MXC capability diagnostics. This build does not ship the
//! separate SDK helper/sandbox or an ACP execution provider. Neither host
//! metadata nor a reported self-test can create a launch authorization.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const REVIEWED_MXC_SDK: &str = "1.3.0";
pub const REVIEWED_MXC_CONTRACT: &str = "1.0.0";
const PROBE_REPORT_LIMIT: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionBackend {
    Bubblewrap,
    WindowsPsec,
    Unsupported,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionBlock {
    /// The separately tested SDK component is not integrated or distributed
    /// with this desktop build. A helper on PATH is not a trusted component.
    NotPackaged,
    /// Independent upstream reports of host-service network and persistent
    /// registry credential exposure remain unresolved for Windows PSEC.
    WindowsPsecSecurityHold,
    UnsupportedPlatform,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExecutionAvailability {
    pub backend: ExecutionBackend,
    pub block: ExecutionBlock,
    pub sdk: &'static str,
    pub contract: &'static str,
}
impl ExecutionAvailability {
    /// Compile-time truth for the current desktop, no process or I/O.
    pub fn current_build() -> Self {
        let backend = if cfg!(windows) {
            ExecutionBackend::WindowsPsec
        } else if cfg!(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )) {
            ExecutionBackend::Bubblewrap
        } else {
            ExecutionBackend::Unsupported
        };
        Self::for_backend(backend)
    }
    fn for_backend(backend: ExecutionBackend) -> Self {
        let block = match backend {
            ExecutionBackend::WindowsPsec => ExecutionBlock::WindowsPsecSecurityHold,
            ExecutionBackend::Bubblewrap => ExecutionBlock::NotPackaged,
            ExecutionBackend::Unsupported => ExecutionBlock::UnsupportedPlatform,
        };
        Self {
            backend,
            block,
            sdk: REVIEWED_MXC_SDK,
            contract: REVIEWED_MXC_CONTRACT,
        }
    }
    pub fn program_available(&self) -> bool {
        false
    }
    pub fn network_available(&self) -> bool {
        false
    }
}

/// Advisory fixed-system-path observations only, no version command, sandbox
/// launch, network request, privilege change or inherited Agent PATH lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Prerequisite {
    Present,
    Missing,
    Disabled,
    Unsafe,
    Unknown,
    NotApplicable,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostPrerequisites {
    pub build: ExecutionAvailability,
    pub system_bubblewrap: Prerequisite,
    pub user_namespace_limit: Prerequisite,
    pub unprivileged_user_namespaces: Prerequisite,
}
impl HostPrerequisites {
    pub fn inspect() -> Self {
        let build = ExecutionAvailability::current_build();
        #[cfg(target_os = "linux")]
        if build.backend == ExecutionBackend::Bubblewrap {
            return Self {
                build,
                system_bubblewrap: linux_bwrap(),
                user_namespace_limit: linux_sysctl("/proc/sys/user/max_user_namespaces"),
                unprivileged_user_namespaces: linux_sysctl(
                    "/proc/sys/kernel/unprivileged_userns_clone",
                ),
            };
        }
        Self {
            build,
            system_bubblewrap: Prerequisite::NotApplicable,
            user_namespace_limit: Prerequisite::NotApplicable,
            unprivileged_user_namespaces: Prerequisite::NotApplicable,
        }
    }
}
#[cfg(target_os = "linux")]
fn linux_bwrap() -> Prerequisite {
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    // Matches the existing separate helper's strictly reviewed system
    // installation policy. Never resolve the Agent PATH or run bwrap here.
    let mut final_file = None;
    for path in ["/usr", "/usr/bin", "/usr/bin/bwrap"] {
        let m = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Prerequisite::Missing,
            Err(_) => return Prerequisite::Unknown,
        };
        if m.file_type().is_symlink()
            || m.uid() == unsafe { libc::geteuid() }
            || m.permissions().mode() & 0o022 != 0
        {
            return Prerequisite::Unsafe;
        }
        if path.ends_with("/bwrap") {
            final_file = Some(m);
        } else if !m.is_dir() {
            return Prerequisite::Unsafe;
        }
    }
    match final_file {
        Some(m) if m.is_file() && m.nlink() == 1 && m.permissions().mode() & 0o111 != 0 => {
            Prerequisite::Present
        }
        Some(_) => Prerequisite::Unsafe,
        None => Prerequisite::Unknown,
    }
}
#[cfg(target_os = "linux")]
fn linux_sysctl(path: &'static str) -> Prerequisite {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Prerequisite::Unknown,
    };
    let mut bytes = Vec::new();
    if file.take(33).read_to_end(&mut bytes).is_err() || bytes.len() > 32 {
        return Prerequisite::Unknown;
    }
    match std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        Some(0) => Prerequisite::Disabled,
        Some(_) => Prerequisite::Present,
        None => Prerequisite::Unknown,
    }
}

/// Legacy helper output is diagnostic evidence only. Do not log raw detail:
/// the native error can include paths, arguments or environment values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeObservation {
    LegacyOfflineSelfTestPassed,
    RuntimeFeatureAbsent,
    HostNamespaceDenied,
    HostPreflightDenied,
    PsecRequestUnavailable,
    NativeContainmentFailed,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum WireBackend {
    Bubblewrap,
    ProcessContainer,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireProbe {
    sdk_version: String,
    contract: String,
    backend: Option<WireBackend>,
    ready: bool,
    detail: String,
}
/// Parse a report from the prior standalone MXC diagnostic binary, not a
/// launch token. Does NOT authenticate its provenance or change availability.
/// A legacy positive self-test is insufficient for native security acceptance.
pub fn classify_legacy_probe(
    expected: ExecutionBackend,
    exit_code: i32,
    stdout: &[u8],
) -> Result<ProbeObservation> {
    ensure!(
        !stdout.is_empty() && stdout.len() <= PROBE_REPORT_LIMIT,
        "MXC diagnostic size invalid"
    );
    let report: WireProbe =
        serde_json::from_slice(stdout).map_err(|_| anyhow::anyhow!("Malformed MXC diagnostic"))?;
    ensure!(
        report.sdk_version == REVIEWED_MXC_SDK && report.contract == REVIEWED_MXC_CONTRACT,
        "Unreviewed MXC diagnostic version"
    );
    let same = matches!(
        (expected, report.backend.as_ref()),
        (ExecutionBackend::Bubblewrap, Some(WireBackend::Bubblewrap))
            | (
                ExecutionBackend::WindowsPsec,
                Some(WireBackend::ProcessContainer)
            )
            | (ExecutionBackend::Unsupported, None)
    );
    ensure!(same, "MXC diagnostic backend differs");
    ensure!(
        (report.ready && exit_code == 0) || (!report.ready && exit_code == 2),
        "Inconsistent MXC diagnostic exit state"
    );
    ensure!(
        !report.detail.is_empty() && report.detail.len() <= 4096,
        "Invalid MXC diagnostic detail"
    );
    if report.ready {
        return Ok(ProbeObservation::LegacyOfflineSelfTestPassed);
    }
    let text = report.detail.to_ascii_lowercase();
    Ok(if text.contains("runtime feature not built") {
        ProbeObservation::RuntimeFeatureAbsent
    } else if text.contains("netlink_route")
        || text.contains("namespace") && text.contains("operation not permitted")
    {
        ProbeObservation::HostNamespaceDenied
    } else if text.contains("trusted host path")
        || text.contains("clean system32 path")
        || text.contains("unsafe host runtime environment")
        || text.contains("untrusted bubblewrap")
    {
        ProbeObservation::HostPreflightDenied
    } else if text.contains("psec") {
        ProbeObservation::PsecRequestUnavailable
    } else {
        ProbeObservation::NativeContainmentFailed
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mxc_availability_reports_never_authorize_program_or_network() {
        for backend in [
            ExecutionBackend::Bubblewrap,
            ExecutionBackend::WindowsPsec,
            ExecutionBackend::Unsupported,
        ] {
            let status = ExecutionAvailability::for_backend(backend);
            assert!(!status.program_available() && !status.network_available());
        }
        let status = HostPrerequisites::inspect();
        assert!(!status.build.program_available() && !status.build.network_available());
    }
    #[test]
    fn mxc_availability_diagnostics_are_bounded_and_not_authority() {
        let failed=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"detail":"NETLINK_ROUTE: Operation not permitted; PRIVATE_PATH"}"#;
        assert_eq!(
            classify_legacy_probe(ExecutionBackend::Bubblewrap, 2, failed).unwrap(),
            ProbeObservation::HostNamespaceDenied
        );
        assert!(classify_legacy_probe(ExecutionBackend::WindowsPsec, 2, failed).is_err());
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap, 0, failed).is_err());
        let passed=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"process_container","ready":true,"detail":"self-test pass"}"#;
        assert_eq!(
            classify_legacy_probe(ExecutionBackend::WindowsPsec, 0, passed).unwrap(),
            ProbeObservation::LegacyOfflineSelfTestPassed
        );
        assert_eq!(
            ExecutionAvailability::for_backend(ExecutionBackend::WindowsPsec).block,
            ExecutionBlock::WindowsPsecSecurityHold
        );
        assert!(classify_legacy_probe(ExecutionBackend::WindowsPsec, 2, passed).is_err());
        assert!(classify_legacy_probe(
            ExecutionBackend::Bubblewrap,
            2,
            &vec![0; PROBE_REPORT_LIMIT + 1]
        )
        .is_err());
        let duplicate=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"ready":true,"detail":"ambiguous"}"#;
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap, 0, duplicate).is_err());
        let unknown=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"detail":"failed","secret":"synthetic"}"#;
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap, 2, unknown).is_err());
    }
}
