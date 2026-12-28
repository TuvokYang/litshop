# Real scholarly web translator audit (Wave 4)

Four actual source files were fetched from the official [Zotero translators repository](https://github.com/zotero/translators) for static review; no third-party code was incorporated into the native kernel or retained in this distribution. arXiv.org, PubMed and eLife carry AGPL-3.0-or-later headers. Hashes below identify the exact fetched bytes (the upstream master branch is mutable). HighWire is inspected as legacy source only. This is a source capability audit, not a compatibility certification or security audit.

| Official source | SHA-256 | Actual API requirements and boundary |
|---|---|---|
| [arXiv.org.js](https://raw.githubusercontent.com/zotero/translators/master/arXiv.org.js) | `a11f30499deeac5342a9683225dbfd8fa2acc26ed8037f541861d6b189294191` | Search detection uses `doc.location.pathname`, nested `querySelectorAll`, `text(parent,selector)`, and `ZU.trimInternal`. V4 adds URL location and bounded scoped CSS projections. Full scrape requires requestText(arXiv API), DOMParser/XML, and optional nested search; not enabled. |
| [PubMed.js](https://raw.githubusercontent.com/zotero/translators/master/PubMed.js) | `d13c12a7b691fd96703f4025a6a1395de110d31edff1a5864c57b18319743997` | XPath on doc/rows and attributes, HTTP lookups, nested import translator. XPath/network/nested translator not enabled. Native explicit PMID lookup remains independent. |
| [eLife.js](https://raw.githubusercontent.com/zotero/translators/master/eLife.js) | `e4808cea74cf678e88334c961bb02baec8e352587a4a1e0597a1c00574ef64b1` | Article/search detection uses URL and ordinary CSS. Full scrape downloads RIS, calls nested import, proposes PDF. Native local RIS import is supported; no implicit network/nested translation. |
| [HighWire.js](https://raw.githubusercontent.com/zotero/translators/master/HighWire.js) | `f6aa37305f4fd31118b2ecd5d43a08b143c636de751936b7cbc461b311df5c9a` | Legacy XPathResult/doc.evaluate and HTTP/nested import are outside current compatibility boundary. |

The V4 worker supports actual detection-only mode without invoking the action, but **still requires the OS sandbox for third-party code**, because top-level script statements may execute. Linux bubblewrap preflight in this build environment returned `loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`. Therefore none of the four downloaded translators were executed, even detection-only. Never use the trusted-unsandboxed flag for these downloaded files. Independent authored fixtures are used to test real per-row CSS projection and controlled worker behavior.

Reproduce on an environment with working strict isolation (download and inspect source before running; third-party code is not supplied here):

```sh
litshop translator-input-html crates/litshop-capture/tests/fixtures/translator-audit/arxiv-search.html \
 --url 'https://arxiv.org/search/?query=evidence' \
 --selector '.doi > a' --selector '.arxiv-result => .list-title a' \
 --selector '.arxiv-result => p.title' --detect-only > arxiv-input.json
litshop translator-preview /path/to/approved/arXiv.org.js arxiv-input.json
litshop translator-input-html crates/litshop-capture/tests/fixtures/translator-audit/elife-search.html \
 --url 'https://elifesciences.org/search' \
 --selector 'li.listing-list__item h4.teaser__header_text a' --detect-only > elife-input.json
litshop translator-preview /path/to/approved/eLife.js elife-input.json
```

Expected detections for these two independent HTML fixtures: `multiple` with no draft items. This is a reproduction plan, not a passing actual-translator result in this environment. Full translation of these source files still needs explicit pre-authorized resource response mapping and compatible independent XML/nested translator APIs, not broad network/filesystem access.

## Wave 6 actual bundled translator source capability audit

The official Zotero 11 application created an isolated synthetic benchmark profile with its installed public translator collection. Source files were inspected read-only, no translator was incorporated into Lit or executed outside the required strict sandbox. Exact installed-source hashes:

| Translator (official public source repository) | SHA-256 | Observed compatibility boundary |
|---|---|---|
| [Refer/BibIX](https://github.com/zotero/translators/blob/master/ReferBibIX.js) | `8a69d0c8f0abce0237d3bd19e4b15ae84ef492c8d2369beb15754b85971f7962` | Offline import uses `Zotero.read`, `Utilities.trim/cleanAuthor`, `Item.complete` and debug. Export APIs are separate. Native independent tagged parser now understands corporate-author `%Q`, record separators, date qualifiers, notes, DOI-versus-genre `%R` and retained source fields. |
| [JETS](https://github.com/zotero/translators/blob/master/JETS.js) | `5a46f779649873f500575a129e980d123e5da74f0e1a9ec3ee7013db865fcc8f` | Scholarly listing detection, DOM CSS link projection, explicit item selection, author/title normalization and PDF attachment proposal; no network required for its listing scrape. Its PDF is a proposal, not authorization to fetch. |
| [Journal of Machine Learning Research](https://github.com/zotero/translators/blob/master/Journal%20of%20Machine%20Learning%20Research.js) | `05bdc3e19381381bb6574909d0fe8f40189c4be988136115055ff45af09c0dbe` | Highwire detection plus nested embedded-metadata translator and processDocuments; full behavior unavailable without those explicitly controlled compatibility APIs. |
| [DBLP Computer Science Bibliography](https://github.com/zotero/translators/blob/master/DBLP%20Computer%20Science%20Bibliography.js) | `e4f0b60eb32671167346dac5804fe8ea272a82631bd1c08f5c4b97e3d98af665` | Offline DOM BibTeX extraction plus nested import translator and processDocuments. Native independent BibTeX parser remains usable; full script semantics not claimed. |
| [RIS](https://github.com/zotero/translators/blob/master/RIS.js) | `433a040270926f585ad689528555915c55bf35ef7f3406e61d60da6656a646d5` | Large import/export translator with dynamic type/field validation, date conversion, extra/notes and utility APIs. Native RIS is implemented independently rather than copying it. |

These hashes identify genuine shipped translator versions, not a compatibility certification. The Linux strict third-party runtime still fails closed; actual third-party script execution is not claimed. No `--trusted` execution is used for these scripts. The typed offline response snapshot boundary admits only explicitly supplied exact canonical HTTPS URLs without embedded credentials or fragments, bounded status/body/media type and optional CSS projection. No network fallback is authorized.
