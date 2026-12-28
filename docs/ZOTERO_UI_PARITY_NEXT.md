# Next UI gate: familiar Zotero desktop layout first

The Wave20 redesigned native GPUI shell is a working intermediate layout, **not a verified visual/interaction match to Zotero**. The user now explicitly prefers first matching the familiar Zotero UI rather than inventing further styling. Retain the independent Rust/GPUI implementation and independent vector icon set; no Zotero code or asset copying. Prioritize matching user-visible navigation and behavior rather than branding.

## Actual reference capture

- Open pinned genuine Zotero 11 Linux desktop in a new isolated disposable synthetic profile, never a real user's profile/library or account. Runtime /tmp/lit-zotero17-runtime/Zotero_linux-x86_64/zotero, verify exact archived binary identity. Use （external validation archive） documented fixture/profile setup and authenticated TCP Xvfb (/tmp/lit-x15/root/usr), separate display and fresh cookie, no sandbox bypass. Use owned synthetic 1k fixture ZIP or smaller owned bibliography, not user data. Actual official UI screenshots have not been captured in this pass; the reference step remains.
- Capture same dimensions, scale, theme, language, visible selected item, and comparable original synthetic PDF in Zotero and litshop. Actual actions: select, expand attachments, open reader, select annotation, edit note, context menu, preferences. Label screenshots honestly.
- Inventory real menu order, top tab strip, toolbar groups, collection tree and tag filter, table columns, sort, right item pane sections/tabs, reader outline/sidebar annotations/notes, keyboard and context workflows. Use actual current Zotero 11 rather than guessing from old screenshots. Preserve explicit disclosure/security prompts where they intentionally differ.

## Implementation gates

1. Match Zotero actual workspace/nav hierarchy, pane widths and resize/split behavior, familiar chrome/menu placement, dense rows, icon affordances and selected/hover states, using independent assets. No marketing tagline/status like 无需登录 or raw internal IDs; real sync/index/error status only.
2. Normal Info/Attachments/Notes/Annotations/Related edits belong in familiar item-pane sections, not old full-page detail form. Keep exact typed refs and read-only originals. Improve rich-note ordinary editing toolbar toward familiar inline selection, not a large block form; advanced JSON opt-in. Current structured block editor is not complete Zotero WYSIWYG.
3. Reader: centered fit page/zoom, tabs, familiar sidebar and annotation controls. Match actual Zotero reader after reference; no continuous scroll/thumbnail/outline parity claim until implemented and tested.
4. True arbitrary-column global sort/filter needs Core authoritative indexed ordering and cursors. Current non-default sorts explicitly apply to loaded results only; improve multiselect/context and keyboard, column resize/reorder. No simulated global sort.
5. Separate Sync connection/status/active conflict from Backup/Recovery disaster operations. No duplicate restoration under Sync. Keep preservation, derived index reset and recovery review separate; reduce nested cards/debug text. Match actual Zotero preferences/dialog hierarchy where applicable without losing independent WebDAV recovery.
6. Compare real screenshots and genuine user interactions after each relink, record source/ELF hashes and independently read persisted results. Never offer mockup as running screenshot. Windows build separate; no physical Windows runtime claim.

Wave20 intermediate shell, split Sync/Recovery, dropdown/context menu, centered fit reader, note editor and actual indexed backlink rebuild evidence: （external validation archive）
