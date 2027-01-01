# Exact selected PDF document text context (independent host primitive)

This source checkpoint prepares an explicit local owner-reviewed PDF text
context for the Reader Assistant. It does not alter selection-only
translation, start an Agent, select a provider, upload a PDF or enable
an ACP File API. The Reader Assistant integration is separate.

- Physical exact original or selected PDF delta, never a guessed path,
  URL, substitution, or whole-library read. Core verifies the actual
  bounded file from one opened ordinary file, exact SHA-256, size, unit
  revision, selected attachment version and delta, root/unit/file
  observations and current manifest before returning private in-memory
  bytes. Changed/deleted/non-PDF/cancelled sources refuse. The cap is
  50 MiB, checked against both manifest size and actual physical size
  before allocation, retaining at most that bound. No display-copy file
  or library writer is created.
- Use existing PDFium 8179 runtime identity proof, exact verified bytes
  in one in-memory document open, PDF extraction permission, actual
  one-based physical page ordinal and optional native page label.
  Pages without native text are counted and retained in order, not
  described as verified blank or OCR output. Text ordering is PDFium
  native order. Reject no-native-text documents, page or extracted text
  resource overflow and cancellation; do not return a truncated prefix
  labeled whole-document.
- Explicit resource limits: 50 MiB raw selected PDF; caller lower page
  and encoded text-byte budgets, at most 4096 pages and 16 MiB encoded
  text. Native per-page bounds remain. This is *not* a token estimate;
  the caller must separately establish the actual negotiated model
  capacity and fit the complete reviewed prompt, including existing
  history and context. An unknown context/token budget is not a grant.
- The move-only local prepared context discards raw PDF bytes and
  retains the private source proof. Preview rechecks the exact current
  physical source and current disclosure guard. The exact bounded text DTO
  SHA-256 allows a fresh review of the same selected source after a note
  save to compare text without duplicating the entire preview; the strict
  prior unit revision does not revive. This digest is local, never a grant,
  and is compared only with source identity and separately reviewed metadata.
  Model-facing DTO
  contains only full ordered text pages, optional labels and number
  without native text; no library paths, IDs, raw bytes, hashes, provider
  or model IDs. Known credential matches and recognizable absolute
  device-local locators fail closed; no arbitrary secret detection is
  promised. The owner must review exact outgoing content and revalidate
  authority at the actual provider dispatch; this primitive never
  performs that step.
- At most 10 MiB: local text context only. Above 10 MiB through 50 MiB:
  a whole-PDF raw send requires a separate actual reviewed File API;
  none is implemented or inferred from ACP v1 resource-link/blob
  support. Local text extraction remains possible subject to the above
  bounds, but binary inlining, base64, direct URL and hidden fallback
  are never performed. The typed policy is informational, not an
  executable provider upload capability.

## Source acceptance

Use the locked trusted PDFium 8179 runtime, isolated synthetic local library.
No external document, provider account, network or user credential is needed.

- `cargo check --locked --offline -p litshop-core -p litshop-pdf -p litshop-research --tests -j1`
- Core unit `reader_pdf_source::tests::` (3): exact original/delta,
  wrong version/source/library/type and cancellation; actual same-size
  mutation and physically >50 MiB refusal.
- Research unit `reader_pdf_context::tests::` (2 ordinary: threshold,
  encoded bound, cross-page known secret and path policy).
- Exact ignored Research unit
  `reader_pdf_context::tests::actual_reader_pdf_context_exact_pages_labels_delta_and_disclosure`
  under pinned `LIT_PDFIUM_PATH`: genuine authored 3-page PDF with
  Roman and appendix page labels, two text pages and one no-native-text
  page; exact original and retained delta, full-context budget and
  cancellation refusal, newly blocked disclosure, >10 MiB real valid
  PDF local extraction with FileApiRequired policy, unchanged physical
  source, no model/raw-path disclosure. No actual compile/linked run in
  this source-only checkpoint.


## Native owner full-text conversation integration

The separate `feature/reader-pdf-context-review` branch normally merges the PDF extractor foundation and verified Markdown/context disclosure branch. A PDF selection's native Assistant dialog offers an explicit selection/full-document-text choice before launch. Translation still uses only the selected passage. Full mode requires the owner to select an exact model and independently review the actual bounded text envelope; no raw file or URL is sent. A PDF above 10 MiB receives the explicit dedicated File API requirement for *raw* whole-file upload, but no such provider File API route exists or is advertised. Non-text/scanned pages are counted without inventing OCR.

The full-text context and safe bibliographic metadata bind a distinct provider-key policy and content digest. Saved full-text conversations require explicitly choosing the same mode and exact model/content; the old selection-only route cannot silently continue a full-text record, nor can full mode silently downgrade a legacy record. The complete reviewed UTF-8 wire is limited to 256 KiB, not the original's 50 MiB physical limit. Unknown actual provider model capacity is a denial, not a catalogue estimate. Last actual reported used/size for the exact currently completed reader turn (or zero before the first turn) and conservative pending UTF-8 bytes are included in the owner review and fenced before queue admission, journal/provider claim, and physical writer-boundary admission. A previous completed turn's initial occupancy never authorizes the next full-text request: a fresh actual provider update during that real turn or after its physical completion is mandatory. Pending-but-unwritten idle telemetry cannot establish occupancy for that pending turn. Actual reported occupancy is not claimed as a measured pending token count. On later turns a changed autosave revision requires a fresh physical proof; unchanged physical library root/units/unit identity, exact source and full-text+metadata digest may be reused only with a new explicit prompt approval. Stable native physical directory identities distinguish note revision changes from copied/replaced storage. Metadata/source changes, policy rotations, unknown/changed capacity, and oversize text fail closed without silent truncation or upload.

New source tests (not executed by the authoring agent):
- `litshop-research --lib full_pdf_scope_retains_physical_library_and_unit_across_note_revision`: actual fixture directory identity survives metadata revision but refuses same-path physically replaced unit.
- `litshop-research --test reader_assistant_runtime actual_full_pdf_text_requires_reported_capacity_and_fresh_owner_review -- --ignored --exact --nocapture`: trusted real PDFium, a valid local PDF above 10 MiB, two native pages and actual labels, unknown/small/adequate reported context, denied and tampered source review withheld, actual text-only ACP wire, persisted conversation, refusal of stale pre-turn occupancy after autosave, fresh actual idle report and fresh proof after autosave, original bytes unchanged.
- `litshop-research --test reader_assistant_runtime actual_full_pdf_capacity_drift_before_worker_claim_never_crosses_wire -- --ignored --exact --nocapture`: controlled actual ACP idle usage update during exact admission; changed reported occupancy blocks provider claim/wire and no terminal turn is fabricated.
- Retain existing original/delta/PDF text/privacy, Markdown context/legacy continuation/translation role, exact history configuration, direct transport and GPUI visual tests.

These synthetic local fixtures require isolated HOME, XDG_CONFIG_HOME, TMPDIR and pinned LIT_PDFIUM_PATH where noted; no commercial provider or authentic file upload is tested. Authoring validation is Rust/Python syntax and locale JSON only, actual compile/runtime/GUI acceptance remains a separate gate.


## Post-dispatch persistence fence

An actual successful provider reply and the permission to attach it to a literature unit are independent. After the real terminal, a full-PDF note candidate holds an opaque, exact-key persistence witness for the originally reviewed physical original/delta and bibliographic context. If the provider did complete but that witness fails, the response remains an actual completed reply; the UI marks it **not saved**, creates no candidate, and retires the actor. This does not retry or replay the request.

The sole-library-writer's existing guarded save rechecks the same exact source handle identity/full SHA, stable library/units/unit identity, source metadata and current disclosure policy before staging, after sidecar write, and immediately before manifest commit. Legitimate unrelated note staging may change directory timestamps and manifest revision; it is not a substitute for the same physical file and exact metadata. A writer-time refusal clears the pending candidate and displays a source-change message instead of a retry action. A previously committed identical durable record remains an idempotent receipt, not a new mutation.

The existing ignored actual full-PDF fixture now verifies the real first guarded save, then same-length tamper after an actual second terminal (no new record or unit revision), and a third actual wire held by a local peer until physical source tamper before terminal (true provider Completed response, explicit save refusal, unchanged prior record). No commercial provider or real user material is used. Source syntax validation only until the separate actual gate.
