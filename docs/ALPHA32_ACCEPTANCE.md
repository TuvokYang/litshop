# Alpha32 application RPC and shared Webview acceptance

Validated production source: `0a08074837b8b0560df67276235e4516b868f63c`. This is a development release, not the completed V1.

## Implemented scope

- Generated Rust and TypeScript bindings from the canonical Protobuf application schema, framed stdio `litshopd`, strict session/direction/correlation rules, and read-only library and study projections. Metadata create/edit uses the existing single writer, typed prospective review, exact commit, durable outcome, cancellation and explicitly reviewed journal recovery.
- VS Code consumes the shared production component and existing native Tree Views for literature and research. Real metadata operation and research-progress IPC have been exercised against a synthetic native database. The Extension Host itself was not available in this environment.
- `app/browser-preview` uses the same production components against a real read-only `litshopd` subprocess, not generated fixture JavaScript. Its explicitly marked isolated development library has six actual literature records, two projects, and persisted task/TODO projections. Local HTTP only; no public endpoint, arbitrary file access, or credentials. See [reproducible local preview instructions](../app/browser-preview/README.md).
- The agreed shell, compact Chinese labels, monochrome controls and current progress-table columns are retained. Native task instructions and owner/API cards retain their 70%/85%/90% width policies and a 780px conversation-column maximum. Agent work remains on the existing ACP host; observed tool counts and quotas remain unknown if not actually reported.

## Acceptance evidence

| Gate | Result |
|---|---|
| Linux native GUI unit/regression suite | 226 passed, 0 failed, 3 ignored; two-character compact-label invariant repaired and re-run |
| Native RPC crate, actual daemon subprocess and journal/progress/stdio tests | 10 passed, 0 failed, 1 optional fixture generator ignored; final Linux daemon SHA-256 `a9cc07ec105e1f738fdcff00f5ea75b5bf687f58aa50c38213a5ddbf196d9440` |
| Shared Webview production component tests | 15 passed |
| Actual localhost browser bridge and hot reload tests | 4 passed; real persisted projections, CSS/JS atomic update, invalid compilation leaves previous assets, issued task selection survives |
| VS Code Node suite | 45 passed, 5 optional fixture tests skipped in this combined invocation; previously exercised real IPC metadata, recovery and progress independently |
| Actual browser geometry | Eight progress-table columns had exactly 0px header/body center differences in the inspected page. A CSS change appeared automatically while the selected project remained open. |
| Actual Linux native visual smoke | Wide/narrow conversation widths 780/624px; overlay aligned to the conversation column; task instruction 70%, ordinary bubble 85%, model/report 90%; long Chinese text and long unbroken text wrap normally. Actual ACP phase and completion receipts rendered. |
| Actual Linux workspace isolation fixture | Two different workspace roots with the same relative Unicode path retain distinct contents and receipts; stale, foreign, absolute, traversal and symlink requests rejected. No absolute root in wire projection. |
| Windows GNU x64 locked cross-build | CLI, GUI, and daemon linked successfully (5m51s, reduced optimization / no LTO for cloud validation). GUI PE subsystem 2 with Common Controls v6 manifest; CLI and daemon subsystem 3. Pinned PDFium/MPV runtime files and notices pass the verification script. Physical Windows execution not tested. |

Windows binary SHA-256 from this cross-build: CLI `9c84c38dcb9f3be4ea24bed3dfe8ac30bdd665f163146d8f16e51ae4221d8a8b`, GUI `d63f2c0b57c6c4afb05e2d5c983a1b0abe6b535b9154cca8b4c977e99547c371`, daemon `0183ab6d1f7b585b9c3934dc1a2051b797521bdc651217f8f56ccf52f73824a2`. This is source validation, not a redistributed installer.

The actual browser and native fixtures are isolated synthetic test data, not the user's library. They do not establish commercial provider authentication, physical Windows/macOS GUI operation, or performance parity.

## Remaining cutover

The GPUI frontend still uses the established in-process application services. The browser route is read-only and does not claim active ACP control, full conversation history, attachment/annotation editing, native preview, import/sync/settings, or a complete reverse HostBridge. No unsupported action is presented as operational. The next step moves the existing task/session services behind typed application RPC while retaining their real storage and permission authority, followed by the native and VS Code host adapters. Dline will take over its designated agent/session runtime when its standalone interface is available.
