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
