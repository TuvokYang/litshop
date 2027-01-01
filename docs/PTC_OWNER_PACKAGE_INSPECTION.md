# Owner inspection of research PTC packages

This feature exposes one read-only inspection in the existing research
tool-plugin settings dialog. Existing declarative recipe selection and
future-session pins continue unchanged. This is **not** registration,
compilation, diagnostic-log creation, execution, migration or a new tool
grant.

An owner explicitly supplies a portable `ptc_*` tool ID, not a root or
arbitrary path. The current research selection and library, physical
workspace binding, existing workspace/tmp proof, and exact outer
`.agents/tools/<id>` package are checked. The workspace is reviewed for
read-only access; it is not created or prepared by inspection. Bounded
outer name observation rejects ambiguous case/same-name JSON candidates,
and the existing legacy inner collision check remains. The exact manifest
and entry are read by the existing confined package reader; selected bytes,
scope and currentness are rechecked before yielding the observation.

The local owner can see the complete bounded decoded manifest, language,
authored version, relative manifest and entry names, and the exact
manifest/source/package commitments. The intended
`.agents/tools/<id>/log/compile.log` is explicitly labeled a *planned path*,
not a discovered log or a compile receipt. Neither source bodies nor log
contents, absolute device locations or raw failures are displayed. The
current managed disclosure guard checks the full raw and decoded package
inputs and the displayed metadata at observation, with a further
disclosure check at GUI release/render. No authorization is obtained from
this metadata. The dialog labels it a snapshot, not a continuing proof of
current disk contents; inspect again after edits.

The existing outer compiler/runtime precondition remains unavailable. No
managed compiler identity or separately reviewed executable worker is
invented, no provider/network/process is started, and there is no
executable enable button. An unavailable or invalid package is reported as
a bounded typed status (current scope, workspace, scratch, absent/unsafe
package, ambiguous names, legacy conflict, invalid contents, disclosure
withheld or changed observation); raw exceptions are never displayed.

## Source acceptance plan

On a canonical writable Linux local filesystem:

`cargo check --locked --offline -p litshop-research -p litshop-gui --tests -j1`

Run the Research lib `study_ptc_compiler::outer_package::tests::`
filter (six tests including both new real-filesystem fixtures), with
fresh isolated configuration/temp. Also run previous outer migration and
owner compile-preview fixtures, existing declarative PTC recipe/pin
regressions, and GPUI
`agent_ui::ptc_tools_ui::owner_package_inspection_tests::`.
The two new fixtures verify exact decoded manifest and no log/source
mutation, revoked disclosure and invalid-ID refusal, missing/ambiguous/
invalid package distinctions. These are source additions pending actual
linked tests; physical desktop interaction, compiler execution, and
executable tool activation are not claimed.

## Compile-only implementation boundary (Alpha 82 merge)

The fixed host drivers in `study_ptc_compiler/compiler.cjs` and
`compiler.py` already implement real checks: TypeScript 5.7.3 verifies the
compiler JS and four declaration file hashes, uses only an in-memory source
and declaration map with no project imports/plugins/install, then emits
CommonJS bytes. Python uses isolated `-I -S -B`, parses and compiles the
source without running module code. Neither driver executes the checked
plugin. The existing opt-in Rust integration tests are:
`study_ptc_compiler::tests::` with exact absolute trusted test-only
`LITSHOP_TEST_PTC_NODE`, `LITSHOP_TEST_PTC_TS_LIB`, and
`LITSHOP_TEST_PTC_PYTHON` paths and `--include-ignored`.
These fixtures are not installation receipts or a native owner action.

The current outer inspector cannot invoke those checks yet:

* `PtcCompiler::from_managed_root` computes the prospective managed slot
  paths; it does not authenticate a current installed executable or consume
  an owner launch review. The existing ACP Agent installer verifies its own
  per-Agent installed packages, not this standalone PTC Python/TypeScript
  layout. The TS driver hashes its library contents but this does not
  authenticate the interpreter that runs it.
* `PtcCompiler::compile` uses the legacy INNER workspace package and
  diagnostic writer. Reusing it on an outer research directory would
  bypass the intended independent `OuterPtcPackageRead` boundary. That
  boundary currently supports only fixed source members, not a
  no-follow, current-package-bound write of `log/compile.log`.
* The legacy compiler creates an OS temporary directory for its CWD.
  The separate Linux-only `compiler_scratch` module now prepares the
  existing exact inner `workspace/tmp` from a live, lease-bound
  `TemporaryDirectoryProof` through the existing no-follow, private
  Linux directory reader. It holds and revalidates the directory and
  binds a child working directory by `fchdir` on a retained CLOEXEC
  descriptor, not a path. It has no production spawn method, no raw
  process authority, and no Windows/macOS claim. The legacy compiler
  entry is not switched until the actual managed toolchain and owner
  admission are available. The held descriptor guards against redirecting
  a selected working directory to a different directory; it is not a
  sandbox or a guarantee against non-cooperating same-user rename after
  the last live check.

The next native compile-only action must bind the exact inspected outer
manifest/source bytes and owner/project/generation, existing scratch identity,
and a genuinely reviewed installed interpreter plus pinned TS library.
It must use the existing fixed drivers on the immutable reviewed bytes,
obtain a safe process working-directory witness for `workspace/tmp`, and
persist only the bounded fixed diagnostic codes/positions to the exact
outer package's `log/compile.log` through a dedicated guarded write port.
Recheck package/root/guard before spawn and diagnostic publication; report
unconfirmed storage separately from check outcome. A changed package, a
declined/expired review, missing compiler, unsafe log location, or absent
scratch must not spawn or silently fall back. A checked artifact is still
not an execution or registration grant. No automatic installer, network,
arbitrary command, plugin execution, new tool grant, or production compile
button is introduced by this merge.

Acceptance for that action must use real host-selected compiler identities,
valid and invalid TS/Python source with side-effect sentinels never executed,
and verify exact OUTER log contents, unchanged sources, no INNER shadow/log
or OS temporary fallback, declined/stale/unavailable no-spawn, and unsafe
log/scratch paths denied. The owner UI must distinguish a completed check
from a failed check, a failure to publish diagnostics, and no attempt.

### Linux exact scratch fixture (actual acceptance)

`cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::compiler_scratch::tests:: -- --test-threads=1 --nocapture`

The real controlled test child is the project's own test executable. It
checks the actual current directory's device/inode against the reviewed
fixture directory; the parent verifies a success marker, unchanged parent
CWD and unchanged scratch contents. Negative cases cover absent scratch,
foreign lease, alternate CWD, relative executable, decline, revoked owner,
replacement, symlink and revoked workspace lease before the fixture spawn.
Actual Linux locked Research lib test build on feature commit
`2e8c894d045f26b43985afb5916d2430cad7d2bd` (Alpha 84 normal merge):
**9/9 passed, 0 failed**. The scratch filter passed both tests (the
standalone controlled child is explicitly ignored and invoked only by its
parent); all six outer package tests passed; the existing
`study_workspace::tests::linux_tests::owner_tmp_preparation_is_private_fixed_and_identity_fenced`
test passed. The child proved actual FD-based CWD identity; no plugin or
compiler was installed or executed. These are Linux tests, not Windows
physical acceptance. Production compilation remains unavailable and the
owner inspection UI is unchanged.

### Application-managed compiler identity and actual-driver fixture (source)

The next Linux-only `managed_compiler` module reviews the fixed
`ptc-runtime` directory beside the device-local Agent registry. It does
not reuse an ACP profile/identity, search PATH, download any package, or
accept a root from an Agent or source manifest. It checks the existing
private managed root, exact fixed `node/bin/node` or `python/bin/python3`
slot with ordinary native ELF file identity and bounded SHA-256, and the
actual five TypeScript 5.7.3 library pins. The review binds the actual
Study project generation and held workspace (disjoint from the compiler
root), exact existing scratch proof, source bytes, fixed driver, current
disclosure policy, a short TTL, and a one-use exact review digest. The
owner must explicitly trust the managed installation and approve that
digest. This is not a distribution signature or a service for verifying
arbitrary external binaries. Python's standard library and dynamic
runtime are part of the locally trusted installation.

The test-only checked admission invokes the same fixed driver using the
still-held executable FD, reviewed argv[0], empty environment, and the
held scratch FD, never the checked source as executable code. The
TypeScript driver independently checks the library bytes before loading
them. The shared existing bounded child-report reader is unchanged in
behavior. No production spawn method, package registration, outer log
write, UI enable button, or new Agent permission is introduced.

Source acceptance:

* `cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::managed_compiler::tests:: -- --test-threads=1 --nocapture`
  (identity, one-use review, missing/foreign/stale/unsafe slots or pin,
  project overlap; two tests and two separately ignored actual-driver tests).
* With explicitly provisioned **trusted test-only** absolute compiler
  fixture paths, `LITSHOP_TEST_PTC_PYTHON=... cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::managed_compiler::tests::real_managed_python_fixed_driver_uses_held_compiler_and_scratch -- --ignored --exact --nocapture`.
* With trusted absolute Node and the exact pinned TypeScript 5.7.3
  library directory, `LITSHOP_TEST_PTC_NODE=... LITSHOP_TEST_PTC_TS_LIB=... cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::managed_compiler::tests::real_managed_typescript_fixed_driver_checks_pinned_library_without_running_source -- --ignored --exact --nocapture`.
  The fixtures copy only these explicitly supplied programs and fixed
  library members into their private managed test slots. Valid/invalid
  source must produce actual fixed-driver diagnostics; Python's file
  side-effect sentinel and TypeScript's top-level throw must never run.
  Late scratch replacement or pin tampering must deny before launch.

The exact Alpha 85 feature merge
`74a5027705b9f08340840d934dad7a8c6032bf1c` passed a locked Linux Research
test build (2m16s), both ordinary managed compiler tests and the actual
held-FD Python 3.13 fixed-driver check (3/3). Valid and invalid Python
source was checked without executing module code; late scratch replacement
was denied. An actual pinned TypeScript 5.7.3 fixture was unavailable,
so no TypeScript execution/check acceptance is claimed at this checkpoint.
Do not install or substitute missing test tools.
The native owner action still requires the separate exact outer package
review and immutable per-attempt diagnostic publication
`research/.agents/tools/<id>/log/compile-<host nonce>.log`; do not
overwrite historical diagnostics or expose unchecked compiler output.

### Atomic immutable outer compile diagnostic fixture (source)

The new Linux `outer_diagnostic_log` port is compiled only in tests.
It independently retains the actual `OuterPtcPackageRead` and held
workspace lease with matching scope, package/manifest/source digests and
live disclosure policy. Preparation is read-only and records the exact
private log directory identity or verified absence plus a host-generated
UUID filename and a one-use approval digest. A synthetic test-only
diagnostic is visibly marked FIXTURE, never presented as actual compiler
success. The payload has a 4 KiB bound and fixed result/category/line/column
fields, no source code, raw stderr, environment, device path, or arbitrary
caller-supplied output.

Explicit approval and current proof are rechecked before creating the
fixed directory or publishing. Existing private log directories must retain
their identity. The Linux port writes an unnamed `O_TMPFILE` inode in the
destination filesystem, syncs it and then uses atomic no-replace `linkat`
to the single reviewed `log/compile-<uuid>.log` filename, followed by
exact ordinary-file identity/byte readback and log/package directory fsync.
There is no named compiler scratch file in the outer package or fallback to
a different filesystem, no overwrite/deletion of prior logs or unknown
files, and no write to the inner workspace tools directory. A destination
that cannot support the atomic operation is unavailable; no silent
non-atomic fallback. An existing name collision or log directory beyond
the bounded 256-member scan is denied, preserving all entries. A
post-link durability/currentness/readback failure is explicitly
PublicationUnconfirmed, not a rejection that can be automatically
retried. Same-user changes after the last check remain outside the
cooperating lease boundary.

Actual acceptance (Linux private-root fixture):

`cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::outer_diagnostic_log::tests:: -- --test-threads=1 --nocapture`

Five actual filesystem fixture cases cover exact immutable bytes and
multiple records, decline/stale source/disclosure denial and invalid code,
symlink/replaced directory or package and name collision, post-publication
unconfirmed with the record preserved, and bounded full directory without
deletion. On exact commit
`c40ac80eecfc9a09fc1829bd9295bf8d79eb64dd`, the locked Linux Research
test build took 2m48s. All five diagnostic fixtures passed, along with
scratch 2/2, outer package inspection 6/6, managed compiler ordinary
2/2 and the real held-FD Python 3.13 check 1/1: **16 distinct actual
tests passed, 0 failed**. The diagnostic fixtures use synthetic
diagnostics, not real compiler results. At that initial gate the genuine pinned TypeScript 5.7.3 fixture was
unavailable. A later offline cache lookup found the exact existing
`typescript-5.7.3.tgz`; `npm pack --offline --ignore-scripts` and extraction
of only the five fixed regular files confirmed every required SHA-256.
The existing Node 24.24.0 runtime was copied into its private managed
fixture slot. On the same exact `c40ac80` source, the real
`real_managed_typescript_fixed_driver_checks_pinned_library_without_running_source`
test passed in 51.51s (valid/invalid source, top-level source never
evaluated, late library tamper denied). Thus **17 distinct actual tests
passed** in total. No production compiler/process containment or Windows
physical acceptance is claimed.
The production log/compile action requires the actual managed compiler
outcome, exact package/owner review and a guarded native action instead
of these test-only constructors. No executable permission, plugin runtime,
new Agent grant, production compile UI or Windows claim is introduced.

### Fixed Python child network/process fence and bounded completion (source)

On the attached Linux x86_64 host (kernel 6.18.64), the query-only
Landlock ABI syscall returned ENOSYS (errno 38); existing process status
reported NoNewPrivs=1 and Seccomp=2. Those observations do not prove an
installed compiler-specific filter or filesystem rules. No Landlock
policy is installed or claimed, even if another host reports an ABI:
an exact reviewed filesystem allowlist remains required before production.

The new test-only `compiler_containment` applies a dedicated fixed-Python
child BPF seccomp filter with no-new-privileges and inherited-descriptor
CLOEXEC fencing, blocking socket/network and io_uring calls and all
process/thread creation. The initial held reviewed ELF exec and fixed
Python parser/compiler driver are the only admitted test purpose, not
arbitrary commands. Child setup error aborts spawn, with no unfiltered
fallback. Process-group termination and actual child wait/reap accompany
cancellation, deadline and output-limit handling. Nonblocking bounded
stdin/stdout avoids pipe reader threads that can hang on retained FDs;
a failed wait is not a confirmed stop. This is deliberately not an
arbitrary process or filesystem sandbox; it does not admit PTC execution,
MXC, an Agent permission, or a production compiler action. The separate
TypeScript fixture has no dedicated Node containment policy and remains
test-only; the Python no-thread policy is not applied to Node.

The managed Python fixed-driver fixture now uses this narrower real
child fence and bounded I/O. An additional controlled static Python
probe (never project/plugin source) tests actual local socket and process
creation denial, bounded output, cancellation and deadline with observed
child startup and confirmed reaping. It makes no network connection or
external program launch. Run with the existing explicit trusted absolute
fixture:
`LITSHOP_TEST_PTC_PYTHON=... cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::managed_compiler::tests::real_fixed_python_fence_denies_socket_process_creation_and_reaps_cancel_deadline_output -- --ignored --exact --nocapture`.
Re-run the actual `real_managed_python_fixed_driver_uses_held_compiler_and_scratch`
and ordinary `managed_compiler::tests::` filters. The query-only
`compiler_filesystem_isolation_observation_is_not_a_launch_grant`
test verifies that no production program/network admission changed.

These are source additions pending the next actual Linux test gate.
Missing OS setup or absent trusted compiler must deny, not trigger an
unsafe fallback. Full filesystem containment, exact owner package and
compiler receipt into the real diagnostic port, and native explicit
owner approval are still production prerequisites.

### Strict compile-only receipt adapter (source)

The private `compile_receipt` adapter accepts only a terminal fixed
driver report in the controlled managed compiler fixture. The shared
fixed-report decoder now rejects unknown and duplicate fields, missing
explicit output (including null), malformed types and trailing content,
and reports a fixed error without echoing untrusted compiler JSON.
The receipt independently verifies the exact reviewed source and fixed
driver hashes, executable/review commitment, language-specific library
commitment and compiler identity (TS exactly 5.7.3; Python canonical
reported py-3.minor.patch with three canonical numeric components).
It validates at most 20 typed fixed codes (Python PY_SYNTAX/ENTRY;
TypeScript TS followed by a bounded canonical positive diagnostic
number, ENTRY/TS_DIRECTIVE) and positive bounded line/column positions.
A failed check, or Python checking, must yield no emitted output. Only a
successful TypeScript report may contain nonempty canonical bounded
base64 of actual UTF-8 emitted code. The current ResultGuard checks
reviewed source, decoded emitted bytes and the metadata projection.
The temporary emitted bytes are dropped; the receipt carries only
status, fixed diagnostic codes/positions, reviewed commitments, reported
compiler version, and optional emitted SHA-256/byte count. No raw report,
compiled code, source body, stderr, path or executable artifact is exposed.

The receipt and actual fixture integration remain test-only; no production
compiler, plugin execution, tool registration, model grant, or diagnostic
publication from an actual compiler receipt is enabled by this checkpoint.

Source acceptance:

`cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::compile_receipt::tests:: -- --test-threads=1 --nocapture`

Four focused tests reject malformed/unknown/duplicate/missing report
members, compiler/language/code/position mismatch, output mismatches and
noncanonical/oversized/invalid text, exact source/driver mismatch and a
known synthetic secret present only in decoded compiler output. The
previous real Python and genuine pinned TypeScript fixed-driver tests
now consume this metadata-only receipt (valid and invalid source checks)
rather than returning raw emitted output to their test caller. Re-run
the existing exact ignored fixture selectors with trusted local test
paths. These new adapter tests await actual linking/run at this
checkpoint; previously observed compiler/fence evidence retains its
original scope.

### Joined actual fixed compiler receipt → outer immutable log (source fixtures)

The existing test-only managed driver and immutable log port are now joined by a private move-only test review. It reads the exact manifest/source from the same held `OuterPtcPackageRead`, binds the separately reviewed already-held **read-only** inner workspace and existing `workspace/tmp` proof, exact private fixture toolchain/driver, actual source/package commitments, live ResultGuard and one reviewed vacant diagnostic target. Combined approval digest includes both independent review digests. Before compiler start the fixture repeats held package, project generation, scratch and target vacancy/directory-stamp checks; Python's existing bounded fixed-driver check additionally checks this same live proof during I/O. A returned terminal compiler receipt must match the exact compiler review (including toolchain/driver/library/source/review hashes), not merely have a matching source or success status. No project/plugin module is evaluated. The real terminal check's fixed diagnostic codes/positions, compiler/version and bounded metadata digests (optional actual TS emitted digest/length) enter the original immutable O_TMPFILE + no-replace link port, never source, emitted bytes, raw stdout/stderr, device path, key, or executable artifact. The explicit format is `LITSHOP_PTC_COMPILE_LOG_ACTUAL_FIXED_DRIVER_FIXTURE_V1`, distinct from the older synthetic fixture. Publication and current metadata disclosure remain separate: a pre-link error produces no positive log receipt; a linked but unconfirmed record remains `PublicationUnconfirmed` and must not be retried. Currentness/guard loss withholds the receipt even if bytes were published. A check returning an error does not prove that no compiler ran; the fixture does not offer retry. No existing diagnostic is overwritten or deleted, and no inner tools shadow is added.

Actual ignored test selectors (fresh local disposable fixture roots, no commercial account/network/installation, explicit existing trusted toolchain paths only):

```sh
LITSHOP_TEST_PTC_PYTHON=... cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::outer_diagnostic_log::tests::real_joined_python_fixed_receipt_publishes_exact_immutable_outer_log -- --ignored --exact --nocapture
LITSHOP_TEST_PTC_NODE=... LITSHOP_TEST_PTC_TS_LIB=... cargo test --locked --offline -p litshop-research --lib study_ptc_compiler::outer_diagnostic_log::tests::real_joined_typescript_fixed_receipt_publishes_exact_immutable_outer_log -- --ignored --exact --nocapture
```

The Python fixture covers genuine valid/invalid checks with side-effect sentinel not executed, exact immutable records and current source hashes, denied/mismatched owner, changed source, late target change, revoked scope, retained owner/previous logs and an actual post-link currentness loss producing an unconfirmed record with receipt withheld. The TypeScript fixture uses the same existing trusted fixed 5.7.3 compiler/pinned library driver, validates both actual emitted digest on valid typed source and actual TS2322 rejection on invalid typed source, with unchanged originals and scratch. Re-run `study_ptc_compiler::compile_receipt::tests::` (includes exact mismatched review/executable denial) and prior scratch/managed/compiler containment and immutable log tests. These are source fixtures pending actual linked acceptance; the prior 17 actual tests on c40ac80 remain unchanged in meaning. Linux only, no filesystem allowlist/sandbox claimed: existing fixed-Python test-only seccomp policy is not PTC execution containment; the existing Node fixed-driver fixture has no dedicated Node containment. No production native callsite, compiler availability change, executable artifact activation, migration, new owner grant, code execution or arbitrary interpreter fallback. Production stays unavailable until genuine platform filesystem/credential/network/process-tree isolation, installed toolchain review and host authority are independently accepted.

### Actual Linux acceptance of the joined fixed-driver check and diagnostic log

The root's normal integrated baseline `e8a5180` / tree `78d998b` combined the strict compiler receipt checkpoint `37159affba697f67e340d0e6abe4b227c2d7d5a2` and separate executable-runtime broker test fixture source. The locked Research lib test build completed in 2m15s. **20 distinct actual tests passed, 0 failed:**

| Scope | Actual pass |
| --- | ---: |
| Strict compile-only receipt decoder / guard | 4 |
| Managed compiler review / filesystem-availability observations | 3 |
| Immutable outer log filesystem port (synthetic diagnostics) | 5 |
| Separate broker tests | 5 |
| Explicit trusted-runtime actual fixed-driver / fence tests | 3 |

The real fixed Python 3.13 driver, controlled network/process-creation fence and cancel/deadline/output/reap probe, and real pinned TypeScript 5.7.3 fixed driver on Node 24 completed in 4.48s, 7.37s and 68.14s respectively. These use explicit trusted local test fixtures, not an installation, arbitrary plugin launch or a provider call.

The final actual normal integrated source `205d78c717b41d2533cdce46f1c24076233decfb` / tree `8fd0477c335da0338a7f5b8aeb6ac91b58042226` contains this exact joined compiler change `37e6ba31e8ffa69605fa1cadb70549ffc1c7c86e` / tree `9ac0be8603590a3a5b67eb8376328e7c25bb0b2e`, plus the separate runtime feature unchanged. Locked Research lib compilation completed in 2m07s. The strict receipt (4/4), managed (3/3), immutable outer log (5/5) and broker (5/5) tests re-passed. Both new genuine joined fixed-driver fixtures also passed:

| Exact joined test | Result | Elapsed |
| --- | --- | ---: |
| `real_joined_python_fixed_receipt_publishes_exact_immutable_outer_log` | 1/1 pass | 23.64s |
| `real_joined_typescript_fixed_receipt_publishes_exact_immutable_outer_log` | 1/1 pass | 54.69s |

The Python test used actual parser/compiler results for valid and invalid source, checked exact current reviewed source/toolchain/outer target, preserved previous log bytes, verified absence of the source side effect and demonstrated the actual post-link unconfirmed record with withheld receipt. The TypeScript test used the exact pinned library and fixed driver to check actual typed source, actual emitted digest/length for success and actual TS2322 diagnostic for rejection, preserving source and immutable log bytes. Both verified the independently held inner workspace/tmp remained empty and no inner tools package/log was added. This validates the full **test-only** joined receipt-to-outer-log boundary, not production compilation, installation, activation or execution. Evidence is retained in the root's actual `ptc-baseline-*.log` and `ptc-joined-*.log` output; these results and the earlier 17 distinct actual tests are separate overlapping runs, not additive coverage counts.

**Still unavailable:** actual production filesystem/credential isolation has not been accepted, Node's production sandbox has not been verified, and neither platform-specific executable worker admission nor production compile UI/launch/log wiring is enabled. No arbitrary plugin code ran, no bare interpreter/Node VM fallback was admitted, no real credential/network/provider operation occurred, and there is no change to the production executable PTC admission status (Unavailable). Windows physical acceptance is not claimed.
