# V1 execution contract
正式发布目标：桌面核心功能对齐 Zotero 11，关键本地操作以同机实测至至少 10× 为目标。未达标不得宣称达到性能或完整功能目标。

## Work packages
A — domain, native unit store, metadata model, incremental index, search, failure recovery (litshop-core)
B — encrypted per-unit file-level incremental WebDAV, chunks, locking, journal, recovery (litshop-sync)
C — actual PDF rendering/text/geometry, page cache and native annotation/delta export, safe reader/note components (litshop-pdf / associated reader modules)
D — real GPUI UI, library/reader/notes/sync/plugin workflows, native OAuth consent (litshop-gui)
E — Zotero read-only conversion, browser capture, identifiers/feeds/import, CSL renderer, office integration (litshop-import, litshop-capture, litshop-citations, integrations)
F — plugin runtime, MCP OAuth + ACP, capability restrictions, TS compatibility (litshop-plugin-host, litshop-mcp, litshop-plugins)

## Integration contracts
- All units belong to stable UUID; all real content is local to its unit directory. No global object store or link to another unit's binary content. Synchronize per-unit immutable file versions. Default 64 MiB.
- Primary business data must survive deletion of library.sqlite; indexes are derived, not the sole source of user notes, tags, annotations or files.
- UI, extension and plugins use Library commands and rights; no direct SQL writes from plugins. All long work must report progress and support cancellation.
- .lit is an open, ZIP64-based self-contained unit with its own validated manifest/magic, not Microsoft Reader's historical LIT format. Never overwrite original PDF.
- New API contracts preserve current supported .lit / archive protocol and verified upgrade paths; test older fixtures from 0.1.0; don't silently mutate or drop user data.
- Native tool/service integration must be proven at the real caller boundary; do not mark a GUI or Office feature as complete for a CLI command or a stub.
- No official Zotero cloud/account/code dependency; only independently authored behavior, source format ingestion and explicit plugin runtime compatibility.

## Release gates
G0 contracts; G1 functional modules; G2 integrated actual workflows; G3 security/fault/differential/performance; G4 real Windows build and user interaction. Linux checks are not Windows runtime verification.
The 0.1 checkpoint is the regression baseline, not V1. Artifact version must not be described as production V1 until all gates meet the acceptance criteria.
