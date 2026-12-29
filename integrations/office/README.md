# Document citation adapters / 文档引用适配器

**Current external-engine status:** Native Rust CSL is the supported in-app
citation service. The old external Pandoc backend and legacy `--pandoc` flags
fail closed until MXC sandbox containment is implemented. Historical
Pandoc/LibreOffice fixture results below are records of earlier development,
not current external-render availability or instructions to bypass containment.


The native `litshop-citations` service renders all ordered citation clusters and bibliography in a single Hayagriva CSL driver request, using a built-in independent style or supplied independent/dependent CSL XML with exact local parent, locale and locators. The returned `CitationOutput` JSON contains API version, document ID/revision, ordered citation markers and formatted plain/HTML citations. This directory supplies independent file adapters, not Zotero Office binary add-ins.

## Word / LibreOffice, local files

The Python 3 adapter requires no external Python dependency and works on Windows/Linux. It creates a **new** `.docx` or `.odt` copy; it never overwrites the original. In Word, add Developer → Plain Text/Rich Text Content Control and set the tag to `lit:cite:c1` (a cluster's ID) or `lit:bibliography`; leave some placeholder text. In LibreOffice, insert a native bookmark named `lit:cite:c1` or `lit:bibliography` at a collapsed cursor or around text in a single paragraph. An exact unique point bookmark directly inside a paragraph or heading is promoted to a persistent paired range on first application, without changing neighboring text. Nested or ambiguous point bookmarks are rejected. Existing tagged controls/bookmarks survive and can be refreshed again. If your document lacks controls, insert `{{lit:cite:c1}}` and `{{lit:bibliography}}` text markers as a one-time fallback; the adapter can recognize text markers split across Word runs.

Render the current citation request through the Rust program (`litshop_citations::render`) and save result JSON as `citations.json`. Then run:

```powershell
python integrations/office/apply_citations.py input.docx output.docx citations.json --document-id my-doc --revision 3
python integrations/office/apply_citations.py input.odt output.odt citations.json --document-id my-doc --revision 3
```

The adapter checks the result document ID/revision when supplied and updates only matching managed controls, including referenced DOCX footnote/endnote parts and ODT note bodies (see V16 below). It preserves unrelated ZIP entries and respects existing first-run styling, with the safe inline CSL markup described below. Cross-paragraph bookmark ranges, header/footer controls, arbitrary Office citation fields, macros, and Word desktop live add-in validation are not claimed. Editing any signed Office archive invalidates its previous document signature, so always keep the original backup.

### Actual same-format Writer reopen and style refresh

`python integrations/office/test_native_office_reauthor.py /path/to/litshop --soffice /path/to/soffice`
creates a temporary library with two references, renders native APA and IEEE
citation results, and runs real headless Writer save/reopen/refresh for both
ODT and DOCX. The ODT workflow begins with actual Writer's saved collapsed
point bookmarks (no placeholder text); their first update creates paired
native ranges, and the subsequent style update uses those retained ranges.
Strict anchor matching checks both citation and bibliography. The test
verifies both native outputs, surrounding text and all earlier archive
hashes. No Microsoft Word desktop or live Writer Python/UNO macro UI claim
is made by this file-based test.

## Google Docs

`litshop_citations::google_docs_batch(output, Some(provider_revision_id))` creates an offline Google Docs `documents.batchUpdate` `replaceAllText` request for the one-time markers. For repeatable refresh, establish named ranges `lit:cite:c1`, etc. and `lit:bibliography`; read their current unique IDs and provider revision through your own authorized `documents.get` client. `google_docs_named_range_batch(output, &ids, revision_id)` creates validated `replaceNamedRangeContent` requests with required revision control, failing if an ID is missing. The Rust engine does not transmit references to Google or manage a Google account. Submit the output only through a user-authorized Docs API client. See [Docs API Named Range requests](https://developers.google.com/workspace/docs/api/reference/rest/v1/documents/request#ReplaceNamedRangeContentRequest).

## Tests

```
python -m unittest discover -s integrations/office -p 'test_*.py' -v
cargo test -p litshop-citations
```

Fixture tests update actual ZIP-based DOCX/ODT XML artifacts, check repeatable controls, source unchanged, stale result rejection, and unrelated archive content. Google Docs request generation is tested offline, not on a live user account. Desktop Word and live LibreOffice UNO integration have not been manually verified here; the V2 headless offline document test below verifies actual LibreOffice package opening/export.

## Live document integrations

In addition to offline file patching, V1 contains concrete live adapter entrypoints: [Word Office.js task pane](word/README.md), [LibreOffice Python UNO macro](libreoffice/README.md), and [Google Docs authorized API client](google-docs/README.md). They call the same read-only `citation-connector` localhost service and maintain stable document references for insert/refresh/unlink. The Word and Google adapters have mocked lifecycle fixture tests; the LibreOffice macro has command-state tests. Actual Windows Word/LibreOffice and user-authorized remote Google Docs smoke tests still require the corresponding environments; no published third-party add-in is claimed.

## V2 real LibreOffice compatibility smoke test

`python integrations/office/test_headless_libreoffice.py` opens and exports both actual DOCX and ODT packages through LibreOffice headless after applying citation and bibliography controls with the production offline adapter. This passed on Linux: both document formats opened and exported with exact expected text, preserved unrelated content, and original bytes unchanged. It is not a test of live UNO macro registration, Word Office.js desktop UX or a live Google Docs account.

## V4 real native CLI and Writer integration results

The exact native CLI export/reimport test `python3 integrations/office/test_native_bibliography_roundtrip.py /path/to/litshop` passed on Linux for CSL JSON, RIS, BibTeX and EndNote tagged. The real CLI CSL output opened/exported correctly in actual LibreOffice for both DOCX and ODT, including page locator, bibliography and unchanged unrelated content. The full Writer UNO + native citation connector test also passed through a separately isolated pyuno client: bookmark insertion, style update retaining the locator, bibliography, save/reopen, persisted state and native refresh. See [LibreOffice](libreoffice/README.md) for reproducible commands and precise runtime setup. Microsoft Word desktop/Office.js and Google Docs live-account validation remain outstanding.

## V6 rich native CSL Office output

The offline Word/ODT adapter supports the native citation service's exact safe inline markup vocabulary (italic/bold/underline, small caps and superscript/subscript). It validates that the markup text equals the native plain text exactly and rejects unsupported markup, attributes, scripts and mismatched text before output publication. Word rich tagged controls use native run properties, preserving unrelated run properties; Word plain-text controls and one-time simple markers remain plain. Simple ODT bookmark ranges use native automatic text styles and explicit whitespace/line breaks. Unsupported protected/nested rich controls fail rather than being guessed. Refreshing rich content to plain content clears stale generated formatting. No external links, macros or HTML execution are involved.

Actual native CLI bibliography round-trip plus actual LibreOffice DOCX and ODT conversion **passed**, and the actual generated PDFs retain APA journal italics as italic font spans inspected with PyMuPDF, not only XML formatting claims. Reproduce with `python3 integrations/office/test_native_bibliography_roundtrip.py /path/to/litshop`; PyMuPDF optionally adds the actual PDF font check. The adapter unit suite covers rich-to-plain repeat refresh, malformed/unsafe markup rejection, and unchanged source/archive data. This scope is simple rich managed controls/bookmarks, not complete Word desktop GUI/OOXML fields/footnotes or live Google Docs.

### Local citation backend for document adapters

The authenticated connector uses native Rust CSL. External execution is
unavailable: the legacy `--pandoc` flag is refused until MXC containment.
Omit the flag to use the native renderer.
The document request format and insert/refresh/unlink protocol remain the
same. A document cannot select an executable or backend. The authenticated
status response identifies engine and available capability flags without
revealing the configured path. No binary is auto-downloaded, no provider
account is needed, and the optional adapter's in-text/numeric-English-page
locator limitations remain explicit. This is independent local citeproc
service functionality, not a claim of Windows Word trust/registration or
Google Docs account verification.

### V16 persistent footnote and endnote citation anchors

DOCX note parts are resolved through the main document's exact internal OOXML
footnotes/endnotes relationships and referenced `w:id` values. A source note
ID is never guessed from a CSL `note_number` or a file name. Only explicitly
tagged controls or simple text markers inside referenced content notes are
changed; standard separators, unreferenced notes and unrelated package parts
remain untouched. Invalid/duplicate note IDs, missing or ambiguous note
relationships, external targets, traversal, and protected/nested managed
controls fail closed. ODT supports the same managed bookmark ranges within
`text:note-body`, including footnotes and endnotes.

Use `--require-all` for whole-document refresh: every output citation cluster
and nonempty bibliography must have exactly one anchor; a cluster carrying CSL
`note_number` must have an anchor in a referenced document note. Document
ID/revision checks still apply. One-time markers can span adjacent ordinary
text runs, never cross a note, field, link, or managed control boundary.

The opt-in test below builds independent DOCX/ODT fixtures with actual local
Pandoc, instruments native controls/bookmarks in one footnote and one endnote,
uses native Chicago fullnote CSL (first/shortened subsequent citation and
updated page locators), and checks real LibreOffice headless PDF rendering,
italic bibliographic titles, save/reopen, and post-save managed-anchor refresh.
The generated input and unrelated package entries are verified unchanged.
Actual Writer behavior is measured rather than assuming the same behavior in
Microsoft Word or Google Docs. PyMuPDF reads actual PDF text/font spans.

```powershell
python integrations/office/test_native_note_citations.py /path/to/litshop --pandoc /path/to/pandoc --soffice /path/to/soffice
python -m unittest discover -s integrations/office -p 'test_apply_citations.py' -v
```

### V18 actual reviewed native date and document regression

`python integrations/office/test_native_manual_dates.py /path/to/litshop --pandoc /absolute/path/to/pandoc --soffice /path/to/soffice`

This opt-in synthetic test uses real native `metadata-preview` and confirmed
`metadata-apply` edits, checks exact CSL and portable bibliography re-imports,
controlled native/Pandoc rejection of malformed dates, independent `.lit`
recovery and actual local Pandoc range rendering in managed DOCX/ODT controls.
Real LibreOffice headless opens the packages and renders PDFs; PyMuPDF verifies
the complete citation range, page locator, italic bibliography and unchanged
unrelated text. It uses no real Word/Docs user account or live add-in.

## Reviewed migration of an existing Zotero-cited Word document

A separate local migration utility reads ordinary same-paragraph DOCX Word
complex fields (`ADDIN ZOTERO_ITEM CSL_CITATION` and standard
`ADDIN ZOTERO_BIBL`), including referenced footnote and endnote parts. Close
Zotero/Writer and migrate the original library using `import-zotero` first.
The native resolver uses the same original SQLite source pathname namespace,
verified private SQLite/WAL snapshot, exact modern personal/local/group URI
identity and exact native migrated unit provenance. Numeric legacy IDs,
embedded `itemData`, DOI/title matches and cloud resolution are never used.
Both the original source database and the original manuscript stay unchanged.

```sh
python integrations/office/migrate_zotero_docx.py preview thesis.docx review.json \
  --cli /absolute/path/to/litshop --library /path/to/lit-library \
  --zotero-source /path/to/original/zotero.sqlite --style apa
# Read review.json: inspect every resolved native title/UUID, locator, note
# order, explicit style, and unresolved issue. Keep this local private file.
python integrations/office/migrate_zotero_docx.py convert thesis.docx review.json \
  --cli /absolute/path/to/litshop --library /path/to/lit-library \
  --zotero-source /path/to/original/zotero.sqlite --style apa \
  --output thesis-lit.docx --confirm-sha256 <review hash printed by preview>
```

An unresolved/mismatched/ambiguous URI, changed source snapshot, changed native
unit revision, changed review/source hash, unsafe XML/relationship/field,
unsupported custom/uncited bibliography or unsupported per-reference
prefix/suffix/suppress-author/author-only/unsorted setting fails closed. The
field format does not yet represent these semantics exactly; it will not
silently approximate them. Multi-paragraph bibliography fields, nested fields,
headers/footers, signed/macro-enabled documents and mixed existing Lit fields
are outside this bounded conversion. The user explicitly selects the style; no
old external CSL style is fetched. Existing unlinked ordinary Word fields and
other archive parts are retained. Native rich controls give repeatable refresh
with `apply_citations.py --require-all`; retain the reviewed `request` as the
portable native document citation mapping (edit it deliberately for revision,
style and locator changes before running `csl-render`). If the source had no
bibliography control, migration does not invent one. This adapter does not
write Word Office.js document settings, so its reviewed request sidecar is
required for offline refresh; automatic live Word add-in adoption is not
claimed. Output must be a new path on a filesystem supporting hard links for
exclusive complete-file publication. Use a local filesystem, never overwrite
the source file.

Self-authored fixture test `python integrations/office/test_migrate_zotero_docx.py`
checks complex split instructions and refusal boundaries with resolver/render
doubles. The opt-in real test `--cli /path/to/native --pandoc /path/to/pandoc
--soffice /path/to/soffice` exercises actual source import, native resolution,
CSL rendering, independent `.lit` PDF/annotation recovery and Writer document
rendering; no real user's document or Zotero runtime is involved.

Actual isolated Wave24 candidate validation (native CLI SHA-256
`5d5d55722828ad270e9ea6a9602e3a5950ec86e3afec48a457be58494f5269ce`): native
scope uniqueness test and Python refusal tests passed. The real self-authored
fixture imported two modern-schema references whose item keys were identical
across personal/group source libraries; exact UUID mapping, three citation
clusters across body/footnote/endnote, preview + rejected bad review hash +
confirmed conversion, actual Writer DOCX save/reopen and native CSL locator/style
refresh rendered via real Writer PDFs, and two independently restored `.lit`
units (including unchanged original PDF and separate annotation) passed. Original
DOCX, SQLite and PDF SHA-256 remained identical. The build was isolated from the
live application tree; the fixture tests prove the supported document subset,
not Word GUI add-in integration or arbitrary Zotero document layouts.
