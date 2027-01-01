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

/// Runtime audit is deliberately distinct from a policy hash, denied-access
/// diagnostic, or before/after mutation inventory. Nothing in this build
/// can prove complete allowed/denied file read, write and delete coverage.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum FileAccessAuditStatus { Unavailable }
pub const fn file_access_audit_status()->FileAccessAuditStatus{FileAccessAuditStatus::Unavailable}
/// Host-only fail-closed fence for any result release requiring complete
/// audited execution. A caller's report or flag cannot create authority.
pub fn require_verified_file_access_audit()->Result<()>{
    anyhow::bail!("Complete verified file access audit unavailable")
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
/// Process-local observations from a fixed kernel status file, never a
/// claim of actual MXC enforcement or proof of the cause of a failed probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeccompObservation {
    Inactive,
    Strict,
    Filter,
    Unknown,
    NotApplicable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessToggle {
    On,
    Off,
    Unknown,
    NotApplicable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProcessRestrictions {
    pub seccomp: SeccompObservation,
    pub no_new_privileges: ProcessToggle,
}
impl ProcessRestrictions {
    fn inspect() -> Self {
        #[cfg(target_os = "linux")]
        {
            use std::io::Read;
            const CAP: usize = 32 * 1024;
            let mut bytes = Vec::new();
            if let Ok(file) = std::fs::File::open("/proc/self/status") {
                if file.take(CAP as u64 + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() <= CAP
                {
                    if let Ok(status) = std::str::from_utf8(&bytes) {
                        return linux_process_restrictions(status);
                    }
                }
            }
            Self { seccomp: SeccompObservation::Unknown, no_new_privileges: ProcessToggle::Unknown }
        }
        #[cfg(not(target_os = "linux"))]
        Self { seccomp: SeccompObservation::NotApplicable, no_new_privileges: ProcessToggle::NotApplicable }
    }
}
#[cfg(target_os = "linux")]
fn linux_process_restrictions(status: &str) -> ProcessRestrictions {
    // Only exact fields; duplicate/malformed values are unknown. Never
    // return/log the process status text, IDs, environment or other fields.
    let exact = |key: &str| -> Option<u8> {
        let mut values = status.lines().filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == key).then_some(value.trim())
        });
        let value = values.next()?;
        if values.next().is_some() {
            return None;
        }
        match value {
            "0" => Some(0), "1" => Some(1), "2" => Some(2), _ => None,
        }
    };
    ProcessRestrictions {
        seccomp: match exact("Seccomp") {
            Some(0) => SeccompObservation::Inactive,
            Some(1) => SeccompObservation::Strict,
            Some(2) => SeccompObservation::Filter,
            _ => SeccompObservation::Unknown,
        },
        no_new_privileges: match exact("NoNewPrivs") {
            Some(0) => ProcessToggle::Off,
            Some(1) => ProcessToggle::On,
            _ => ProcessToggle::Unknown,
        },
    }
}
/// Owner-local report, usable without opening any literature or project
/// store. Even apparently favorable host facts cannot authorize execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecutionDiagnostic {
    pub host: HostPrerequisites,
    pub process: ProcessRestrictions,
    pub program_available: bool,
    pub network_available: bool,
    pub native_containment_verified: bool,
    pub separate_network_approval_required: bool,
}
impl ExecutionDiagnostic {
    pub fn inspect() -> Self {
        let host = HostPrerequisites::inspect();
        Self {
            program_available: host.build.program_available(),
            network_available: host.build.network_available(),
            host,
            process: ProcessRestrictions::inspect(),
            native_containment_verified: false,
            separate_network_approval_required: true,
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
    LegacyOfflineSelfTestPassedAdmissionHeld,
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
    Ok(if text.starts_with("legacy offline containment self-test passed, but ") && text.ends_with("; execution disabled") {
        ProbeObservation::LegacyOfflineSelfTestPassedAdmissionHeld
    } else if text.contains("runtime feature not built") {
        ProbeObservation::RuntimeFeatureAbsent
    } else if text.contains("netlink_route")
        || text.contains("namespace") && text.contains("operation not permitted")
    {
        ProbeObservation::HostNamespaceDenied
    } else if text.contains("host preflight denied")
        || text.contains("trusted host path")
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
    fn mxc_owner_diagnostic_cannot_grant_even_favorable_host_facts() {
        let diagnostics = ExecutionDiagnostic::inspect();
        assert!(!diagnostics.program_available);
        assert!(!diagnostics.network_available);
        assert!(!diagnostics.native_containment_verified);
        assert!(diagnostics.separate_network_approval_required);
        let json = serde_json::to_value(diagnostics).unwrap();
        assert_eq!(json["host"]["build"]["sdk"], REVIEWED_MXC_SDK);
        assert_eq!(json["host"]["build"]["contract"], REVIEWED_MXC_CONTRACT);
        assert_eq!(json["program_available"], false);
        assert_eq!(json["network_available"], false);
        assert!(json.get("process").is_some());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn mxc_process_restrictions_are_only_bounded_observations() {
        let v = linux_process_restrictions("Name:\tSYNTHETIC_PRIVATE_NAME\nSeccomp:\t2\nNoNewPrivs:\t1\n");
        assert_eq!(v.seccomp, SeccompObservation::Filter);
        assert_eq!(v.no_new_privileges, ProcessToggle::On);
        assert!(!serde_json::to_string(&v).unwrap().contains("SYNTHETIC_PRIVATE_NAME"));
        let v = linux_process_restrictions("Seccomp: 0\nNoNewPrivs: 0\n");
        assert_eq!(v.seccomp, SeccompObservation::Inactive);
        assert_eq!(v.no_new_privileges, ProcessToggle::Off);
        let v = linux_process_restrictions("Seccomp: 0\nSeccomp: 2\nNoNewPrivs: 2\n");
        assert_eq!(v.seccomp, SeccompObservation::Unknown);
        assert_eq!(v.no_new_privileges, ProcessToggle::Unknown);
        let v = linux_process_restrictions("Seccomp_filters: 2\n");
        assert_eq!(v.seccomp, SeccompObservation::Unknown);
        assert_eq!(v.no_new_privileges, ProcessToggle::Unknown);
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
        let held=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"detail":"Legacy offline containment self-test passed, but Linux MXC execution held pending native containment acceptance; execution disabled"}"#;
        assert_eq!(classify_legacy_probe(ExecutionBackend::Bubblewrap,2,held).unwrap(),ProbeObservation::LegacyOfflineSelfTestPassedAdmissionHeld);
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap,0,held).is_err());
        let redacted=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"detail":"Host preflight denied; native containment unverified"}"#;
        assert_eq!(classify_legacy_probe(ExecutionBackend::Bubblewrap,2,redacted).unwrap(),ProbeObservation::HostPreflightDenied);
        let duplicate=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"ready":true,"detail":"ambiguous"}"#;
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap, 0, duplicate).is_err());
        let unknown=br#"{"sdk_version":"1.3.0","contract":"1.0.0","backend":"bubblewrap","ready":false,"detail":"failed","secret":"synthetic"}"#;
        assert!(classify_legacy_probe(ExecutionBackend::Bubblewrap, 2, unknown).is_err());
    }
}
