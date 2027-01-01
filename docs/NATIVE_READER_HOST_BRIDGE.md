# Native reader content-island ownership adapter

This private native adapter is a bridge to the existing reader/editor, not a
replacement shell or renderer. The canonical WebView layout stays unchanged.
No existing native menu, reader interaction or editor operation is replaced.

## Current source checkpoint

- Functional branch: `feature/native-reader-host-bridge`.
- Source accepted for integration: `79b6ba62accf99bbe9285bf82f550dfce8d4f929` (tree `2aea1a6f118dfc0f17a906c8a5331495b47f808c`).
- Exact Alpha85 source parent: `7bd5d4801b89c3f54d767fb881784b3ad2b7ccb6`.
- Scope: `native_reader_host.rs`, its private module registration, the existing
  PDF/publication/tab loader wrappers, and the ordinary editor pending-state
  observation. Old native entry points still call the same loaders.

## Owner boundary

The future trusted shell host must first physically yield the document region
to the actual native Workbench and retain the same owner window. The adapter
binds that Workbench entity, window incarnation, library root and library open
epoch. Snapshots contain opaque aliases, actual native tab state and bounded
supported document choices; one exact revision admits at most one action.
A changed owner, tab generation/order, actual comparison pane token, selected
unit revision, editor or native pending review/picker retires admission.

The closed native intent vocabulary is Open, Activate, Close (existing
supported tab scope) and PickEditableText. It has no arbitrary path, external
media claim, direct save/delete, annotation mutation or generic RPC command.
Ordinary editor dirty/close review and file picker continue to be owned by the
real native UI. Opened PDF/publication data is validated through the actual
library identity, unit revision, attachment version and SHA commitments before
the existing loader job. A PDF display delta includes its exact original
attachment witness. Rich-note opening follows the existing native structured
note route; evidence and reader-assistant records do not become generic notes.
The actual selected native unit supplies document choices. Admission never
asserts asynchronous open/save completion.

## Actual acceptance

Root's isolated actual Linux locked GUI test build at integration commit
`fefb42ef94253135d3e8d2463fedaa51be991cbe`, tree
`9e03628f373f529de205a8f8779b5f782e51b0c4`, completed in **1m20s**.

| Exact test filter | Actual passed |
| --- | ---: |
| `native_reader_host::tests::` | 4/4 |
| `reader_tabs::tests::` (including same-location generation retirement) | 5/5 |
| `reader_text_edit_ui::tests::host_pending_requires_actual_open_or_close_review_to_retire` | 1/1 |

Total **10 distinct passing tests**. The real library-backed source witness
fixture completed in 1.70s. This is actual Rust GUI-binary test evidence,
including real library/source validation and deterministic stale/one-use
admission; it is not physical GUI interaction, a Windows runtime result or a
WebView-to-native command execution.

## Pending activation

No Wry IPC, production capability or user-facing shell command is registered
by this module. The canonical shell host must verify its real owner window and
scope, then suspend/retire the physical child surface before handing document
interaction to the native reader. Returning to the shell must retire old
capability aliases and obtain a fresh current snapshot. Native dialogs,
file picker, dirty-buffer resolution, editor focus and actual asynchronous
completion stay native-owned. Unsupported media remains unavailable to the
bridge, while the legacy native path remains unchanged. Actual integrated
ingress, window lifetime, focus, and physical visual acceptance are separate
gates; this checkpoint does not claim them.
