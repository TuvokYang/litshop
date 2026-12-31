# Native dialog layout audit

This checkpoint is a source/layout consistency audit, not a screenshot or
Windows acceptance run. The existing native owner/frame remains responsible
for the real caption, opening and closing the child only. The operation
review, exact mutation/transfer confirmation, cancellation and job authority
are not replaced.

| Owned window | Result |
| --- | --- |
| New literature | One title field, no duplicate interior caption, fixed right-aligned Cancel/Create. |
| Advanced search | Scrollable filters and result-type choices; fixed footer for all/reset, Cancel and Search. A successful search reveals results in the parent. |
| Batch edit/review | Flexible list, no duplicate selection-clear/close controls; independent review details and footer keep exact review visible. |
| Organization | Retain collection tree visibility, collection operations and saved queries; remove legacy management-view close toggle and keep one footer Close. |
| Library configuration | Field companion icon is 32px, footer text controls 28px, Cancel/Apply right-aligned; active transfer cannot be dismissed through footer bypassing native close veto. |
| Sync review | No duplicate title/close in content header; bounded scrollable progress/results and fixed close/cancel only when allowed by the coordinator. |
| Advanced operations | No duplicate header; scrollable operations and fixed Close. |
| Package import/export/Zotero | Existing verified picker, progress log, cancellation and background import behavior retained; consistent field icons and fixed footer controls. |
| Import recovery / duplicate finder | Remove duplicate caption, align footer controls and retain actual acknowledgement/review boundaries. |
| PDF external open/export / annotation note | Scrollable source/path/notice/detail; same-height field icon and bordered footer; explicit child-close restoration. |
| Online literature acquisition | Preserve fixed review/prepare/publish slots to prevent a preceding click authorizing a later step; do not allocate empty feedback strip. |
| Research results | Remove duplicate caption; keep result tabs, preview, publication and publishing veto. |

Additional layouts inspected: research creation/archive, board role routing,
TODO history, research literature link picker, Skills/PTC/secret manager,
workspace sync, MCP manager, and attachment/audio preview. These have
distinct task-specific views and existing review/close semantics; not
rewritten by this checkpoint. The MCP manager has remaining independent layout work. The fallback path picker now uses a compact 240px single-path / 390px multi-path window, one caption, a scrollable form, and fixed actions; its presentation is centered over its exact initiating window. Its result sender and picker generation fence are unchanged. Global owner-relative centering
belongs to the common owned-dialog frame, not individual content views.

The new modal controls in the design system are opt-in; the original toolbar
and conversation controls are unchanged. The geometry unit test checks the
28px named action, 32px field companion, and center alignment. AST parsing
of changed Rust modules and whitespace checks are available as source
evidence; actual native visual review still requires a built GUI and display
environment (especially Windows caption/ownership and OS DPI behavior).
