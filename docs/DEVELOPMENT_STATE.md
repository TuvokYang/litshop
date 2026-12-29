# Development status

litshop is an independent Rust + GPUI literature and research workbench. V1 remains under implementation; see [V1_ACCEPTANCE.json](V1_ACCEPTANCE.json) and [V1_EXECUTION.md](V1_EXECUTION.md). Historical performance measurements and validation outputs are maintained outside the source repository. The rename does not establish new platform or performance acceptance.

V106: project name and Cargo package names updated; locked Linux CLI/Core/research/PDF and GPUI target typechecks passed; Python script and connector tests passed (49 tests). Native Windows execution has not been revalidated for this revision. See [RENAME.md](RENAME.md) for upgrade boundaries.
## 0.1.0-alpha.1 — ACP and file selection

- ACP catalog: Codex, Gemini CLI, OpenCode and Antigravity; detection, explicit download review, managed components and verified launch configuration. No automatic installation or sign-in.
- Network routing: independent registry, download and agent routes with environment/direct/explicit HTTP(S) or SOCKS proxy modes. This is process-level routing, not an OS network sandbox.
- File selection: separate helper process with cancellation, bounded lifetime and independent manual-path fallback; library writes remain with the app's existing writer. Linux native GUI exercised both the real chooser and manual fallback with two verified persisted attachments.
- Linux actual official CLI installations and ACP v1 initialize verified for all four presets. Authentication and real model turns were not exercised. Windows x64 cross-build is not native desktop acceptance.
- The research workspace scheduler, expanded native tool dispatcher, MXC sandbox and provider research connectors are subsequent milestones, not included in this alpha. See [VERSIONING.md](VERSIONING.md) for development and release branch policy.

## 0.1.0-alpha.2 — study project and tool foundations

- Independent study projects and a compact owner-facing Research project manager, with immutable citation history across missing, replaced or detached links.
- Durable shared task plan and DAG claim engine with atomic history, revision/attempt fencing and interrupted-process recovery; owner CLI supports actual manual plans and results.
- Typed nine-tool native literature registry, duplicate-safe ACP/ XML JSON boundary, separate explicitly reviewed three-tool project provider, and Linux-only reviewed workspace file operations with recoverable deletion/overwrites.
- Project provider, workspace file provider and scheduler are not yet connected to automatic ACP Agent execution. Windows native desktop and Windows mediated workspace file I/O remain unverified/unavailable respectively. See [study projects and task plans](STUDY_PROJECTS.md).

## 0.1.0-alpha.3 — Agent discovery hotfix

- Discover VS Code-installed Antigravity ACP CLI in the actual user home `.gemini/bin` on Windows, Linux and macOS, without needing PATH. Discovery still only inspects native executables; a separately reviewed ACP handshake is required.
- Clarify the research empty-state invitation in both locales. Actual Linux plugin regression suite: 85 passed, 6 optional ignored; Windows-target plugin test typecheck passed. Native Windows execution was not tested.

## 0.1.0-alpha.4 — native operation windows and library location

- Settings are a separate native window with category navigation; new item, search, batch, collection, library location and package workflows use owned windows without replacing the library/research viewport.
- Windows uses GPUI's custom caption hit testing and dedicated SVG minimize, maximize, restore and close icons; Linux/macOS retain their native decorations.
- Zotero migration displays real grouped-unit progress and a bounded scrolling conversion log. Cancel at safe boundaries; completed units remain durable and retry skips exact previously migrated source identities.
- Choose one library location. A disk root receives a `litshop` child; empty/new targets trigger verified literature/organization copy migration, existing native targets require reviewed merge, unrelated nonempty targets are rejected. No automatic source deletion or same-ID divergent history overwrite. The source remains a safety copy; device-local identity/secrets are not copied by the snapshot-based migration. GUI and CLI honor the same verified preferred root.
- Native Windows runtime remains a separate acceptance gate.

## 0.1.0-alpha.5 — automatic native Windows runtimes

- Default Windows x64 Cargo builds prepare pinned PDFium 8179 and LGPL libmpv 0.42.0 runtime files beside CLI/GUI output, with bounded HTTPS download, archive and member SHA-256 verification, safe extraction, cache reuse, notices and provenance. No mandatory PowerShell scripts or execution policy changes.
- Direct Cargo is the normal build entry; optional CMD verifies exact PE subsystem fields. Installed Windows SDK x64 shader compiler discovery uses the actual SDK path/version. Main-only CI retains independent runtime and executable verification; no dev/feature workflows are enabled.
- An explicitly selected custom DLL is local-use only; developer skip is explicit. Runtime verification does not establish native Windows execution or redistribution clearance.

## 0.1.0-alpha.6 — literature tree, import responsiveness and location corrections

- Main literature table: expand/collapse a unit to browse its attachment and note children; keyboard navigation, existing native readers/editors, revision-bound lazy loading.
- Zotero import: compact modal, stable progress and fixed-height scrolling log; private per-unit destination-volume staging omits provisional search projections and redundant payload copy while retaining source byte checks, verified authority publication, full index reconstruction and retry behavior.
- Windows caption glyphs use explicit SVG foreground colors; normal GUI subsystem and controlled close behavior are unchanged.
- Verified persistent library preference is committed before activating the new location; stale source writers cannot operate on the previous library. An unavailable preference is presented as a recovery choice, never an implicit Documents fallback.
- Native Windows runtime acceptance remains required.

## 0.1.0-alpha.7 — project authority, task scheduler and parallel conversion

- Three project read tools are separately enabled and reviewed in a fresh research session. Native ACP and explicit XML share one scoped, revision-bound dispatcher. Neither project selection nor a citation snapshot grants direct file or live literature access.
- Owner-reviewed project task board and bounded DAG scheduler launch individual ready tasks through the actual ACP session manager, preserve attempt history, and wait for owned workers to terminate before recording completion or cancellation. Scheduled tools are initially disabled; trusted external processes are not MXC/OS-sandboxed.
- Bounded parallel Zotero conversion workers use independent verified private stages with one ordered authority publisher. Source checks, durable commits, cancellation, retry and full index reconstruction remain intact.
- Windows NTFS owner workspace backend uses handle-relative operations, rejects unsafe roots/reparse points/hardlinks/alternate streams and requires verified private ACLs and durable operations. The Agent file-tool dispatcher and MXC general command execution remain subsequent milestones; native Windows workspace execution is not yet accepted.

## 0.1.0-alpha.8 — independently reviewed workspace tools and scheduled research

- Seven workspace tools use the same native research dispatcher, with an independent project-root and exact tool ceiling, closed argument schemas, bounded file reads/writes, owner-reviewed mutation receipts, recoverable deletion and restoration, project-generation fencing and cancellation before publication. Existing tools remain off by default for new profiles; upgrading does not grant workspace tools.
- Research task attempts can separately review native project metadata, selected attached literature reads and workspace tools. Plain attempts remain tool-free. No automatic authority reuse or unrelated literature access; scheduled literature mutation and automatic XML execution are not offered. Native ACP filesystem/terminal and MCP capabilities stay disabled.
- The exclusive workspace root lease is deliberately not bypassed for parallel jobs. Ordinary metadata-only tasks remain independently schedulable; workspace contention is denied. Linux workspace semantics are exercised; Windows native execution remains an acceptance gate.
- Task tool selection and exact launch approval use an owned operation dialog; the task board remains visible. Each mutation dialog identifies its target and digests before the complete exact content review.
- The optional MXC SDK component is maintained separately on the `feature/mxc-execution` branch until real containment is accepted. Official SDK 1.3.0 policy/serialization tests passed; the Linux host refused Bubblewrap network namespace setup, so no workload was started. Windows GNU SDK typechecking passed, but native PSEC execution is unverified and the cross-link SDK import library was unavailable. No unsafe fallback or desktop program-run authority is enabled.

## 0.1.0-alpha.9 — public discovery and reviewed acquisition

- Literature toolbar acquisition opens a separate owned modal. Public bibliographic discovery uses fixed Crossref, IEEE-member Crossref, Europe PMC and arXiv HTTPS endpoints, with explicit provider, query, route, bounded responses and cancellation. IEEE (Crossref) is not the official Xplore authenticated API. Results are untrusted metadata, not authority to retrieve arbitrary URLs.
- One result can be reviewed into a selected live classification or explicitly unclassified library. An exact versioned arXiv Atom result and matching official PDF link permit a single reviewed public PDF transfer; metadata-only works for all sources. Private staging verifies MIME, format, size and SHA-256, and final approval alone publishes a self-contained unit with classification in its initial manifest. Existing canonical identities (including tombstones) are not overwritten. Real Europe PMC and arXiv metadata plus a single public PDF transfer/reopen were exercised through a separately configured System route; the cloud Direct route failed closed and the live IEEE-member query was rate limited.
- CNKI and IEEE Xplore protected/library-session content is a manual external browser workflow: fixed official HTTPS homepage, literal query copy, user authentication and challenge handling, explicitly scoped existing browser connector. The connector is bound to the reviewed library and collection revision; changing target requires a new scope. Provider page snapshots/authenticated markup and unknown private locators are denied or removed. No embedded browser, automated CAPTCHA solution, bypass, live subscription or native Windows run is implied. Browser extension 0.4.0 supports this path.
- Public metadata search is an independent optional native ACP/strict XML tool, disabled in old and new profiles by default. It has a separate fixed-provider review, exact query/limit/network-route owner confirmation on every call, small bounded results, expiry and cancellation. Public-only grants do not provide local-library or workspace tools. Scheduled attempts do not receive external search authority. No automatic import or file transfer through the tool.
- An independent outbound MCP Streamable HTTP Rust connector supports explicitly selected 2025-11-25 and 2026-07-28 protocol subsets, catalog inspection and exact owner-reviewed calls/resource reads, bounded JSON/SSE, no automatic retries or credential forwarding to redirects. Actual local HTTP fixtures exercised both modes. It is not yet a GUI/ACP connection tool or an external OAuth client; direct remote DNS is pinned to public addresses, literal reviewed endpoints can use explicitly configured proxy routes. This is separate from the existing inbound MCP service.

## 0.1.0-alpha.9.1 — Windows release shader build

- Native Windows release builds compile the exact 16 GPUI vertex/fragment shaders at build time using the system `D3DCompiler_47.dll` with O3. No `fxc.exe`, extra shader tool download, manual PATH change or PowerShell script is required. The compiler is loaded from the reviewed Windows system directory, the DXBC output is checked, and compiled bytes are embedded only after all pairs succeed.
- Non-Windows hosts cross-building a Windows release use the same embedded HLSL and an optimized per-process runtime cache rather than referencing nonexistent build-host shader output. Debug shader compilation retains its original flags. Native Windows compilation and startup require separate physical-host acceptance.

## 0.1.0-alpha.10 — reviewed external research capabilities

- Independent owner-operated outbound MCP connection manager (Streamable HTTP). Explicit endpoint, protocol, per-server network route, catalog pagination, exact tool arguments or resource identity, and separate call/disconnect review. Connections, reviewed catalogs, and authorization are memory-only; no implicit credentials. GUI token entry and external OAuth are not offered in this version.
- Native ACP/XML external tool dispatch is separate from MCP server transport. Agent profile ceilings are independent and default off; owners choose specific cached descriptors and review every remote invocation. Catalog changes, cancellation, project change, or disconnect invalidate the affected authority. Remote side effects cannot be rolled back by local cancellation.
- Browser extension can explicitly preview and share one bounded visible-text snapshot to the paired local connector. Native ACP/XML can list/read only that selected snapshot, with independent tool switches and exact per-disclosure owner review. No live navigation, arbitrary scripts, cookies, input fields, or browser credentials; snapshot replacement, expiry, clearing and connector stop revoke access. No claim this is live computer control.
- Library settings prefer the actual Windows per-user LocalAppData known folder for the persisted pointer; legacy config is consulted only when canonical preference is absent. Path picker passes the chosen native path directly. Existing stale/corrupt preference is not silently replaced by Documents. Literature source/collection dropdown affordances and cancellation display are improved.
- The Windows native desktop remains an acceptance gate. GUI-native browser extension installation/runtime, platform computer-use, external OAuth, and fully sandboxed command execution are not yet accepted. See the version-specific validation notes when the integrated checkpoint is published.

Alpha.10 validation:
- Linux native final binaries built from the code checkpoint and 122 GUI tests passed (2 optional ignored); eight library-location tests passed. On the candidate native GUI, an actual path switch migrated one item, the no-path CLI reopened the persisted selected directory, and a fresh GUI restart displayed two target items including a target-only witness; the source remained unchanged. A controlled loopback sink verified search cancellation and no upstream network access.
- The actual standalone MCP manager GUI connected to a controlled loopback server, explicitly reviewed two catalog pages, rejected duplicate arguments and denied requests without sending them, called exactly one selected tool, read exactly one selected resource, and disconnected with legacy DELETE. The actual ACP GUI negotiated only the selected native tool/resource, no MCP transport/filesystem/terminal, rejected an unselected ID, denied an invocation with no HTTP request, returned exact approved tool/resource data, and cancelled a pending invocation without network dispatch. An approved native MCP call was repeated on the final binary. This is local controlled protocol evidence, not third-party MCP OAuth or commercial model authentication.
- Browser loopback bridge/privacy, native ACP and XML snapshot disclosure tests passed. Production extension command handlers passed seven simulated event tests. Chromium was not runnable in the cloud environment, so installed extension toolbar and actual website login/verification remain unaccepted; no automation bypass was attempted.
- Final Windows x86_64 GNU Release-mode cross-build linked both executables, verified GUI subsystem 2, CLI subsystem 3, common-controls manifest, and pinned PDFium/MPV DLLs and notices. Cloud validation used reduced Rust optimization and disabled LTO solely to bound build resources; the delivered Cargo release profile is unchanged. Native MSVC compile and physical Windows GUI execution remain unverified.
