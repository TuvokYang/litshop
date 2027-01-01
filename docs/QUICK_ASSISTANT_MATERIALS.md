# Quick Assistant selected material review (source-only foundation)

This feature adds a host-native `QuickMaterialDraft` / move-only `QuickMaterialReview` and move-only `QuickMaterialAdmission` in Research. There is no new tool, provider upload, file access grant, workspace copy, background fetch, automatic attachment read, or sending entry point in this checkpoint.

## Owner use, once a real reviewed route is available

- **@** selects an already existing literature unit at its exact current revision. The material preview contains only title, creators, date, publication and a real normalized DOI if available. No abstract, file, notes, URL, internal identifiers, attachment paths, result seal or arbitrary metadata are exported.
- **+** selects a concrete text range from the actual managed UTF-8 original (exact unit/revision/attachment/version/SHA, byte offsets and quote). It can also select a range from a separately owner-picked ordinary native text file using the existing strict Core file and encoding proof. Both paths require a proper, explicit nonempty partial excerpt (max 8 KiB); whole-file sending is not implemented. No model-supplied path, raw binary, PDF OCR/conversion or guessed quote occurrence.
- The exact native preview and complete new question are reviewed. Fixed material instructions treat the selected content as untrusted data. There are at most eight materials, 16 KiB question and 64 KiB complete wire/visible representation; these are measured byte caps, **not** provider token or context-size claims.
- Selected managed originals are fully verified locally against one actual source digest (managed text up to 1 MiB), checking the complete decoded source against the live credential/local-locator boundary to avoid truncated material escaping a secret/path check. Only the proper selected range is serialized, never the complete source. Ordinary files use existing strict source decoder and physical identity. Unknown/malformed/oversized/binary/credential material fails closed, with no hidden masking or alternate source.

## Exact authority and the remaining integration

A draft holds actual physical root/units/unit directory handles and exact authoritative manifest/attachment identities. Local file proof uses the existing `EditableTextSource`. Every preview is re-read and compared before preparing the wire; copied/moved roots, stale revisions, changed bytes (including outside the displayed range), and newly guarded content invalidate it. The owner review is bound to the actual Quick Assistant lease/chat/epoch/config revision/idle turn, exact question/wire/visible preview, and a fresh private nonce. The affirmative review consumes once and carries a digest; same bytes in a later review do not borrow old approval. There is no automatic retry.

The future host must obtain `QuickAssistantState` and `SessionStatus` from its actual single owned lane, not from frontend assertions. After the explicit digest approval, call `QuickMaterialReview::consume` with the live conversation `ResultGuard`; only that move-only admission can then enter a separate exact worker admission. The worker must hold the exact same Quick actor and reviewed config/turn restrictions and call `QuickMaterialAdmission::check_sources_before_wire` again with its actual live guard immediately before the provider write. Preserve the approved visible projection in real archive. A plain `send_text` or generic prompt concatenation is not an acceptable material integration. There is no such material dispatch path in this isolated source feature; UI controls remain held/unavailable until that exact real port and actual tests are merged. No MXC claim or provider-side filesystem isolation is inferred.

## Source test selectors

`cargo test --locked -p litshop-research --lib quick_assistant_materials::tests::` in a canonical disposable local fixture (no commercial provider).
- Real managed unit/item metadata and text attachment with exact range; excluded metadata/path/IDs/outside text; no whole/guessed excerpt; actual byte change beyond selected content invalidates proof.
- Real ordinary text selected range; full range denied; newly registered known secret at a partial range boundary, path hidden outside selected quote, and stale source all denied.
- Actor review digest includes exact configuration and fresh review identity; real unit revision drift denies the local pre-wire source check. The isolated test constructs a private binding for local data checks, **not** an actual ACP actor.
- On Unix, moving a reviewed library root and recreating the same path does not transfer its physical identity.

Physical Windows behavior and provider/worker wire acceptance remain unverified in this source checkpoint.
