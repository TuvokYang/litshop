# Native GPUI canonical composer and task header alignment

Basis: exact dev `7639011d4839856db9c3257e1ead933b4bab3912`,
tree `b6659eeb6dabd36f7458ced1eff28f16ac7ea076`. The later separately
integrated native WebView host is a reference only, not a dependency.

## First phase: actual composer hierarchy

The confirmed WebView composer has a 780px cap, a real three-row editor
that can grow, an upper authority line, a single inner input-action row
(@, add, capabilities, remaining actions), and a separate bottom
Agent/model/thinking/telemetry row. The earlier native ordinary
AgentWindow put @/add/capabilities in the metadata toolbar, and the
native Coordinator/manual/pending/running task composers were a different
single-border, single-control-row surface.

The existing actual native input state (three to six rows) and maximum
width stay intact. Shared native layout helpers now give all these
composers the same outer authority, inner input and action row, bottom
metadata hierarchy using the existing theme palette and policy-anchor
measurement. Retain 34px native hit targets. Existing ordinary controls
move, not reimplement: attachment, context, permission, capability, voice,
queue, send/cancel, actual current provider model/config, quota and TPS.
The actual native owner Connect/Disconnect use the existing Agent menu
position and original reviewed handlers. Pending scheduled task tool
review is in the authority row; save/review, stop and retained owner
input still run only their exact original scheduler handlers.

Native research owner views on this baseline do not carry the ordinary
SessionManager's negotiated data. Their model/thinking/account/TPS and
usage view are therefore explicitly unreported —, with the same local
context detail ring and unknown categories; no fictitious provider data,
new capability, or ordinary-session reuse. Unavailable @/attachment/voice
are non-interactive slots, retaining the actual frozen capability popup.
The subsequent native real research telemetry phase requires exact
admitted actor projection and separate actual acceptance.

Source gates: four changed Rust files parsed from the exact local parent
through the installed rustc `-Z parse-crate-root-only=yes`, real
full-file hashes independently computed from that parent before
checkpoint. Both locale JSON documents parsed. The geometry/unknown
data test is included; locked full GUI typecheck and actual native
visual/interaction tests still pending the root's serialized build.
No source checkout, dev, Wry/IPC, library data or authority changes.
The task header/independent TODO alignment is a separate next checkpoint
on this same feature.

## Phase 2 — native task header / independent TODO

The manual and Coordinator conversation headers now use the confirmed toolbar pattern: collapse/copy on the left, real scoped observation on the right, followed by actual title/role and separate summary. Copy is a portable v1 TaskReference, not an action permission. Reassembly/deletion remain visibly unavailable unless a reviewed action exists. Existing role, prompt, assignment, graph, resident and authorization controls remain on their original real handlers. TODO has one whole-row trigger with compact ring/count and actual current title when collapsed, independent of the summary disclosure and composer. The physical layout does not reuse ordinary AgentWindow telemetry for a research actor. Child statistics use only observed exact task metrics, and Coordinator statistics use only the latest visible archived turn, never a task aggregate or a live/account quantity. TPM is derived only from comparable reported input/output and elapsed terminal turn; unknown data and costs stay neutral. Native chart uses the unchanged canonical WebView asset.

Source tests: `task_header_chrome::tests` (portable reference, truncation/unknown rates, comparable terminal rates), existing dashboard/task header and `canonical_composer_native_measure_and_neutral_context`. Root's locked GUI compile, actual test and physical visual validation remain required; this source checkpoint is not a Windows/native visual acceptance claim.
