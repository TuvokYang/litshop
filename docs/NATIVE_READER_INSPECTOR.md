# Reader inspector split

An ordinary opened PDF/publication/media whose exact attachment and retained
manifest match the selected literature uses the two-section right inspector.
The previous library-only, comparison (whose retained ordinary reader is not
the focused comparison source), deletion, and study-result inspector paths are
unchanged.

The upper tabs call the previous real Info/Abstract/Attachments/Annotations/
Tags/Related renderer. The lower tabs call the previous note list and saved
Reader Assistant history (including its existing scoped asynchronous reads,
delete review, and explicit continuation). An AI summary has no separate
persisted producer or data field in this version: its tab is an explicitly
empty state, never relabeling the bibliographic abstract or an unrelated
conversation as AI output. No provider, write or prompt authority is added.
Existing annotations, attachment opening, notes and metadata actions are
unchanged.

The existing right rail has two section toggles while reading; fold the upper
or lower section and the other occupies the entire height. The original overall
right-pane collapse/vertical divider remains independent. The measured
horizontal separator uses a bounded 22–78% ratio; raw capture only owns its
8px band and excludes the existing outer vertical divider. Scope and physical
view epoch are checked on press/motion/release. Invalid/closed history
continues to use the existing stale-read epoch.

## Verification

Source fixtures: `cargo test --locked --offline -p litshop-gui --bin litshop-gui reader_inspector_ui::tests -- --nocapture`.
Run the existing Reader Assistant history regression tests as well.
Actual desktop acceptance: open a managed PDF; use each upper tab and
lower Notes/saved Assistant/empty AI summary; drag the measured horizontal
seam, fold each section, restore both, and verify the retained height. Drag
the original external right border separately; close all readers and verify
the original full-library inspector. Check real saved history after switching
documents and folding the lower region. A comparison must not substitute the
retained ordinary source as its focused Assistant history. No physical
Windows or new provider acceptance is claimed by source checks.
