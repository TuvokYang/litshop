# Offline publication reader and semantic indexing

This leaf crate contains the workbench's original pure Rust HTML/EPUB
metadata, semantic layout, resource and navigation parser. It does not load
PDFium, invoke an external viewer, execute scripts, resolve XML entities or
fetch remote resources. litshop-pdf re-exports it as litshop_pdf::publication for
existing native reader callers. The core can directly use the same offline
parser without depending on PDF rendering or note-editor code.

EpubReader::extract_index_chapters(max_bytes, max_chapters) returns
complete visible semantic text for each bounded spine chapter, its 1-based
ordinal and exact archive path. It counts cumulative text/path and fixed
record overhead. It stops explicitly before an over-budget or malformed
chapter and returns complete=false plus a warning; no truncated chapter
is passed off as full. A caller binds the parsed bytes to the verified
native attachment SHA/version, aggregates all attachment budgets per unit,
and stores derived search projection separately. An EPUB chapter is not a
PDF page. Exact attachment/version/hash and chapter/path are required
to navigate a derived result. The native ZIP/HTML/EPUB source remains
unchanged and can regenerate this index without exported caches.

Automatic chapter indexing also bounds cumulative uncompressed markup work
independently of retained visible text (default at most 128 MiB); callers can
aggregate a smaller unit-wide remaining input budget via
extract_index_chapters_with_markup_budget. Entry count (30,000), central
directory bytes (32 MiB), source file size (8 GiB), chapter count (5,000),
per-document markup and parser tree limits are explicit. Ordinary and ZIP64
single-volume central-directory metadata are validated before ZipArchive
constructs its inventory. Malformed or unsupported containers fail closed;
a valid partial spine prefix is returned only with incomplete status and
warning. No encrypted/rights-managed EPUB bypass.

## Wave 11 typed derived HTML and caption coverage

extract_html_index(path, start_cursor, max_bytes, max_markup_bytes,
max_segments) derives text from the same native semantic LayoutBlock order
the publication reader displays. Each segment has zero-based block index,
optional exact unique visible fragment and heading level, UTF-8 start/end
offsets into html_index_block_text(block), and complete bounded text. Cursor
continuation preserves every selected byte and never creates a PDF page
ordinal. Source markup is parsed as a full bounded document, not a raw
truncated prefix; over-limit input is explicit incomplete/unsupported.
Native semantic scope is conservative: script/style/template/head/hidden
attributes/aria-hidden and simple explicit inline display/visibility/
content-visibility/opacity hiding are suppressed. CSS stylesheets, classes,
arbitrary CSS syntax and browser computed visibility are not executed.
Math representations and image/media labels are the native reader's semantic
view, not OCR or a transcript of media. An independently verified source hash
and complete contiguous covered ranges are required for full coverage;
a continuation result marked complete means it reached the source's end,
not that its earlier returned segments can be discarded.

extract_caption_index(path, CaptionFormat::WebVtt or Srt, start_cue,
max_bytes, max_source_bytes, max_cues) parses only explicitly supplied local
caption attachments. Strict UTF-8 or Unicode BOM; exact millisecond cue
start/end, optional source cue ID, one-based sequence and visible text.
VTT NOTE/STYLE/REGION control blocks are not transcript text. Supported inert
subtitle styling is stripped, recognized entities decoded, unsupported
markup/malformed clocks rejected with explicit partial status. Segmented
VTT X-TIMESTAMP-MAP needs an explicit media mapping and is not guessed.
Overlapping real cues retain exact timestamps. Text, source, cue count,
block/line and parser limits are explicit, and a partial result has a
continuation cue only when the budget can be resumed. No network, execution,
speech recognition, inferred media association, or claim that supplied cues
cover all audio/video speech. Exact attachment/version/SHA identity belongs
to the caller's authority, not a filename heuristic.

### Bounded continuation (Wave 12)

For EPUB, `EpubReader::extract_index_chapters_from(start_chapter,
max_bytes, max_chapters, max_markup_bytes)` resumes at a 1-based declared
spine ordinal. Each returned chapter remains a complete semantic record;
`next_chapter` is present when a budget prevented the next chapter from
being emitted. Parser/resource failures are explicitly incomplete and have
no resumable cursor. `complete` means the current call reached the end of
the declared spine, **not** that earlier chapters were independently indexed.
The caller must verify the exact same immutable attachment identity and
retain a contiguous earlier prefix before publishing complete coverage.
Existing extraction methods start at chapter 1.

HTML and caption cursors retain their original exact block/range and
cue-ordinal semantics. All three support calls from fresh source readers.
The large independent fixture tests reconstruct the identical canonical
sequence from multiple bounded calls and compare it to a one-shot read;
source bytes are unchanged. HTML and captions currently reparse the bounded
source on each call (caption revalidates prior syntax), so this is a memory
and budget continuation contract, not a constant-time seek or a promise
of 10× whole-application speed. The Core only reports coverage that it has
actually persisted; this leaf API does not itself persist progress,
automatically resume Core index jobs, or alter source bytes.

### Core whole-block semantic continuation (Wave 13)

The new `extract_html_index_whole_blocks` is the canonical Core index
projection: one whole visible native semantic block per search record.
Its cursor is an exact block ordinal with byte_offset 0. This fixes
arbitrary segment boundaries cutting a word or literal phrase into
different search rows. Literal phrases and AND match within that same
semantic block, not across distinct blocks/chapters/cues or attachments.
The older segmented leaf API remains useful for bounded reading and is
not the Core search projection. A block that cannot fit the requested
budget yields no partial block, and a larger bounded step can resume.
A single canonical block over 16MiB is explicitly unsupported, never
reported fully indexed. The Core's bounded continuation step permits up
to 32MiB to accommodate any supported whole semantic block or chapter.
The source parser is re-run locally per continuation; original source
bytes and exact SHA/attachment version are verified before and after.

### Large standalone HTML snapshots

The offline file reader and search index share one projection. The on-disk
admission limit is 10,240 MiB (10 GiB). It is not a 10 GiB DOM allocation:
files over 16 MiB are scanned in 64 KiB chunks. Long contiguous ASCII base64
runs in inline media URLs are reduced in memory and accepted only if the HTML5
tree confirms that the replaced spans are inert (media source attributes,
direct head/body styles or scripts, or comments). Source files are never
modified. Small inputs continue to use the unaltered HTML5 and encoding path.

The compact UTF-8 markup still has to fit 16 MiB. Large semantic documents,
legacy encodings, wrapped base64 or unrecognised embedding forms may therefore
report incomplete coverage; they are never silently indexed from a prefix.
Preserving native semantic layout means image labels, not arbitrary remote or
embedded browser content. File reading is linear in raw source size. Index
results report physical bytes read separately from compact markup charged to
the caller's parser budget. The EPUB chapter size limit is unchanged.
