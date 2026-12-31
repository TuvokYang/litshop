# Litshop MXC execution component

This is a separate, optional native acceptance component. Production workload
admission is held on every backend in this checkpoint. It does **not** turn
ACP into a shell, expose an MCP endpoint, accept agent-provided host roots, or
make unrestricted process execution a fallback. The desktop workspace's
Cargo lock and default build are intentionally independent.

## Provenance

- Official Microsoft `mxc-sdk = "=1.3.0"`, default SDK features disabled.
- Stable MXC request contract: **1.0.0**.
- The crates.io checksum in this component's Cargo.lock is
  `1b9508c18a318faae087d16f71a58136308078dd9ea6a381236958b72fd5fba4`.
- Source of truth: [Microsoft MXC v1.3.0 release](https://github.com/microsoft/mxc/releases/tag/v1.3.0),
  [Rust SDK documentation at v1.3.0](https://github.com/microsoft/mxc/blob/v1.3.0/src/mxc-sdk/README.md),
  [stable policy contract](https://github.com/microsoft/mxc/blob/v1.3.0/docs/containment-policy/1.0.0/policy.md), and
  [Microsoft platform support](https://learn.microsoft.com/en-us/windows/apps/develop/mxc/platform-support).
- The SDK is an MIT-licensed dependency; no upstream source, executable assets,
  generated test data, or SDK release bundles are vendored here. Litshop's own
  implementation follows the repository license.

## Building and checking capability

From this component directory:

```sh
cargo test --locked
cargo test --locked --features runtime
cargo build --locked --features runtime
```

The default binary returns status 2 for the probe because the runtime feature is
absent. The runtime-feature binary has a fixed synthetic capability diagnostic
entry point:

```text
litshop-mxc --probe
```

Launch the dedicated helper from a trusted, clean operating-system environment.
On Linux the host PATH must be exactly
`/usr/bin:/bin:/usr/sbin:/sbin`, with no dynamic-loader overrides; it uses a
reviewed non-user-writable system `/usr/bin/bwrap` (no user PATH search or
alternative sandbox fallback). For example, an owner-controlled native launcher
can use `env_clear()` and populate only that PATH and its private temporary
directory. On Windows, use the canonical native SystemRoot and System32-only
PATH, no inherited credential/proxy variables, and a trusted local helper
executable. Do not set the GUI's environment globally. The helper requires a
regular, single-link native executable; packaging should deliver a copied,
verified binary (not a multiply linked build artifact).

`--probe` constructs its own fresh synthetic fixture; the actual SDK starts
the selected native containment and runs the component's own harmless probe
child. It verifies exact literal argument roundtrip, a write inside the private
run directory, denied read/write access to canaries in the entire protected
project-control ancestor, sibling workspace and separate synthetic literature
root, denied file creation in each of those locations, denied host loopback,
no inherited credential/proxy environment, and a different network namespace
on Linux. Physical canaries and forbidden paths are checked afterwards.
On Linux, the same fixed probe additionally checks distinct network, mount, PID, IPC and user namespace identities and synthetic
filesystem/abstract Unix socket isolation. It exercises both SDK cancellation and timeout against a harmless
nested copy of the diagnostic binary producing a bounded heartbeat file. It
requires a real descendant to have written in the run directory, an expected
terminal SDK state, and stable heartbeat contents shortly after teardown while
the child would otherwise still be running. This checks observed descendant
write quiescence, **not** complete arbitrary process-tree isolation or proof
against every OS/SDK flaw. The descendant naturally stops after six seconds;
there is no arbitrary program or shell exposed by this acceptance operation.
These additional checks run only after the original containment probe passes.
Any missing socket, namespace, child or teardown witness fails closed. The
Windows diagnostic is unchanged and remains admission-held.

This is a minimum capability gate, not a proof against every OS or SDK flaw.
A successful legacy probe on either backend returns 2, `ready: false`, and
an explicit admission-held diagnosis; no workload token is returned. A
failed probe also returns 2 with a bounded diagnostic category. Raw SDK error
details (which may include private paths or environment values) are not
printed. Merely detecting Bubblewrap, a Windows OS version, a PSEC library,
or passing these basic canaries **does not** establish production capability.

For an ordinary authorized Linux test host, build with the commands above.
Use a clean private helper copy because Cargo's top-level executable can be
hard-linked to its intermediate. Example from this component directory:

```sh
probe_dir=$(mktemp -d)
cp target/debug/litshop-mxc "$probe_dir/litshop-mxc"
env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="$probe_dir" "$probe_dir/litshop-mxc" --probe
```

The probe creates only synthetic inputs and never opens the user's library.
The app's separate `litshop mxc-status` command reports advisory native
prerequisites without launching any helper or opening a library. A
favourable report is not an authorization to execute. Test hosts must be
normally configured and approved; do not use privilege escalation or relax
namespace, network, filesystem or sandbox policy to obtain a passing probe.

Linux selects only MXC Bubblewrap. Windows diagnostic selection uses only
native ProcessContainer with an exact-request PSEC capability probe,
including native denied-path support and no DACL augmentation or warnings.
**Windows workload execution is held regardless of a legacy probe pass**:
upstream reports of possible host-mediated egress and persistent registry
credential exposure remain unresolved for Litshop's required isolation
boundary ([MXC #1930](https://github.com/microsoft/mxc/issues/1930),
[MXC #1670](https://github.com/microsoft/mxc/issues/1670)). They pertain to
reported upstream builds, not a demonstrated exploit in this pinned helper.
The legacy probe can still be used to observe harmless native self-test
behavior, but returns ready:false/None on Windows and execution independently
refuses before staging. Releasing this hold requires accepted upstream
remediation or independently established native enforcement and controlled
synthetic negative tests on the exact supported native host. Do not alter
host services, ACLs, privileges or sandbox policy as a workaround.
Supported Windows 11/PSEC prerequisites depend on the installed OS update and
administrative policy. macOS and other backends are not enabled by this
component. Official SDK host diagnostics, including Required diagnostics on
eligible Windows builds, are separate from workload network containment;
the SDK telemetry preference cannot override OS-required diagnostics.

## Application integration contract

1. Construct `ProjectBinding` only from the actual host-side
   `StudyProject` identifier and its validated managed workspace/library.
   Retain the existing exclusive workspace lease through staging and execution;
   this small component does not replace the project store or its file
   transaction journal.
2. Create a `RunReview` with explicitly reviewed native program, literal
   argv, timeout, relative input file list and `NetworkIntent::Denied`.
   Present its complete `ReviewSummary` in the owner UI. No creation or
   program launch occurs at review time. Program SHA-256 and input SHA-256
   identities are bound; symlinks, hardlinks, mount crossings, project
   metadata/control paths, overlapping library roots, and reserved device
   names fail closed. Reviewed native executables generated in a project can
   be staged like other selected inputs.
3. The owner may approve the exact review. A network request requires a
   distinct `NetworkGrant` bound to that exact review and one explicit
   public IP/TCP port. **Network execution remains unavailable** in this
   alpha component, even with approval. Bubblewrap's direct destination
   allowlist is not established; Windows direct allowlist containment has not
   been accepted on a native machine. There is no permissive fallback.
4. Build the dedicated native helper using the pinned runtime feature.
   `capability_probe()` is intended for that helper process, not the GUI
   process or arbitrary executable. The actual self-test internally
   constructs a diagnostic witness, but this checkpoint never exports a
   `Runtime` and independently denies `Runtime::execute` before staging.
   Future integration must retain review authority and use private IPC
   only after accepted native containment. **The diagnostic executable
   exposes no workload invocation CLI/service or ACP tool.** Items 5–7
   describe the retained staging/serialization implementation, not an
   enabled runtime or a passed containment test.
5. A fresh private `run-*` directory under the exact managed workspace is
   the only persistent writable filesystem grant. The entire project-control
   ancestor and entire literature root are explicitly denied, with only the
   fresh nested run directory granted read/write access. The self-test must
   confirm these nested policy semantics on the native backend. Explicitly
   selected inputs are copied into it at reviewed hashes. The exact native executable is
   revalidated; the SDK receives an explicit deny-all egress/ingress/host
   loopback policy, disabled UI/clipboard/input injection, explicit sanitized
   child environment, and a bounded timeout. Linux additionally exposes its
   normal read-only system runtime and private virtual filesystems; these are
   not grants to other project or literature data. The pinned Linux SDK also
   read-only binds `/etc`, `/usr/share` and standard executable/library
   directories. Read-only does not imply confidentiality: a deployment must
   independently verify those mounts contain no secrets or host-mediated
   service paths before changing the admission hold. Windows uses the minimal
   explicitly required environment with private LOCALAPPDATA/TEMP in the run.
6. Linux's official Bubblewrap implementation internally launches
   `/bin/sh -c`. Litshop does not accept shell source: it generates one fixed
   `exec` operation from single-quoted exact tokens (including quotes,
   spaces, metacharacters and Unicode) and rejects control characters. The
   Windows native backend uses CreateProcess-style argv quoting, not CMD or
   PowerShell. Direct shell interpreters and script wrappers are rejected.
7. Output streams are drained concurrently and capped (2 MiB per stream),
   with explicit truncation, timeout and cancellation results; staged and
   potentially untrusted output is retained on an attempted launch. Host
   integration records ReviewSummary/RunResult in the existing provenance
   journal. Nothing is automatically promoted to the literature library or
   project metadata. A path alone is not a sandbox. The host revalidates
   identities and holds inspected directory/file handles through execution;
   Linux uses root-relative openat2 with no symbolic links or magic links,
   and Windows uses handle identity checks and restrictive sharing. The
   native SDK still consumes paths: a malicious same-user host process
   manipulating them concurrently is outside the threat model, not a
   race-free guarantee. Retain the exclusive workspace lease and treat
   untrusted output as data.

## Validation and present limitations

- The pinned Rust SDK actually compiled, and the runtime-feature Linux tests
  exercised literal argument serialization and review binding, unsafe paths,
  source mutation, project-native executable staging, bounded capture, and
  explicit offline policy construction.
- The Windows GNU target typecheck compiles the same SDK-backed component and
  the Windows native argument-parsing test. Linking with the Linux MinGW
  sysroot failed because the official SDK requires the OneCore_apiset
  import library. Use the supported native Windows SDK/toolchain and PSEC
  host for acceptance; native Windows containment and parser execution
  are not yet demonstrated.
- The real SDK capability probe on the development Linux cloud host returned
  a Bubblewrap backend error: the kernel denied the loopback NETLINK_ROUTE
  operation needed to establish the private network namespace. Capability
  remained false and the process returned 2. No workload ran unsandboxed.
- Actual successful containment (including termination and policy probes) and
  resource behavior need acceptance on each supported native host before
  exposing execution as available in the app. This component is not a promise
  of untested Windows or Linux sandbox functionality; it fails closed.
