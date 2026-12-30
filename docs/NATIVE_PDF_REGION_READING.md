# Read a bounded PDF region (native tool)
`read_pdf_region` is separately opted-in read-only native ACP / strict XML.
Existing profile/legacy grants do not automatically gain it. It complements
page-byte excerpt and literal find tools: region selection can isolate a
column or table cell by geometry rather than reading entire extracted pages.

All fields required: exact live literature `id`, `expected_revision`, original
`attachment_id`, `version`, `sha256`, one-based `page`, and
`rect_ppm:[x0,y0,x1,y1]`. Integer coordinates 0–1,000,000 in normalized visible
page coordinates (top-left origin) must increase strictly. No cross-page
selection, arbitrary paths, modified display PDF, scripts, or network.
On Unix systems with a checked owner-only private directory, native original
PDF streaming/staging is bounded at 256 MiB. Windows and other platforms
retain the prior 64 MiB PDF path until owner-only staging can be verified;
native Windows large-PDF staging is unavailable. Core hashes
the complete exact original using a 64 KiB buffer while creating one
private, read-only temporary copy outside the authoritative library. That
copy is verified before/after parsing and removed on scope exit; late
release checks re-hash the original (no second successful-read staging copy).
This bounds Rust source buffering, not the PDF engine's internal memory.
Streaming checksum/copy checks cancellation per chunk. Bounded in-process
PDFium operations cannot be guaranteed interruptible at an arbitrary native
call; current authority is checked again before delivering any result.
An explicitly reviewed immutable original is staged privately and checked;
PDFium verifies its pinned runtime digest, page inventory, and source
identity. Native selection is bounded to at most 250,000 page glyphs,
64 KiB selected text, 512 returned constituent rectangles, and 192 KiB
serialized result. Larger selections fail closed; select a smaller region.

Only PDFium glyph centers within the rectangle are selected. Returned
constituent rects use fractional normalized coordinates and can extend
across the requested boundary when a glyph's center was inside. Native
logical-order reading and derived separator whitespace are not a claim
about visual order or table semantics; no adjacent prefix/suffix is
returned. The selected UTF-8 text and its SHA-256, exact request, original
manifest fingerprint and PDFium runtime digest establish a reproducible
locator, not scientific truth, visual fidelity, or complete page coverage.

A page or region with no selectable native glyphs returns
`native_text_unavailable_in_region`, null text/hash, and no observed glyph
rectangles. This is not a claim that the area is blank. Manual visual/OCR
review may be necessary; no OCR runs and no whole-page correction is
misrepresented as region text. Malformed, unsupported, protected, or
unbounded sources fail closed. Exact original, selection, engine and live
authorization are revalidated independently before results are released.
