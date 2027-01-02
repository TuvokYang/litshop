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


## Native takeover dark chrome acceptance

Exact source `40ed0b3c78b29dcb85b51200a684ed96c1d8fc92`, tree
`5d261a86689a7c784042b68f524012074e5b9881`, is based on the integrated
canonical workbench `9dc23a095fd6f99fa565694b7e6d5784a241df69`.
Root's actual locked Linux GUI compile succeeded, and
`native_palette::tests::` passed **4/4** (including the canonical
header/selected-navigation token assertion, selected-glyph contrast and
constant PDF paper test).

This targeted change only replaces legacy palette lookup for the actual
native takeover's dark workspace header and selected navigation. The
existing light values, geometry, SVGs, toolbar positions and document
rendering stay unchanged. The dark header uses the canonical
`--sidebar` (#212227), selected navigation and its selected hover use
`--selected` (#3b424c), and selected glyphs use `--ink` (#e7e7ed).
Calculated selected-glyph contrast changes from 1.61:1 to 8.24:1.
The test compares the actual WebView CSS tokens; it is not pixel screenshot
comparison and does not claim Windows physical rendering.

The currently integrated physical host still conceals its whole private
WebView child when actual native reader content is active. Merely matching
these semantic colors does not turn whole-client native takeover into a
composited canonical WebView frame/content-island. The native PDF,
HTML/Markdown full-page source/preview controls and independent floating
reader assistant remain their existing actual native implementations.
Integrated physical Windows focus, window lifetime, reader interaction and
whole-workbench visual parity remain separate acceptance gates.
