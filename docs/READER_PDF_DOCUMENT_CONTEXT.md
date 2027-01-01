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
