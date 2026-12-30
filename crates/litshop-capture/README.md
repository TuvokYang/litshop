# Native capture, identifiers, feeds and translator compatibility boundary

`litshop-capture` converts user-selected metadata and offline resources into native self-contained literature units. No Zotero code, official account, global object pool, or hidden network calls. Capture HTML is parsed and stripped of active elements at the independent Rust boundary; only explicitly supplied bounded resources and a safe local snapshot are stored.

- Browser integration: [installable Chrome/Edge/Firefox connector](../../integrations/browser/README.md). Explicit current-tab save, bounded same-origin assets, native loopback token/host/origin checks.
- Import formats: CSL JSON, RIS, BibTeX/BibLaTeX with the maintained `biblatex` parser, and explicit native metadata-only unit creation. All metadata records are parsed before the target write sequence.
- Identifier resolution: user-initiated DOI (Crossref, DataCite fallback on Crossref 404), ISBN (Open Library, validated ISBN-10/13 check digits), PMID (NCBI PubMed with DOI/PMCID/journal metadata), arXiv (Atom API exact identifier match, PDF URL recorded as a proposal only). These are metadata lookups, not automatic full-text downloads. Public registry availability and metadata completeness vary; the program never manufactures missing fields.
- Metadata lookup, feed refresh and public search share the device-local **Literature** proxy route. Fresh/default Direct does not inherit ambient proxy variables; configure an explicit route or System via the network manager API when required. Public PDF acquisition uses the independently reviewed Download route. This does not configure the owner's normal browser during CNKI/IEEE manual handoff.

## Persisted RSS/Atom workflow

Subscriptions and per-entry read state are **device-local, per library**, below `device/feed-subscriptions/`. Feed URLs, conditional HTTP validators, last error and refresh history can be sensitive; they are not WebDAV-synced or included in a `.lit` unit. Imported feed articles become ordinary native literature units, and only those can sync/share as usual. Explicitly subscribing does not fetch. Disabled feeds cannot be refreshed. No background fetch is performed by this crate. Each explicit refresh uses HTTP ETag/Last-Modified, a 30-second timeout and bounded content. Cross-origin redirects are rejected (same host HTTPS upgrade allowed); configure a moved feed explicitly. Existing read/unread history and imported mappings are retained across updates and HTTP failures.

Feed-state generations are versioned, checksummed, atomically published under the library writer lock, retaining at least four valid generations; damaged generations remain for diagnosis. A corrupt latest generation recovers from the last verified state rather than deleting subscriptions. `feed_diagnostics` reports recovery details. An entry is imported idempotently using stable feed-entry/article hashes in native metadata; after a crash between native commit and state update a retry reuses the committed unit. If a linked imported native unit was deleted, the importer refuses to silently recreate it.

```powershell
litshop --library C:\ResearchLibrary feed-subscribe https://example.org/rss --title "Research feed"
litshop --library C:\ResearchLibrary feed-list
litshop --library C:\ResearchLibrary feed-refresh SUBSCRIPTION_ID
litshop --library C:\ResearchLibrary feed-entries SUBSCRIPTION_ID --unread-only
litshop --library C:\ResearchLibrary feed-mark SUBSCRIPTION_ID ENTRY_ID
litshop --library C:\ResearchLibrary feed-mark SUBSCRIPTION_ID ENTRY_ID --unread
litshop --library C:\ResearchLibrary feed-import SUBSCRIPTION_ID ENTRY_ID
litshop --library C:\ResearchLibrary feed-enable SUBSCRIPTION_ID --disabled
```

RSS summaries/links are untrusted content. User explicitly chooses which entry to import. A feed preview is an explicit lookup only and does not create a persistent subscription.

## Offline translator bridge

`TranslatorInput` and `TranslatorResult` are a versioned, bounded native contract aligned with the independent plugin host's offline `detectImport/doImport` and `detectWeb/doWeb` subset. The input supplies text or a user-approved offline document selector projection. The host may not fetch unknown network resources, access the library directly, or run untrusted code without an effective OS isolation policy. The native capture side **never executes scripts**. `Zotero.Item.complete()` in the host produces only structured drafts (fields, creators, tags, notes, attachments and relation proposals).

A caller must invoke `TranslatorInput::validate()` and route the supplied source through `litshop_plugin_host::preview_translator`; deserialize the result into `TranslatorResult`, then call `validate_translator_result(result, approved_resources)` to show a reviewable plan. Local attachment resources are mapped by explicit caller-approved resource IDs to regular files or dedicated HTML snapshot directories, never arbitrary paths emitted by a script. HTTP(S) URL proposals remain unresolved metadata; no attachment download occurs. `apply_translator_result(library, result, resource_map, approved)` requires an explicit positive confirmation. The native layer rejects unknown resource IDs, credential-like/reserved fields, unsafe paths and URI proposals, verifies source hashes, stages all rich drafts before publication, and records local resource-to-native-attachment mappings.

`tests/fixtures/translator_probe.js` + `translator_input.json` provide a real offline translator probe input; `translator_result.json` documents the expected result schema. The fixture is original independent code, not a copied Zotero translator. Arbitrary third-party translator compatibility is not claimed: unsupported selectors, XPCOM/browser DOM behavior, nested/remote translators and network I/O are deliberately unavailable until a supported controlled API exists.

## Verification

`cargo test -p litshop-capture` exercises native local HTTP capture, HTML/resource path checks, RIS/CSL/BibTeX/Atom conversion, Crossref/DataCite normalization and identifiers, persisted conditional feed refresh/error/read/import/recovery, and translator preview/approval/local resource validation. Public metadata live lookup and installed browser UX are not substitutes for the deterministic fixtures; no user account or external documents are used in these tests.

## V2 HTML and identifier boundary

```powershell
litshop --library C:\ResearchLibrary capture-html article.html --url https://example.org/article
litshop translator-input-html article.html --url https://example.org/article --selector "meta[name='citation_title']" --selector "article a[href]"
```

The inert Rust HTML parser extracts Highwire, JSON-LD, Dublin Core, PRISM and Open Graph bibliographic metadata with defined precedence; explicit nonempty values win. It builds bounded actual CSS selector projections, retaining raw attributes separately from resolved HTTP(S) links. The translator contract is still offline: no automatic fetch or browser DOM script execution. Canonical DOI, check-digit-validated ISBN-13 (including ISBN-10 conversion), PMID and arXiv identifiers are separated from original source values and invalid-value diagnostics, including in CSL imports. Unknown bibliographic fields remain available as metadata. Tests in `tests/html_capture.rs` exercise real representative HTML fixtures, resource anchors and self-contained native capture; no external live page was downloaded.

## V4 bibliography and scholarly translator improvements

EndNote tagged interchange (.enw, .refer, .endnote) and bounded EndNote XML (.xml) are accepted by the existing import command; XML DTD is rejected and no linked paths are followed. Explicit bibliographic fields including structured editor/translator roles are retained alongside source field data. RIS and BibTeX import include additional editor, translator, publisher-place, language, serial fields. Use native .lit for lossless whole-unit transfer.

A bounded scoped CSS selector path (e.g. `--selector ".arxiv-result => p.title"`) maps the descendant selector separately inside each parent result. Unauthorized selector queries fail; no arbitrary live DOM is implied. Detection-only preview does not invoke the translation action; third-party code still requires effective OS isolation. [Actual scholarly translator source audit](TRANSLATOR_AUDIT.md) records retrieved official-source hashes, current API compatibility and explicit unsupported HTTP/XML/XPath/nested translator behavior.

## V5 reference-manager data fidelity

Bibliography import keeps child notes as actual native note content (RIS N1, EndNote notes, BibTeX note/annotation, CSL JSON note). Rich records are staged and verified before native unit publication; metadata-only imports retain the single-commit fast path. Source HTML note text is inert, not executed.

Independent data readers also accept MODS XML (.mods/.xml), a bounded Zotero RDF export subset (.rdf/.xml), and Citavi exchange XML (.ctv6/.xml). MODS projects standard bibliographic fields and roles while retaining unknown inert source field data. RDF imports linked child notes and selected-group native unit/note relation side-maps with opaque source identifiers, without following attachments. Citavi imports reference metadata, authors, linked and standalone knowledge notes; unresolved file locations are diagnosed, not downloaded. Unsupported richer semantic fields and annotations requiring absent attachments are not invented. For whole-unit transfer use the native .lit format. Source fixture provenance and explicit verification commands are documented in [genuine fixture audit](../lit-import/GENUINE_FIXTURES.md).

## V6 tagged interchange and offline response snapshots

The independent EndNote/Refer tagged importer now preserves literal/corporate authors with `%Q`, creator order, blank-delimited records without a type tag, date qualifiers, extra/series/rights/archive fields, child notes, and distinguishes DOI from a genre/type `%R` using identifier validation. RIS uses the conventional trailing comma for explicit literal authors; tagged and BibTeX exports retain corporate grouping.

`TranslatorInput.responses` is an optional map of caller-approved **offline** response snapshots keyed by exact canonical HTTPS URL, with status, content type, text body and optional bounded CSS document projection. It is not permission to fetch arbitrary URLs. Credential-bearing/non-HTTPS/fragment keys, oversized responses, and invalid document projections are rejected. The worker's support for these snapshots remains governed by the independently enforced plugin-host capability/sandbox boundary; no live network fallback is allowed.

For the independent authored native CLI snapshot fixture, run `python3 crates/litshop-capture/tests/test_translator_snapshots.py /path/to/litshop`. In an environment where strict sandbox launch is unavailable, `--trusted-original-fixture` is solely for this repository's original known test code, never downloaded third-party scripts. The fixture exercises exact authorized response snapshots and missing-URL rejection, not HTTP access.

The V6 actual native CLI probe passed: exact authorized JSON/text/document responses produced a reviewed native draft, explicit apply stored title/creator/DOI/note, the PDF URL remained an unresolved proposal without a download, and an unsupplied URL failed. Execution was restricted to the independent original fixture, not a third-party translator. V2 native CLI roundtrip also passed genuine RIS, MODS, RDF and Citavi source exports and verified explicit note privacy/roundtrip for all four formats. Literal corporate creators and mixed author order survived CSL JSON, RIS, BibTeX and EndNote native export/reimport, including native child note content.

### V10 credential URL boundary and richer typed import

Translator URL fields, resolved projection links, attachment proposals and
relation URLs reject userinfo and common decoded credential-bearing query
or fragment parameter names (tokens, session/auth, API keys, signatures,
cloud signed URL parameters). Offline response keys additionally require an
exact canonical HTTPS URL, no fragment, and no generic `key` query field.
Ordinary reference anchors are allowed. This is a known-name URL guard,
not a claim that explicitly supplied raw page attributes, text, response
bodies or arbitrary unknown parameter names contain no credentials. Review
the preview before applying, and never provide secret-bearing snapshots.

The portable-fields fixture covers RIS type preservation (including patent
and dataset), numeric page range tags, journal abbreviation, edition, series,
genre, a three-part surname/suffix/given name, BibLaTeX name particles,
and EndNote tagged literal editor names. The native creator display includes
known particles and suffixes; CSL export recognizes the older display
representation for already imported units without treating it as a user edit.

### V14 exact public identifier lookup and offline provider responses

The identifier field accepts official DOI, PubMed and arXiv links, explicit
DOI/ISBN/PMID/arXiv prefixes and unambiguous bare identifiers. An ambiguous
long decimal value requires an explicit prefix. Lookup still creates a
reviewable metadata preview before the desktop user confirms native import.

Explicit public lookup uses a fixed HTTPS provider endpoint and permits only
bounded same-host HTTPS redirects. No full text, arbitrary URLs, attachment
downloads, account tokens, notes or local documents are sent. Crossref's
404-only DataCite fallback is retained; both registries must return the exact
requested normalized DOI. Open Library edition identifiers, when supplied,
must include the requested ISBN. An exact arXiv requested version must match;
an unversioned request records the actual returned version and a separate
work-base identifier, not a guessed latest version. Proposed PDF links are
not downloaded. Standard CSL archive fields carry that version through
CSL JSON export/reimport.

PubMed lookup now uses the official EFetch article XML rather than a short
ESummary name string. Structured personal/collective names, suffixes, initials,
ORCID/affiliations, abstract labels, journal/date/page information, DOI/PMCID,
keywords/MeSH, grants and article identifiers are retained. Date components
have calendar validation; unstructured MedlineDate stays literal. Conflicting
DOI candidates are preserved with diagnostics and no canonical DOI assigned.
Only the requested journal article identity is accepted; book records are
explicitly unsupported. The NLM external DOCTYPE declaration is recognized
and removed as inert syntax; internal subsets and all unresolved entity
references are denied, with no DTD/schema/network load. Other bibliography
XML import continues to deny DTD entirely.

DataCite preserves structured creators/contributors, explicit issued dates,
publication year fallback (ambiguous multiple dates retain a diagnostic),
version, subjects and a uniquely identified related publication container.
Crossref retains all verified ISBN variants and separate original registry
metadata while projecting safe CSL fields; Open Library preserves edition
identifiers and publication-place/page information. Projected active URLs
redact known credential query names. Original provider metadata retained in
native extra fields is not a guarantee that arbitrary explicitly supplied
response bodies contain no private information; review before sharing
an entire .lit unit.

For deterministic offline interoperability, the public parser
`parse_identifier_response(identifier, provider, raw)` consumes explicitly
supplied provider responses using the same normalization/identity validation
as the live lookup, and includes a response SHA-256. Use the native CLI
paired options `resolve-identifier doi 10.1234/example --provider crossref --response local.json`
(or corresponding PubMed/arXiv XML, Open Library or DataCite JSON). It never
contacts a provider in this branch. Fixtures are independently authored
synthetic examples (not live registry records); test entrypoints:

    cargo test -p litshop-capture --test identifier_lookup
    python crates/litshop-capture/tests/test_native_identifier_cli.py /path/to/litshop

Provider contracts consulted:
[Crossref REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/),
[DataCite metadata schema](https://schema.datacite.org/),
[DataCite formatted citation metadata mapping](https://support.datacite.org/docs/formatted-citations-and-datacite-metadata),
[NCBI PubMed E-utilities XML](https://ncbiinsights.ncbi.nlm.nih.gov/2022/11/22/updated-pubmed-eutilities-live/),
[NLM PubMed Article schema](https://dtd.nlm.nih.gov/ncbi/pubmed/doc/out/250101/el-PubmedArticle.html).

### V15 verified native certificate trust

Capture metadata and RSS/Atom HTTP clients explicitly use Rustls and the native
platform certificate store. On Windows/macOS this allows certificates trusted
by the operating system; on Linux it uses the normal system CA bundle and the
standard platform CA-file/directory configuration. Certificate-chain, validity,
and hostname verification remain enabled, including when the Cargo workspace
also activates bundled web PKI roots. Public identifier lookups are HTTPS-only
and retain a fixed same-origin redirect boundary; they do not accept an
unverified certificate or fall back to HTTP. Offline provider-response imports
are unaffected and do not make a network request.

Opt-in actual CLI checks (Linux with Python/OpenSSL for the isolated synthetic
TLS fixture; public probes may fail because of registry or network availability):

    python crates/litshop-capture/tests/test_native_tls_trust_cli.py /path/to/litshop
    python crates/litshop-capture/tests/test_live_public_identifier_cli.py /path/to/litshop

The first check generates temporary test certificates and configures only each
child process's CA bundle: a trusted localhost chain must work, an unrelated
issuer and a trusted certificate for the wrong host must fail before any HTTP
request. It does not modify global trust or use an insecure TLS override.

The opt-in Rust integration tests also exercise the native public lookup API
and explicitly supplied genuine provider responses, creating only temporary
native libraries:

    cargo test -p litshop-capture --test identifier_live actual_public_registry_native_api -- --ignored --nocapture --test-threads=1
    LIT_PUBLIC_RESPONSE_DIR=/path/to/responses cargo test -p litshop-capture --test identifier_live actual_public_registry_responses_native_api -- --ignored --nocapture --test-threads=1

The first command contacts only the five independently selected public metadata
IDs encoded in the test. The second uses local files only. Normal test runs do
not execute either opt-in probe.

### V17 native scholarly date and stylesheet resource boundary

Both captured browser metadata and native inert HTML metadata use one strict
calendar projection. Browser metadata-only capture provides the complete raw
date instead of duplicating a permissive JavaScript parser. Valid year/month/
day, explicit slash calendar dates, closed intervals, complete calendar-day
clock syntax and single-date approximation map to native/CSL precision. Other
values remain literal. No invalid suffix is silently truncated into a year.
Explicit caller-provided structured CSL `issued` retains priority.

Snapshot CSS is tokenized with the already-pinned `cssparser` dependency.
Resource references are accepted only when their decoded relative paths resolve
to an exact declared portable resource in the snapshot, including nested
relative CSS imports. External/undeclared paths, credentials in resource URLs,
unsupported encodings, malformed tokens and over-budget stylesheets are
omitted rather than persisted as active references. Unknown text within a page
or stylesheet is not claimed secret-free. The source snapshot is inert under
a restrictive CSP, and the native semantic viewer never executes stylesheets.
See [browser integration](../../integrations/browser/README.md) for the actual
isolated browser test and precise installed-toolbar limitation.

### V18 exact imported date provenance

Structured CSL source dates retain exact raw JSON and a private, computed
native display marker. Single-date approximation displays `~`, and a
whole-range circa qualifier is displayed explicitly. Malformed date parts are
never reduced to an apparently exact year; unknown embedded objects remain
raw source evidence instead of visible bibliographic dates. An injected
source field with the native marker's reserved name cannot acquire native edit
authority. Tagged and BibTeX date-only imports normalize valid complete
calendar dates and preserve unsupported literals. RIS import distinguishes
complete `DA` values from the historical trailing separator in exact `PY/Y1`
calendar fields, rather than replacing every slash and corrupting intervals.
