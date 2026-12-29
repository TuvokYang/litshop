# MXC project execution: native acceptance boundary

This desktop build does not package or register a program-run provider, and does not enable network execution. The read-only Agent tool-policy status is not a selectable tool, launch permission or claim that a sandbox is present. Existing project-scoped file tools and external trusted ACP agent processes are separate capabilities; an ACP process is not thereby MXC-contained.

## Actual implementation and evidence

The optional branch feature/mxc-execution (424bf90) contains the independent Litshop helper using the pinned Microsoft mxc-sdk 1.3.0, stable request contract 1.0.0, no default experimental SDK features. It constructs a review of exact program identity/hash, literal argv, selected input hashes, fresh writable run directory, independent project-control and literature denial roots, sanitized child environment, bounded output, timeout and cancellation. No arbitrary shell or unsandboxed fallback. The diagnostic binary accepts only its native self-test; there is no desktop workload IPC/ACP endpoint in this branch.

Earlier isolated component results: Linux default and SDK-feature contract tests passed; the real Linux Bubblewrap launch was refused before workload execution because the host kernel denied the private networking namespace operation (NETLINK_ROUTE). Windows GNU typechecking passed; native link failed on Microsoft's official OneCore_apiset import library in the MinGW sysroot. No Windows native ProcessContainer containment has been accepted. A printed positive legacy self-test is not authorization and cannot enable a program-run tool in the desktop.

In this build, the owner-local diagnostic module reports fixed-path Linux Bubblewrap installation facts and user-namespace sysctl facts without launching anything or changing the system. It can classify the old bounded SDK helper report without retaining raw error details. It never enables execution/networking, even if the reported self-test is positive; external report provenance must not be trusted.

## Linux native acceptance

The official v1.3.0 Bubblewrap backend documents an ordinary supported x64/AArch64 Linux host with kernel user namespaces, distro Bubblewrap 0.5+ for baseline constraints and stronger filesystem/overlay prerequisites for some requests. The separately reviewed helper additionally requires a trusted non-user-writable system executable and sanitized fixed system PATH. Installing Bubblewrap or reading nonzero sysctls does not prove NS/seccomp/kernel restrictions sufficient.

On a suitable owner-approved, ordinary non-root desktop test host, build the pinned optional SDK helper with its locked dependency file, launch its exact offline probe from a clean private temporary environment, and require the real negative and positive containment checks. Do not loosen the current cloud sandbox, change usernamespace/host policy, elevate the Agent, disable seccomp, or share the host network namespace as a workaround. If unavailable, keep program-run disabled. Acceptance also needs exact permitted input/output identity, denied sibling/project-control/library and other local data, independent environment credential canaries, native process-tree termination under timeout/cancel and bounded pipes. Do not stage untrusted output into the literature library automatically.

## Windows native acceptance: security hold

Use a supported updated Windows 11 x64 host, native MSVC and official Windows SDK import libraries with the pinned SDK. The v1.3.0 upstream reference lists baseline Process Isolation builds 26100.9278 (24H2), 26200.9278 (25H2), 26300.9550 (26H2) and 28000.2804 (26H1); baseline build information is advisory, not proof the necessary native denied-path contract can enforce an exact request. Exact request capability probing is required; a warning, DACL augmentation, missing native path denial or unsupported tier refuses. Use the SDK's official native PSEC contract; do not switch to AppContainer/DACL mutation, Windows Sandbox/WSL/VM as an unreviewed fallback, or build a substitute import library to bypass the native link boundary.

Two recent upstream Windows ProcessContainer reports are directly relevant to the user's required independent network authorization and credential isolation:

- [MXC issue #1930](https://github.com/microsoft/mxc/issues/1930), backlog/open (reported Dec 4, 2026): host-mediated WebDAV/network traffic can occur despite a declared egress deny policy. The report refers to an upstream main build, not a demonstrated run of our pinned helper; applicability to the pinned version is unresolved.
- [MXC issue #1670](https://github.com/microsoft/mxc/issues/1670), open (reported Nov 4, 2026): persistent user environment values in the registry reportedly remain readable even with a clean process environment; a second participant reproduced it. The existing helper's ordinary environment-vector canary does not establish that separate boundary.

Treat these as independent security blockers, not extrapolated proof that every PSEC build is affected. Do not enable Windows program execution based on a positive direct socket/environment legacy test. Require supported upstream remediation or documented native enforcement, and independent negative host-service-mediated egress and persistent credential-isolation tests in a disposable controlled test account/host with synthetic data and authorized local sinks. Never inspect real user credential values, change Windows services/ACLs, or attempt to bypass existing security controls. Retest all original path/network/lifecycle constraints on the exact Windows build and helper digest. A compile, linked executable, or PSEC platform probe alone is insufficient.

## Network authorization is a separate gate

The separate helper models an explicit review-bound TCP IP/port grant but currently refuses network-enabled execution even with owner approval. MXC v1.3.0 documents Linux directional network policies, requiring additional supported user-space network tooling and kernel enforcement for ruleful egress. This is not the same as proving the Litshop integration enforces a reviewed endpoint; do not treat environment proxy variables or an application proxy alone as a sandbox. A future network-enabled backend must pass independent exact-deny/allow endpoint tests (including absence of alternate network paths), have native routing/credential isolation accepted, and bind each allow grant to the exact program, inputs, run, destination and deadline. Network must remain off by default; a separate grant cannot convert an unverified sandbox into a permitted workload.

## Primary references

- [Microsoft MXC v1.3.0 Rust SDK](https://github.com/microsoft/mxc/blob/v1.3.0/src/mxc-sdk/README.md)
- [MXC v1.3.0 Linux Bubblewrap backend](https://github.com/microsoft/mxc/blob/v1.3.0/docs/backends/bwrap/bubblewrap-backend.md)
- [MXC v1.3.0 Windows build support](https://github.com/microsoft/mxc/blob/v1.3.0/docs/backends/process-container/os-version-support.md)
- [Microsoft MXC platform support and native policy testing](https://learn.microsoft.com/en-us/windows/apps/develop/mxc/platform-support)
- [Microsoft Windows SDK umbrella libraries](https://learn.microsoft.com/en-us/windows/desktop/apiindex/windows-umbrella-libraries)
