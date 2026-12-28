# Native CSL citations

The Rust citation API uses the maintained Hayagriva CSL engine with bundled styles and locale data, accepts independently supplied custom CSL style and locale XML, and renders complete ordered citation clusters and bibliographies together. Document revision and source unit revision fields are retained in the result. Locators, labels and stable cluster IDs are part of the versioned document request; adapters check document state before updating.

V2 conversion preserves structured creator roles from migrated Zotero/translator metadata while the native creator list still matches the source, rather than interpreting editors as authors. The importer preserves originals and unknown fields; CSL projection normalizes validated DOI, ISBN and PMID, and does not publish invalid or stale source IDs as citations.

Test entrypoints:

```
cargo test -p litshop-citations
cargo test -p litshop-citations --test csl_golden -- --nocapture
```

Golden fixture coverage includes APA and Chicago author-date page locators, IEEE and GB/T 7714-2015 numeric style, custom CSL style/locale and migrated author/editor roles. These are offline fixture comparisons, not exhaustive certification against all citation processors. The document integrations are described in [Office](../../integrations/office/README.md).

## V4 selected bibliography export

`export_bibliography(source, ids, BibliographyFormat)` exports exactly the selected native unit IDs in caller-supplied order. Formats: CSL JSON, RIS, BibTeX/BibLaTeX and EndNote tagged. Native bibliographic metadata is normalized, and internal attachment paths and unrelated source metadata are excluded. Tagged field newlines are collapsed to prevent record injection; BibTeX uses escaped field contents and collision-free native IDs. CSL JSON retains richer structured data; .lit remains the whole-unit lossless transfer format.

## V5 explicit note sharing

Metadata-only export remains the default. `export_bibliography_with_notes(source, ids, format, true)` is an explicit opt-in to include selected units' native note text (not note resources or attachments): CSL JSON standard note plus the independent lit-notes list, repeated RIS N1/EndNote %Z, or BibTeX escaped merged note. Tagged whitespace is normalized to prevent new record injection; exact full rich note content and resources require native .lit transfer.

V6 actual native CLI interchange verified corporate creator grouping and order across CSL JSON, RIS, BibTeX and EndNote. RIS trailing comma, tagged `%Q`, and BibTeX braced organizations preserve literal identity (including internal commas). Native CSL typography now survives simple Word rich controls and ODT bookmark output, verified by actual LibreOffice-rendered PDFs; see the Office integration README.

### V8 date fidelity and native edits

CSL JSON import now projects a full date range (for example 2022-11/2023-02-03)
or a literal date into the native date field. If unchanged, native CSL export
retains the exact structured date range and source qualifiers such as circa,
rather than overwriting it with the first year. Native date, URL and publication
edits or clears override stale source CSL values; a duplicate stale publisher
from the source does not overwrite the edited native book publication. A native
publisher field retained independently of a native publication remains available
when there is no raw CSL source publication. RIS slash-form dates remain parsed.
Text-only transfer formats have their respective date and formatting limits;
the native .lit document and CSL JSON preserve richer date data.

Actual Linux CLI SHA-256 2310b881e6647d9d08c4515301e6a8878a57a3a3a93ed110ebece2e4881adf08
passed exact CSL JSON native import-export-reimport of a date range with circa and
a literal date. The same smoke also tested migrated typed note citations, not
just output shape. See lit-import/tests/test_native_rich_cli.py and
（external validation archive）

Final Wave 8 debug executable SHA-256 35a8e1f5d7f2efe8718fd582f7784ed99d789a8851ebe36fbe2e5c0d0b847aed
also passed exact date range/circa/literal native CSL JSON import-export-reimport,
and the actual Office roundtrip script passed all four bibliography formats
with real LibreOffice DOCX/ODT opening, export and rendered PDF journal italics.
See （external validation archive） Actual Windows Word Office.js
desktop and Google Docs account integration remain unverified here.

### V10 dependent style and tagged interchange

The API can now receive a dependent CSL XML in `style_xml`. Its
`independent-parent` link is resolved only from an exact bundled style ID
or from a caller-supplied `parent_style_xml` whose own CSL `info/id` exactly
matches. A dependent style’s default locale overrides the parent’s default;
an explicit request locale still takes priority. Unknown, mismatched or
nested dependent parents fail without fetching any URL. Custom locale
XML remains local. Per-item affixes are not exposed by this Hayagriva
version: cluster-level affixes remain supported. This does not imply full
Zotero citeproc UI or all CSL implementations' feature parity.

RIS, BibLaTeX and EndNote-tagged exchange now carries additional portable
genre, edition and series fields; RIS preserves common additional types
including patents and datasets, journal abbreviations and numeric page
range start/end tags. The tagged name parser retains a named person's
suffix, and a final comma indicates a literal institution/organization.
BibLaTeX retains more journal abbreviation, short title, total page
count, version and genre metadata. Portable tagged formats still cannot
represent every CSL name particle, typed date or rich resource exactly;
CSL JSON and .lit are the richer interchange choices.

Offline Google Docs replacement plans reject duplicate citation marker
IDs, duplicated provider named-range IDs and reserved marker syntax in
replace-all citation text (which otherwise could cascade into another
replacement). Named-range refresh still requires an exact nonblank
provider revision, and no external account is contacted by this helper.

The actual V10 CLI roundtrip exposed a pinned upstream Hayagriva 0.10.1
limitation: its CSL JSON date resolver panics on valid date intervals.
The native render boundary now rejects any interval in CSL date variables
(including raw and date-parts forms) with an actionable error before the
processor runs. It does not silently substitute a first year or modify
the stored metadata. Exact ranges remain exportable in CSL JSON and
BibLaTeX. Until an engine supporting intervals is integrated, a separate
record with a deliberately chosen single date is required to cite it.

## V11 optional local citeproc service (date interval rendering)

Native Rust Hayagriva remains the default engine. Its date-interval guard
remains active rather than misrendering or crashing. For a document that
needs actual intervals, the Rust citation service optionally accepts an
**explicitly installed, trusted local Pandoc executable** via
`render_with_pandoc(source, request, absolute_executable_path)`; the CLI
option is `csl-render request.json --pandoc /absolute/path/to/pandoc`.
The executable never comes from the request JSON or remote connector.
No binary is bundled, downloaded or automatically selected. No service
account is required.

The adapter runs Pandoc's independent citeproc processor with `--sandbox`,
a private temporary working/data directory, explicitly local CSL XML and
CSL JSON references, bounded input/output and deadline, no shell, filters,
scripts, remote style lookup or resources. Pandoc's own sandbox is not
an OS guarantee against a malicious executable; select only a trusted
installation. It validates actual citation cluster and bibliography unit
IDs/order, and accepts only safe native inline markup (links remain
visible text, not active hrefs). The default engine is not silently
substituted if this adapter fails.

Actual Linux integration uses independently installed Pandoc 3.1.11.1
(JSON AST 1.23.1). It produced an exact CSL interval citation
`(Doe, 2022–2023, p. 42)` and bibliography with native italic journal text
from the stored two date endpoints without mutation. Run the real test
with `LIT_TEST_PANDOC=/usr/bin/pandoc cargo test -p litshop-citations --test pandoc_local -- --ignored --nocapture`.
Current adapter gates: in-text styles, normal/prose citation purposes,
English numeric page locators, no note-numbered clusters or separate
custom locale XML. Other features remain native-engine capabilities or
explicitly unsupported, not silently approximated. External Word/Docs
adapters still use the native default service; this optional CLI/library
service is not claimed to be installed in those hosts.

Expanded actual integration additionally verified a sorted multi-item APA
cluster, narrative/prose citation, IEEE numeric citation and native
bibliography ordering with a month-level interval, and a dependent style
with an exact locally supplied parent. See
`（external validation archive）`. The actual IEEE
bibliography retained `Nov. 2022–Feb. 2023`; this is independent CSL
processor output, not an interval synthesized by litshop.

### V11 BibLaTeX date qualifiers

Native single-date EDTF approximation (for example `2022~`) now maps to
CSL date-parts with `circa:true` and exports the exact BibLaTeX qualifier.
Uncertainty (`2022?`, `2022%`), open intervals (`2022/..`) and unspecified
digits (`19XX`) retain their exact source/native value and export through
CSL JSON's literal date and exact BibLaTeX syntax; neither citation engine
silently turns them into a definite year. They require explicit correction
before rendering. Qualifiers do not generate a misleading parallel legacy
BibTeX year field. Approximate structured CSL intervals with ambiguous
endpoint semantics are refused for BibLaTeX export; CSL JSON remains an
exact transfer format. This is deliberately a bounded subset, not full
EDTF validation or rendering.

### V12 local document service engine selection

The read-only authenticated loopback connector accepts an operator-selected
backend on startup. Native Rust remains the default. For actual local
interval rendering, an explicitly installed trusted Pandoc may be chosen:

    litshop --library /path/to/library citation-connector --port 17654 --pandoc /absolute/path/to/pandoc

Keep the normal LIT_CITATION_TOKEN and certificate startup rules. The same
/v1/render document API serves Word, Writer and the Docs bridge. The
authenticated /v1/status returns a capability summary (selected engine,
date intervals, note styles, separate locale files) without exposing the
executable path. Requests containing backend, engine or executable selection
fields are rejected rather than changing trusted server configuration.
No remote document/API client chooses an executable. No implicit switch
or fallback occurs. Empty-document refresh is valid in the optional backend
and requires no processor invocation, allowing the last citation to be
unlinked and managed bibliography cleared.

The executable path is validated locally at startup (absolute existing
file, canonicalized); runtime compatibility remains checked when rendering.
The optional engine's in-text, locator and locale limitations still apply.

### V13 type-aware migration projection

CSL projection now distinguishes imported legal bills/cases/legislation,
broadcasts, graphics, forum posts, standards, hearings, and other supported
CSL kinds rather than collapsing them to documents. Source-declared
base-field aliases supply number, authority, genre, medium, publisher,
place, pages and related metadata. Type-specific conference/event, legal
history, patent priority/filing, series, dimensions, version and archive
fields are projected where CSL has a corresponding field. Exact source
metadata remains in the native unit. Native edits and clears win over the
original source date/publication alias.

Creator projections preserve corresponding CSL roles (collection-editor,
reviewed-author, director, host, guest, producer, performer, etc.). Where
CSL represents a type's primary creator using its generic author variable
(e.g. interviewer counterpart interviewee, artist, inventor, programmer,
cartographer, presenter), that author-role projection does not erase the
original distinct Zotero role. Unsupported roles remain in native migration
metadata, not falsely relabeled. Zotero's normalized ISO prefix supplies
known year/month/day precision, but ambiguous textual dates remain literal
and are never silently converted to a definite year. Explicit CSL source
literal dates also survive JSON interchange even when the selected processor
cannot render them; rendering returns a controlled error rather than
inventing certainty.

### V16 authoritative editable bibliographic fields

`BibliographicField` provides the bounded, typed editor fields Volume, Issue,
Page, Edition, Publisher, PublisherPlace, ISBN, ISSN, Language, PMID, arXiv,
ShortTitle, JournalAbbreviation and CitationKey. Read the effective current
projection using `bibliographic_field_value` or the single-projection batch
`bibliographic_field_values`. Use `apply_bibliographic_field_overrides` on the
current native metadata with a map of changed fields only. An omitted field is
unchanged; `None` or blank is an explicit clear. The complete map is validated
before any mutation, with the same canonical ISBN/PMID/arXiv and citation-key
validation as the native citation paths.

Native canonical fields are written/removed, and an allowlisted private native
marker prevents stale original CSL/Zotero values or aliases from reappearing
after explicit clear. Original CSL JSON and unknown source metadata are not
rewritten; exact first prior canonical strings (including publisher-native
publication) are preserved in a bounded private history record. These control
and history records cannot enter native authority through external CSL import,
and are never emitted as bibliographic export fields. For book-like records
whose first-class publication is the publisher, there is one publication
value, rather than two disagreeing edits. Journal/container title remains
independent from publisher. For a record containing both an unrelated archive
and a native arXiv ID, the native arXiv ID remains visible without replacing
that unrelated archive (portable standard CSL supports just one archive pair).

Native citation rendering and CSL JSON/BibTeX/RIS export consume the same
current projection. Formats continue to have their own standard field
coverage; full `.lit` is the preserved lossless source/history representation.

### V18 exact calendar and source-date provenance

Native manually edited dates now use a complete, bounded calendar grammar:
valid year, month and calendar day (including leap-year validation), ordinary
slash calendar spelling, ordered closed intervals and single-date `~`
approximation. Unrecognized, malformed, uncertain or incomplete values remain
literal strings; no recognized year/month prefix silently substitutes for the
full date. A legacy Zotero normalized zero-date prefix is interpreted only
when the native date still equals the exact preserved source field or alias.
Later manual edits do not inherit that migration convention.

New imported structured date values carry a private native display-provenance
marker. For example a single approximate date displays `2024~`; a later
explicit native edit to `2024` removes the approximation rather than reviving
stale source CSL. A range marked circa visibly carries that qualifier. The
original source CSL remains intact in native metadata. Older existing units
without the marker retain their legacy equal-display compatibility behavior.
Unknown/nested opaque date data remains only in raw source provenance, not in
portable date fields or the native displayed date.

Both native and optional explicitly trusted local Pandoc processors validate
calendar component shape, complete raw date syntax, range order and conflicting
raw/typed source dates before rendering. Valid raw dates are normalized only in
the runtime copy before the upstream parser; malformed/unsupported values
remain in original native/CSL export and fail controlled where the engine
cannot faithfully render them. Native Hayagriva interval support remains
explicitly unavailable; the optional local Pandoc engine can render supported
closed ranges. CSL JSON and `.lit` retain exact source date structures. RIS
uses `PY` for an exact single calendar date and `DA` for a literal, interval
or qualified date; EndNote uses the complete `%D` value. BibTeX/BibLaTeX includes
complete date text and does not generate a misleading legacy `year` for a
range, qualifier or malformed literal. Portable formats that cannot encode full CSL qualifiers may carry a
whole-range circa qualifier as literal text; other structured metadata such
as season may be omitted. `.lit` and CSL JSON remain the lossless forms. Multi-line tagged/BibTeX text is whitespace-cleaned
as elsewhere in those formats.

### V86 web retrieval date interchange

RIS Y2 and BibLaTeX urldate now transfer the CSL accessed date separately
from the publication date. Exact calendar precision, leap days and approximate
or literal dates use the same validation as issued dates; a retrieval date
alone never becomes the publication year. RIS trailing legacy calendar
separators are normalized only for a valid single calendar endpoint.
Qualified/literal values may remain text in portable formats rather than
claiming false precision. No URL is fetched by this transfer. CSL JSON and
.lit remain the richer exact interchange; EndNote and CSV formats are unchanged.
