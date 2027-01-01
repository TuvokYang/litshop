# Workspace PTC compiler (host service)

The service is not a plugin executor or auto-grant. The existing declarative `ptc_*.json` format stays intact. This host API checks an explicitly selected executable plugin in a reviewed workspace. It is not a claim that ACP, native/XML registration, deployment of compiler packages or MXC execution already works end to end.

```text
<workspace>/.agents/tools/ptc_item_title/
  manifest.json
  index.ts          # or main.py; only one entry is selected
  tests/            # optional author resources; never automatically run
  log/compile.log   # bounded latest diagnostics; location never supplied by plugin
  log/execution.log # reserved for the execution service, not a compiler output
```

Legacy compile-only manifest (schema 1 remains unchanged):

```json
{"schema":1,"id":"ptc_item_title","version":"0.1.0","language":"typescript","entry":"index.ts","allowed_tools":["get_item"]}
```

Version 2 adds a declared, exact public tool contract, still compile-only:

```json
{"schema":2,"id":"ptc_item_title","version":"0.1.0","language":"typescript","entry":"index.ts","allowed_tools":["get_item"],"description":"Return a selected literature item","input_schema":{"type":"object","properties":{"id":{"type":"string","maxLength":128}},"required":["id"],"additionalProperties":false}}
```

Both new fields are mandatory for schema 2 and prohibited for schema 1.
Descriptions are nonempty, single-line, ≤1024 UTF-8 bytes; all metadata
is authored and untrusted. The supported JSON Schema subset requires a
closed top-level object and closed nested objects with explicit `properties`,
`required` (unique members), and `additionalProperties:false`. Arrays need
`items` and `maxItems` ≤64; strings need `maxLength` ≤4096 Unicode scalar
values; integers need `minimum`/`maximum` within ±(2^53−1); booleans/null
have only `type`. No `$ref`, external resolver, union, pattern, arbitrary
extension, floating-point input, default or implicit extra property. Maximum
12 properties per object, depth 6, 96 schema nodes, 12 KiB schema, 1024
input nodes and 8 KiB serialized input. This subset is validated locally
without loading external schemas. A checked declaration has a canonical
sorted-key descriptor digest, not a proof that TS/Python code implements
its semantic contract. Future actual registration still requires owner review,
ResultGuard, exact executable identity and containment; the current string-only
recipe native/XML parser must not be reused as a typed executable grant.

```ts
export async function run(input: {id: string}, ctx: ToolContext) {
  return ctx.call("get_item", {id:input.id});
}
```

For Python, specify `"language":"python","entry":"main.py"` and define `def run(input,ctx): ...`. Python receives a syntax/bytecode-formation check, not type checking. No test, top-level expression, import or plugin build script is run by the compiler.

The host calls `discover_executable_tools`, then `PtcCompiler::compile` with a confined workspace lease and explicit diagnostic-write approval. This version is single-file, UTF-8, 64 KiB maximum. TypeScript performs semantic type checking against pinned ES5/Promise declarations and ToolContext using an in-memory compiler host and emits CommonJS. Project tsconfigs, external typing lookup and npm installation are not consulted. Compiler directives suppressing diagnostics are rejected. Checked bytes and dependency names are returned to the host, not installed. A version fingerprint covers exact manifest and source bytes, the driver,
reported compiler version and checked output (legacy hash calculation
preserved). A separate package digest binds the local project UUID, reviewed
root/library identity stamp, exact relative manifest/entry names and raw bytes;
manifest/source/artifact/driver digests are individually available to the host.
The same project UUID attached to a different workspace or library does not
match. Foreign artifacts fail before any execution log write. The compiler
version is reported by the fixed driver, not an authenticated Node/Python binary
identity. TS compiler/declaration bytes remain content pinned; actual managed
interpreter/executable installation verification is still required. A child tool invocation still needs the same authorized host handler as any other call.

Compiler distribution is separate: an installer-owned root contains `node/bin/node`, `python/bin/python3` (Windows: `node/node.exe`, `python/python.exe`) and `typescript-5.7.3/lib`. The fixed driver verifies the actual compiler JS and standard declarations before use; neither PATH nor project files can select a compiler. Missing or mismatching trusted packages fail closed. The published Windows installer is not asserted to contain these components. Host deployments may supply equivalent explicit trusted slots. Diagnostics retain codes, fixed descriptions, line and column, never source excerpts or absolute paths. Compilation does not imply a secure backend for running the checked code.

To run controlled compiler Rust integration tests, provide absolute trusted test-only `LITSHOP_TEST_PTC_NODE`, `LITSHOP_TEST_PTC_TS_LIB` and `LITSHOP_TEST_PTC_PYTHON` paths and run `cargo test --locked -p litshop-research --lib study_ptc_compiler::tests -- --include-ignored`.

## Coexistence and activation boundary

Declarative recipes and executable source packages share `.agents/tools`.
Discovery limits the visible directory to 64 entries and retains the separate
16-recipe ceiling. A package directory does not consume a recipe slot or
register a callable tool. Truncated or unsafe directory listings still fail
closed. The compiler's candidate discovery is not proof of a valid manifest,
checked source or a runtime grant.

The existing UI and combined research tool registry only consume approved
`PtcSnapshot` declarative recipe pins. `PtcCompiler::compile` is currently a
host-side service, not wired to production UI/ACP/CLI load; its dedicated
`manifest.json` supports both the original compile-only schema 1 and
schema 2 with a bounded declared public schema and description. Neither
is a selected tool or a verified compatible dispatcher contract.
The executable broker's `admission()` is still `Unavailable`. No compile
success, same-name recipe, or tool schema may stand in for a separately checked
artifact pin, registered public contract and actual contained worker admission.
A future Litshop or Dline owner adapter must reject cross-kind name collisions
at registration, use the same live guarded domain handler for declared child
calls, and separately approve any executable lease. There must be no implicit
Node/Python fallback, automatic tool installation or silent prompt refresh.
The current fixed compiler driver uses an empty host temporary CWD and does
not execute source. Before wiring a production project compiler entry, review
its scratch-directory handling against the workspace `tmp/` requirement and
confirm the installer-owned compiler/interpreter identities; the current
host API is not proof of OS containment or a production installation.

Invalid public declarations are rejected before a compiler starts with the
fixed `INVALID_PUBLIC_CONTRACT` diagnostic (structural manifest failures use
`INVALID_PACKAGE`). Dependencies, unavailable compiler, sanitized TS/Python
diag codes/positions and `PACKAGE_CHANGED` are separately classified under
`log/compile.log`. No source snippet, path, schema prose or raw compiler stderr
is emitted. The exact local workspace stamp is host-only and device-specific;
it is not a replacement for reviewed current task/generation/transport authority.

## Owner preparation, not compiler execution

`PtcCompilePreparation` accepts the actual already-held reviewed workspace
lease, a host-selected `StudyProject`, one package ID, the current owner guard
and the existing `ResultGuard`. It independently compares the physical reviewed
workspace/library binding even for a matching project UUID, re-observes the
project generation and exact manifest/source/package identity, and guards raw
manifest bytes, decoded manifest (including escaped strings and all fields),
source bytes and the exact owner preview. The displayed decoded authored
manifest keys and strings must also pass the existing portable-text local
locator check; recognized POSIX, drive, UNC, file and home locators are refused
with a fixed error rather than rewritten. Relative paths, normal scientific
text and public HTTPS references remain unchanged. This is a recognizable
locator check and not exhaustive path detection; code is not displayed and
is not subject to the display-only path rule. It never acquires a fresh competing
workspace lease or grants write rights; review expires within 120 seconds and
revalidation rejects changed scope/package or a withdrawn owner. The preview
shows bounded manifest and digests, not source, local absolute paths or credentials.

The application has no accepted managed compiler installation/worker witness or
production compiler callsite. Therefore `available()` is false and a consumed
approved `acknowledge_unavailable` returns only `PTC_MANAGED_TOOLCHAIN_UNVERIFIED`
with `attempted=false` and the exact package digest. It creates **no** log,
artifact, persistent execution receipt or authority. It cannot be reused as
permission to compile or execute later. The planned relative log location is
shown for review, not fabricated as an existing compiler result. Future real
compile must use a fresh exact owner review including authenticated installed
runtime/driver/compiler files, bounded safe parser/scratch environment and
exact diagnostic-write grant/version attribution; no arbitrary interpreter
paths or automatic native/XML registration. Existing direct compiler fixture
APIs and declarative recipe behavior are unchanged.

## Dual-root observation and scratch boundary

Intended canonical layout for research extensions:

```text
<research-id>/
  .agents/tools/ptc_demo/manifest.json
  .agents/tools/ptc_demo/index.ts  # or main.py
  .agents/tools/ptc_demo/log/compile.log  # future exact owner-reviewed diagnostics
  workspace/tmp/  # only if the execution workspace is the default nested one
```

An explicitly selected execution workspace retains its own `tmp/` in that
actual workspace, not in the outer project metadata. The new
`observe_outer_ptc_package` authenticates the actual host-bound project and
already-held inner workspace lease, then requires the existing exact
`temporary_directory_proof` for that workspace. It neither creates `tmp/`
nor returns a path/launch capability. If missing, an owner may separately use
the existing reviewed workspace `prepare_temporary_directory`, or observation
fails; no system temp or sibling fallback. The outer read opens only fixed
private `.agents/tools/<selected-id>/manifest.json` plus its declared single
entry through physical Linux handle-relative no-link/no-mount-crossing or
NTFS pinned read handles. No outer generic WorkspaceLease is created, no
research-control/scheduler file can be selected, no directory enumeration or
write authority is returned. It rejects same-name inner recipe/package or
inconclusive bounded legacy listing rather than shadowing/mixing sources.
Project root, package identities, generation, complete raw manifest and source
bytes, canonical contract plus independently reviewed inner workspace/tmp
stamp are rechecked and bound to inert evidence. Guarded relative names refer
only to the outer package (planned log included); no raw body, host path,
artifact, persisted execution receipt or compiler invocation is returned.

This is a read-only foundation, **not a migration or product compile route**.
The existing legacy direct compiler fixture still resolves its source/log from
the inner `WorkspaceLease` and currently uses an empty host `tempfile::tempdir`
CWD. It is not invoked by production and does not meet the new dual-root or
scratch requirement. Do not wire it unchanged to the outer observation or
claim that a read-only proof was a compiler working-directory capability.
The future real compiler/worker launch must hold the independently reviewed
inner `workspace/tmp` proof, create a unique private reviewed child under
that exact directory, pin its identity immediately before launch through a
real OS-specific accepted launcher, and set CWD and all temporary environment
variables to that child. Deny stale/missing scratch rather than falling back.
The separately approved outer package/log writer must use fixed permitted
members and version attribution, never the inner workspace writer or a generic
outer research-control lease. Existing source files/pins remain untouched;
explicit owner migration resolves name collisions and archive/sync versions
before activating a single canonical outer loader. Compilation or an outer
observation does not make executable PTC callable.

## Explicit legacy package migration preview

`preview_legacy_ptc_migration` accepts a current host-bound project and already
held inner workspace lease. It inspects the selected legacy executable package
and hashes the exact manifest and declared entry, without creating/copying a
file, changing a pin, launching code or granting access. It checks complete raw
and decoded source metadata/source and the relative display against the
existing guard, rejects ambiguous same-name legacy declarations, and uses an
existing private outer `.agents/tools` directory. A bounded handle-relative
name scan and exact existence checks classify vacant, case/recipe/unsafe
collision or exact existing package. Any case-folded private copy intent or stage name in the bounded outer tools inventory blocks the read-only preview, including an otherwise vacant or identical destination. Safely readable existing manifest/entry
hashes are included when no unresolved reserved transaction is present; unsafe/unreadable conflicting files are not inspected via
fallback. An identical existing destination is **no-op**, never cleanup or
proof that this application completed a transfer. Additional source entries
(including tests/logs or skipped protected names) are counted and must be
preserved/reviewed separately; this two-file preview cannot authorize removing
the legacy package. Vacancy and byte/identity checks are observations, not
reservations. Each member read verifies its physical file, but later reread
compares exact full bytes, so an intervening same-byte replacement need not be
distinguishable; no continuous OS-proof or immunity to post-check recreation
is claimed. Re-pin immediately at any actual future admission.

Future migration needs a dedicated fixed outer extension writer (never the
project control directory as a generic workspace), exact owner consent for
source/destination identity, explicit conflict resolution, current generation,
selected member list and copy-only policy. Prepare a durable owner-local intent
bound to original member hashes and exact target vacancy, stage immutable
copies using create-new, private handle-relative writes and required file/dir
flushes; verify all destination bytes, then publish atomically without replace
and persist a committed receipt with actual source/destination identities and
hashes. A crash or already-occupied destination is uncertainty/no-op to inspect,
not permission to retry over existing data. Retain legacy bytes/history and
pins until a separately reviewed next-format loader/owner migration selection
proves the new revision usable. Any eventual cleanup requires a new explicit
source revision/identity review and no running/session/archive pin; extra
legacy files or logs must never be silently removed. Preserve old declaration
runtime until explicit migration; never enable a dual-root lookup or same-name
shadow. No complete migration/cleanup capability is provided here.

Future portable archive/sync schema must represent outer `.agents` source
resources separately from independent execution workspace data, retain logical
relative names and exact byte manifests, detach device-local trust/pins, and
restore only after conflict validation and a new local owner scope. Old archive
layout with inner `.agents` is explicitly legacy, not auto-promoted or merged.
Staging for the migration's future filesystem commit uses its own reviewed
metadata transaction boundary; temporary execution/compiler files are still
only in the independently reviewed execution workspace `tmp/`, never the outer
package or system temp. A read-only migration observation does not use or
create scratch and cannot supply a runtime grant.

### Private Linux transaction experiment (not a product migration route)

The fixed outer research tools namespace now has a **private, not wired** Linux
owner-intent boundary and a separate no-replace filesystem publication
primitive. The held inner workspace source must contain exactly the reviewed
manifest and entry; a complete bounded name scan counts every other member
(including names hidden by the general workspace listing). Neither name counts
nor source hash equality are transfer or cleanup authority. Same-byte
replacement between observations is not continuously detectable.

A move-only short-lived owner review rechecks exact project generation,
physical workspace/outer parent stamps, selected source digests and current
result guard. Its private intent write consumes that approval, holds the exact
project snapshot and cooperating outer tools directory lock, creates only
`.litshop-ptc-copy-<tool>/intent.json` exclusively, synchronizes bytes and parent
directories and rereads the exact canonical record. It reports
NotAttempted / RecordedAndSynced / Unknown, where RecordedAndSynced is only
intent, not copy or migration. A failure after attempting creation is Unknown.
No automatic repair or retry; no legacy file is modified. Inspecting an
expected record is read-only and never reconstructs an approved token.

A separate private primitive can verify a pre-existing exact hidden
`.litshop-ptc-stage-<transaction UUID>` directory against the two member
hashes and a private intent, hold its physical members, flush and issue one
Linux `renameat2(RENAME_NOREPLACE)` in the same held tools parent. Any failure
once the rename was attempted or if final verification fails is
PublicationUnknown, not a commit receipt. There is no stage creator, complete
durable settlement/recovery protocol, public owner action, or canonical loader
wiring. Windows/macOS publication is unavailable. A non-cooperating process
running as the same OS user is not isolated by this lock; detected conflicts
are unknown and nothing is automatically removed, activated or retried.
This source reconstruction is awaiting actual Rust fixture acceptance.

### Existing archive/sync boundary

Current research archives v1/v2 serialize the inner reviewed execution
workspace and separately defined control/history/literature records, **not**
the outer `.agents` namespace. Existing WebDAV preparation likewise reads
only selected inner workspace-relative files. New outer package, hidden intent
and stage paths are absent from the current format; crafted outer ZIP entries
must be refused, not recognized as valid packages. Tests check actual archive
roundtrip and crafted manifest members with matching length/hash, and local
WebDAV snapshot selection; they do not upload anything. The current exclusion
means whole-research export is **incomplete** for future outer resources, not a
migration guarantee.

Before any public migration or loader activation, introduce a separately
versioned portable outer-resource inventory of exact relative members, not a
dual-root merge. At archive/sync staging and publication, hold the same
physical outer parent and bounded cooperative namespace lock and refuse an
unsafe, torn, unknown, or unresolved intent/stage/collision. Do not put private
journal/stage/owner authority or device identity stamps in portable packages.
Uncertain migrations need explicit inspect/repair and final durable settlement;
do not auto-resume from a recovered record or remove either source or target.

### Private V3 outer-tools section, not the research ZIP version switch

The independent portable outer-tools section prototype has a canonical
bounded V3 document with exact logical project/generation, ordered package
IDs and only two exact relative member records per package:
`outer-tools/<ptc_id>/manifest.json` and its declared `index.ts` or `main.py`.
Each record includes byte length, SHA-256 and canonical base64 content.
No device trust stamps, grants, private transaction state, credential store,
runtime artifact, diagnostic or scratch files enter the section. Raw and
decoded manifest/source validation and the existing ResultGuard apply to
known/recognized credential values and locators; this does not prove arbitrary
unknown secrets absent from authored code.
Unknown, extra, linked or ambiguous entries and any unresolved private
journal/stage deny the capture rather than dropping material; another outer
extension directory is not assumed reviewed. This prototype refuses packages
with logs/tests/extra members until a separate safe full-package policy is
reviewed. Existing inner legacy files remain separate and untouched.

The private Linux capture uses the existing physical outer parent and
cooperating lock, exact member identity and full-byte rereads. Owner preview
displays relative members, lengths and hashes; original source identity is
kept privately. It does not hold a lock while waiting for review. An exact
one-use approval within 120s recaptures and compares current project, parent,
member identities and complete data; the resulting private capture holds the
tools lock and rechecks source/guard before returning exact section bytes.
Windows/macOS capture is not available. The cross-platform parser validates
canonical V3 section bytes only, not provider validity or owner authority.

### V3 research ZIP private owner integration

The private host-only `export_research_reviewed_outer_tools` path now consumes
the exact prepared view and owner decision, retains the approved physical
capture, and adds one fixed `control/outer-tools-v3.json` member to the
original research ZIP transaction. Manifest version 3 requires that member;
V1/V2 cannot claim it, and arbitrary outer ZIP prefixes remain invalid. The
manifest binds its exact length and SHA-256. Export checks the complete source
and both guards under the original project snapshot lock, then rechecks
after ZIP self-inspection immediately before the original no-replace
publication. The 120s review is a redemption deadline; after redemption the
current owner/cancellation guard and physical lock persist through the actual
archive operation. No retry or overwrite follows a failed review. A lost
directory durability acknowledgement after an observed rename reports that
publication occurred and requires inspecting the destination.

The ordinary archive verifier validates the canonical section and scope
without loading or executing a plugin. The restore route accepts a V3
archive only with the original exact owner-reviewed whole archive SHA,
validates and guards the bounded section before library mutation, and uses
a private new-study stage token to create only fixed outer package members
on verified Linux. It does not create a generic outer WorkspaceLease or
write into an existing project. The stage writer uses handle-relative
create-new files/directories, synchronizes files and their ancestors and
re-reads the exact content. It retains the staged outer lock and verifies the
section again immediately before the existing complete-project no-replace
rename and parent flush. Failures before project publication only discard
the private disposable restore staging; original user files and the
existing target remain unchanged. As with the original whole-research
restore, any already-admitted literature import is separately durable and
is not blindly deleted if final research publication later fails. These
cooperative verification and local filesystem boundaries are not an OS
sandbox against another process running as the same user.

This is a private Rust owner path, not a new public RPC/menu or automatic
upgrade of legacy export. Native UI must supply an actual owner-approved
destination and exact visible V3 review to enable it; no renderer-supplied
approval bit is itself authority. The ordinary V1/V2 export path and old
legacy archives are unchanged. V3 review is portable data-only, but V3
physical outer restore/export is explicitly unavailable outside verified
Linux until the platform-specific private writer/lock is accepted. No
outer package is made loadable, no old package is migrated/removed, and
no WebDAV authority is added. A future whole-research default must require
the approved V3 route or give a specific unavailable reason when real
outer authored resources exist. Explicit legacy export may retain its
documented omission. Actual source fixtures exercise V3 ZIP roundtrip,
decline/stale/changed source, retained private-state refusal, duplicate
destination and tampered version/member locator. They await Rust acceptance.
