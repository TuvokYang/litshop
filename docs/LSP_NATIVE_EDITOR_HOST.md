# Native ordinary editor / LSP owner worker

This research feature adds the actual narrow worker handoff between reviewed LSP service and native ordinary-text tab, without enabling automatic language-server execution or changing the separate browser/VSCode lanes.

1. A future trusted native host explicitly requests `review_native_editor_lsp` from the active ordinary-text tab. The move-only local witness includes current Workbench root, exact editor UUID, held editable source and selected codec revision, the actual confirmed language and its tab-local revision, and decoded live buffer. Ordinary source admission covers all currently typed LSP extensions in two bounded native chooser filters; this does not activate parsers or servers. Known extensions have a typed language default (uppercase `.C` is C++). The existing language slot in an ambiguous `.h` tab offers an explicit C/C++ choice; an unresolved header or unknown LSP language cannot obtain a launch review. Changing the choice invalidates an earlier review without changing text, selection, encoding or undo state. It does not auto-start or reconfigure an attached worker. Revalidate the witness immediately before native reviewed launch and again before attaching the worker port. No call is made by opening a document, cursor movement, edits, or paint.
2. Independently approve the actual configured executable/workspace and native host authority; initialize real `LspService`. Only a Ready service with successful actual didOpen can construct `EditorWorker::attach` and its unique `EditorPort`. The returned port carries the actual reviewed didOpen language; native attachment requires it to match the exact confirmed language as well as the document, path and text. The port admits no additional files, shell, provider, install, configuration, or OS permissions.
3. The future native process owner drives one worker on command wake and actual transport read readiness/deadlines. `EditorPort` holds a single bounded latest UTF-8 snapshot and a single latest exact diagnostic frame, with a capacity-one notification channel. No text copies on ordinary cursor movement or when language service is detached. A newly submitted revision clears stale pending frames and supersedes unadmitted edits. A native write already admitted to stdio cannot be undone by a later UI edit; its results are still ineligible once the owner revision changes.
4. Each actual service diagnostic frame crosses only the owner mailbox. The port checks UUID, server epoch, owner revision, actual text SHA and increasing sequence before delivery. GPUI then revalidates UTF-16 ranges/byte positions through existing `Projection`; its native rendering reads only the actual active text. Real empty diagnostics and unavailable diagnostics remain different. No raw server URI or arbitrary JSON callback enters the native widget.
5. Close/deactivate, source codec switch, atomic source Save, library relocation/supersession invalidate and drop the exact native port; no automatic reconnect or reuse. A close wakes the worker and discards all unadmitted edits, requests the actual service shutdown/exit and native retire. A failed native reap remains uncertain. Stale frames cannot reattach to a different tab/epoch or restore a closed worker.

The existing native toolbar only shows actual diagnostic count, unavailable, awaiting, closed or uncertain **when** an actual port is attached. There is no production process factory or launch button here. No fake underlines or zero-error badges are shown for missing observations. Native inline wave decoration remains separate from this worker bridge: the existing GPUI component diagnostic popover interprets server text as Markdown and must not be fed arbitrary LSP messages. The validated projection is available for future owner-controlled inert drawing/hover; do not replace the real InputState with a second display editor. Ordinary edit/IME/undo/save, existing toolbar and full-height layout remain intact.

## Actual tests

```sh
cargo test --locked --offline -p litshop-lsp --test reviewed_service -- --include-ignored --test-threads=1
cargo check --locked --offline -p litshop-gui --tests
```

New controlled local Python process fixture reuses the reviewed service peer. It denies another owner, rejects valid-range older data before a queued actual edit, coalesces two submissions into one real didChange, distinguishes null/empty/actual pull, discards a final pending edit on close, and verifies actual shutdown/exit/reap. Native projection pure test `actual_service_dto_retains_empty_vs_unavailable_and_rejects_wrong_text` checks DTO coordinate/text and sequence preservation. The same actual worker fixture verifies its observed Fortran launch language and refuses a C++ owner match. The native `exact_native_language_choice_rejects_unknown_wrong_and_stale_header_selection` test covers unresolved C/C++ headers, wrong/stale choices and distinct uppercase `.C`/SystemVerilog identity. Core `explicit_source_type_registry_refuses_credentials_and_binary_content` covers actual ordinary source admission across both bounded extension filters, including scientific/HDL contents, unchanged bytes, immutable managed-root and renamed binary rejection. Neither is an installed language-server or physical Windows test.

## Verified Alpha83 independent branch checkpoint

Exact tested commit `9b01ea5746409fa8924d02233b69cdbd739b7e3a`, tree `1b292a03d7dea4dc98a84096127557bf25ba0199` (Linux x86-64, ordinary standalone LSP target, Rust/Cargo 1.101.0). The published source and ordered ancestry were independently re-fetched and the checkout tree matched. On a dedicated LSP target (not the shared application build), with locked restored dependencies and no network fetch:

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
  cargo test --locked --offline -j1 -p litshop-lsp -- --include-ignored --test-threads=1
```

Actual exit status 0: **23/23 passed**, no failures or skips.

| Test target | Passed |
| --- | ---: |
| Unit tests (coordinates, framing, registry, projections) | 13 |
| `diagnostic_revision_fence` | 2 |
| `protocol_stream` including actual controlled process stdio | 3 |
| `reviewed_service` including all three controlled local Python subprocess tests | 5 |

Actual `actual_editor_worker_channel_coalesces_edits_and_refuses_stale_owner_delivery` now checks the successful owned Fortran didOpen language and rejects the same document/path/text when the expected language is C++. The existing semantic full/delta, current text/actor/revision, shutdown and reap tests also passed. This is not an installed language-server capability, production spawn permission or real GPU tooltip test. The Rust compiler emitted one pre-existing unused-import warning in `language_registry.rs`.

**Still pending:** the Core ordinary-text admission regression and native GPUI language-choice/presentation test source are included but were **not compiled or executed in this acceptance**. Native `cargo check`, actual C/C++ header menu interaction, Fortran/HDL file picker, native paint/interaction, and Windows/macOS physical runtime remain unverified. The locked core application build is distinct from the small LSP crate test; do not report the 23 LSP passes as evidence for those layers.

## Controlled bounded owner-driver experiment (verified, not a production backend)

Exact test-only source commit `8ac2b02fd2ffa9670ee1949aefe2e7df58c31e3a`, tree `001fe52f8528011d1536f9e25d6a3ff13a2efd2c`. It adds only `tests/owned_stdio_driver.rs` and the embedded controlled Python peer. Linux-only, one owner-reviewed fixture process, no descendants or actual installed language server. No production process factory, launch mode, GUI route or custom server command is enabled.

The experiment runs the existing strict `read_frame` on an independent bounded pump; only a complete accepted raw packet enters a capacity-three queue. The owner uses the same `LspService`/`EditorWorker` and strict parser, independently drains editor commands, and distinguishes full-frame events from quiet polling, EOF, malformed framing or expiry. Fixture stdin uses a bounded nonblocking pipe write; the actual fixture child must be reaped and its reader joined before reporting retirement. Graceful successful exit and forced retirement are separately observed. The product still needs real owner authority/process-tree isolation, cross-platform I/O, and a durable native retirement/reattachment gate; this fixture does not establish production queue-overflow/write-stall or descendant containment coverage.

Actual locked/offline, single-job independent LSP run (same debug/incremental flags as above):

```sh
cargo test --locked --offline -j1 -p litshop-lsp --test owned_stdio_driver -- --include-ignored --test-threads=1
```

**3/3 passed**: actual quiet peer receives only the latest coalesced edit and emits the exact diagnostic, with real C++ `.h` owner binding (wrong C rejected) and clean shutdown; actual partial header and body close at the bounded fixture deadline with real forced reap/reader join and no invented diagnostics; actual partial initialize expires without exposing a native port and the process/reader are reaped. A subsequent **complete 26/26** LSP test run on the same exact tree (`--include-ignored`, one test thread) passed all original 23 tests and all three new tests. Core/GPUI/Windows/macOS remain unverified as above.

## Exact native retirement fence (Alpha85 independent checkpoint)

Source commit `01dc5698423657026dcf2eb63f7019d244481064`, tree `d69ff2449876cda391197ae1519ffa770cbdabf5` (same independent feature, not dev). `EditorRetirementWatch` retains the actual mailbox key/document/epoch and observes its state without blocking; busy, poisoned, closing and uncertain are not proof of retirement. `EditorRetirementFence` deduplicates the exact watch identity; only real `WorkerStatus::Retired` satisfies it. More than four unresolved watches latch further review closed instead of making room by silently discarding uncertainty. Native ordinary-editor clear/deactivate/save/codec change/source replacement and stale attachment retain the actual worker watch across the tab lifetime and recheck it before another language-service review. Ordinary editing is not blocked by this language-service fence. This is an explicit retirement foundation, not a startup reservation or support claim: a supported, owner-reviewed process factory, pre-spawn one-use reservation, and actual host-wide process-tree cleanup remain required.

The exact tree passed **28/28** actual independent LSP tests with the same locked offline single-job command (`--include-ignored`, debug/incremental disabled): 15 unit, 2 revision, 3 driver, 3 protocol, 5 reviewed service; zero failed/skipped. Two new unit fixtures check busy/poisoned/uncertain and bounded overflow; the existing real driver tests now drop the actual owner port, retain its exact mailbox/epoch witness, and permit the retirement fence only after the actual clean/forced child reap and reader join. The unit fixtures intentionally change synthetic mailbox states and do not establish physical retirement themselves. Core/GPUI were not built or exercised in this acceptance; no native production launch route or Windows/macOS runtime is claimed.

## Syntax grammar audit (exact existing lock/cache)

Current gpui-component=0.5.1 has optional `tree-sitter-languages` selecting 28 grammar dependencies. This checkout's Cargo.lock/cache contain only tree-sitter 0.25.10, tree-sitter-json 0.24.8 and tree-sitter-language 0.1.9. Therefore don't activate the feature blindly, pretend another language is JSON, or fetch dependencies from editor actions. Its bundled feature covers Python, C, C++, JavaScript, TypeScript, TSX, etc., but **not** Fortran, VHDL, Verilog, SystemVerilog. Those remain plain/no grammar until separately reviewed and actually registered.

A minimal future native grammar rollout should pin independent parser crates/versions and reviewed query files, preserve licenses and tree-sitter ABI compatibility with 0.25.10, and install them only through an explicit source/lock review and offline verified build. gpui-component's public `LanguageConfig::new(name, language, injection_languages, highlights, injections, locals)` and `LanguageRegistry::register(name, &config)` support exact static registration without enabling all 28 languages. Register distinct Python/TS/JS/C/C++ and HDL names only with actual corresponding parser+query; SV and Verilog keys are distinct, and don't guess .h C/C++. Use bounded grammar build/parse/highlight fixtures with real representative sources, malformed code, UTF-8, and explicit absent grammar negative. Current code checks exact registered key through `languages()`, never `language()`'s default JSON fallback. No network/download or grammar dependency changes were made. LSP diagnostics and syntax grammars are independent capabilities; one cannot substitute for the other.
