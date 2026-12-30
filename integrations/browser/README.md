# Browser connector / 浏览器采集扩展

Independent Chrome/Edge/Firefox WebExtension. It executes on the active tab only after a user presses **Save page**, captures title/URL, common scholarly citation meta tags and structured JSON-LD, selected text, and optional sanitized HTML + available same-origin image/stylesheet/font resources under the selected literature unit. The connector does not reuse Zotero connector code, does not require any external account, and never passes the local bearer token into page content. Browser script downloads are bounded; inaccessible cross-origin/protected resources are omitted and reported as partial resource warnings. It is not a universal page downloader and does not run paywall bypasses.

1. Start the program's native connector on `127.0.0.1:17653`, using a 32+ character randomly generated URL-safe token. Generate locally (`python -c "import secrets; print(secrets.token_urlsafe(32))"`), do not use a short password. Only one process may write a library; the GUI should route capture commands to its existing native core owner. The CLI connector independently opens the library per request and rejects an active writer.
2. Chrome: `chrome://extensions` → Developer mode → Load unpacked → select `integrations/browser`. Edge uses `edge://extensions` and the same manifest. Firefox: run `python build_extension.py` and temporarily load the Firefox build from `about:debugging#/runtime/this-firefox`; permanent Firefox installation normally requires Mozilla's extension signing process.
3. Enter connector port/token in popup, select whether to capture the offline snapshot, select any page text you want, press **Save page**. Keep the popup open during capture; if it closes or the response is lost, reopen and check the previous save before retrying. Remember the token only if explicitly desired; it can be forgotten locally. Only the localhost HTTP API is called; no server account or cloud connector.
4. A successful response gives the newly created native unit ID. The HTML, resources, annotations/selection are local; absolutely no shared global object pool.

The protocol is `POST /v1/capture`, `Authorization: Bearer <token>`, JSON `{api_version:1,title,url,html,selection,metadata,resources:[{path:"resources/a.png",mime:"image/png",data_base64:"..."}]}`. `GET /v1/status` checks authorization/version. The native server verifies Host/origin, token, MIME/path/size, strips executable HTML elements, rejects malformed data, stages the full unit and publishes it only after verification. Snapshot rendering remains untrusted and should use a safe local viewer; external resource URLs not captured are not fetched by the native connector.

`node --check popup.js` verifies JavaScript syntax. Rust connector tests run actual local HTTP requests, denied tokens/origins, and successful capture incl. self-contained resource verification. Real Chrome/Edge/Firefox UI installation and browser-platform combinations are not validated in the Linux fixture tests.

## Export from litshop (no Python or source checkout)

In the desktop Browser Connector settings choose **Chromium** (Chrome/Edge)
or **Firefox**, and select an existing parent folder outside the literature
library. The app writes the exact embedded extension source into a new
versioned `litshop-connector-<browser>-<version>` directory. A same-named
existing directory is never changed. Incomplete new exports are not silently
deleted; choose a different parent or remove the incomplete folder yourself.
The export contains no session token or library data. Copy the displayed
folder location, then use the browser's supported local installation steps:

- [Chrome local extension](https://developer.chrome.com/docs/extensions/get-started/tutorial/hello-world):
  enable Developer mode at `chrome://extensions`, use Load unpacked, and choose the exported directory.
- [Edge sideload](https://learn.microsoft.com/microsoft-edge/extensions/getting-started/extension-sideloading):
  enable Developer mode at `edge://extensions`, then Load unpacked.
- [Firefox temporary add-on](https://extensionworkshop.com/documentation/develop/temporary-installation-in-firefox/):
  at `about:debugging#/runtime/this-firefox`, choose Load Temporary Add-on
  and select the exported `manifest.json`. Temporary extensions are removed
  on restart; permanent end-user installation requires Mozilla signing.

These are unpacked local developer installations, not automatically installed
or store-signed extensions. No browser policy, profile or trust setting is
changed by litshop. On upgrades, review and load the newly exported version;
litshop does not silently replace files in a previously installed directory.

## V2 headless reproduction

`python integrations/browser/test_headless_capture.py --help` describes the independent end-to-end test. With Python Playwright, an actual Chromium binary, and the compiled Lit CLI, this test serves only a local synthetic scholarly page, runs the same popup capture function against an actual DOM, collects local assets and a selection, submits the native capture request and checks the persisted native unit. This does not replace manual extension toolbar/active-tab installation verification. The bundled browser executable and Playwright CDN download were initially unavailable (HTTP 403), but an independently extracted authenticated Debian snapshot headless Chromium package subsequently enabled the successful V4 test below.

## V4 real Chromium test result

The actual browser DOM collector and native Rust connector test **passed** with Chromium Headless Shell **156.0.8078.159**, using the default Playwright sandbox-enabled launch (no unsandboxed override). The browser loaded only the self-authored loopback HTML/CSS/PNG fixture; selected text, citation title, canonical DOI, image, stylesheet and HTML all persisted through the authenticated real Lit CLI connector. The first run exposed an unintended browser request for a rewritten snapshot image path, because a detached clone still belonged to the live page document. Capturing into an inert document fixed it. The actual test now asserts no live requests to rewritten `/resources/` paths, and the rerun passed with only the expected local fixture requests.

Reproduction with an installed Chromium or headless shell and Python Playwright:

```sh
python3 integrations/browser/test_headless_capture.py \
  /path/to/litshop --chromium /path/to/chromium-headless-shell
```

Linux test package provenance: authenticated Debian trixie-security snapshot dated 2026-12-21, `chromium-headless-shell` and `chromium-common` version `156.0.8078.159-1~deb13u1`; downloaded with APT and extracted to an isolated temporary directory using `dpkg-deb -x`. Existing system libraries satisfied the executable's link dependencies. No package was globally installed or distributed in Lit. This test exercises the production collector function in an actual Chromium DOM, not installation/toolbar/activeTab permissions or a live browser account; those platform-specific workflows remain separate manual validation.

## V5 actual toolbar/activeTab validation

For an ordinary Linux/Windows desktop with full Chromium (not headless shell):
```sh
python3 integrations/browser/test_installed_extension.py /path/to/litshop --chromium /path/to/full/chromium
```
The test starts a fresh **sandbox-enabled** full browser with this production unpacked extension and a self-authored loopback fixture. Invoke the actual toolbar Extensions menu and litshop Connector action, enter the displayed temporary port/token, and click Save page. Do not open popup.html as a web page: it is the actual extension action that supplies activeTab permission. The script never sends the capture POST itself; it verifies the result in the real native CLI and discards its profile/token. It times out/fails if no toolbar capture arrives.

In the V5 Linux environment, full official Chromium 156.0.8078.159 and Xvfb/xdotool were downloaded from authenticated Debian snapshot packages and isolated, with no missing shared libraries. Xvfb worked over a temporary authenticated TCP display. Full Chromium itself stopped **before extension loading** with `process_singleton_posix.cc:297: socket() failed: Operation not permitted` because AF_UNIX sockets are denied in this environment. Direct AF_UNIX creation was independently denied. No sandbox bypass, library interposition, external pages, existing Chrome profile, or user account was used; the above toolbar test was not executed successfully here. V4 actual sandbox-enabled headless browser DOM–native connector evidence remains valid, but does not prove toolbar/activeTab installation.

The V5 freshly built native CLI also passed the actual sandboxed Chromium headless DOM capture regression, with no unintended rewritten-resource requests. This is the current-source headless result; it does not change the full toolbar validation boundary above.

## V6 actual Firefox fallback attempt

An isolated official Debian Firefox ESR 153.9.0esr process launched with a fresh profile, default content sandbox, and authenticated temporary X display. Its actual browser window rendered the self-authored loopback fixture. Before loading the temporary extension, unexpected browser background startup traffic to an untrusted settings endpoint caused the environment's safety control to deny continuation. The test was stopped; no browser sandbox or safety restriction was bypassed. This is **not** an installed Firefox toolbar test pass. The genuine current-source headless Chromium collector result remains as documented above; normal desktop activeTab/toolbar installation is a separate validation item.

The actual V6 native V2 packed CLI also passed the established sandbox-enabled Chromium headless DOM collection and authenticated connector regression, with only the expected loopback HTML/CSS/PNG requests and no rewritten-resource requests. This does not claim the blocked full installed-toolbar workflow.

### Wave 8 current native binary regression

Actual sandbox-enabled Chromium headless shell executing the production DOM
collector on its own localhost synthetic article/resources passed authenticated
native CLI capture again (CLI SHA-256 35a8e1f5d7f2efe8718fd582f7784ed99d789a8851ebe36fbe2e5c0d0b847aed).
See （external validation archive） This proves the
collector plus native connector path, not installed browser toolbar/activeTab
or extension-store deployment. Previous full-browser process singleton/safety
limitations were not bypassed.


## V9 durable response-loss recovery and native bibliographic capture

The connector uses a random canonical v4 UUID assigned before the first POST.
The current popup persists only that UUID, the opaque authenticated local-library
scope, port and SHA-256 of the intended captured request (no page content or
URL). It sends the same UUID and expected library scope to the native connector.
The native unit is created under that UUID using the existing immutable staged
publication, writer lock, sync and index semantics. Existing native units
(including tombstones and malformed/colliding identities) cannot be overwritten
or resurrected. The exact admitted capture request digest is stored in the unit
metadata. A repeated exact request verifies the native unit and returns its
same UUID; a changed request under that UUID, wrong library scope, deleted
unit or conflicting identity is rejected.

Authenticated GET /v1/status advertises the opaque capture_scope and
idempotent_capture=true. GET /v1/capture-status/{operation_id} inspects finalized
native authority without writing and returns unknown, committed, deleted or
conflict. An unreadable authority is an error, not an unknown result authorizing
replay. POST /v1/capture accepts additive optional operation_id and
expected_capture_scope fields (old direct callers still work). Successful
current responses include the operation unit ID and scope. An older connector
that does not advertise safe recovery needs updating before use with this
popup. A connector mounted on a different local library/path cannot silently
replay a pending operation from the previous one.

If the browser popup closes after a submission, a connection fails or its
response is lost, reopen the popup and use Check previous save. If committed,
it displays the original unit ID without recollecting the currently active
page or submitting a duplicate. If unknown, the same exact request can be
retried. The still-open popup can retain its already collected request in
memory; reopening on the same unchanged page/selection/resources recollects
and checks the exact digest. If the page or resource data changed (including
dynamic content), replay is refused; explicitly forget the retry record to
start a separate new capture. Forgetting the retry record does not delete a
native unit. This is not an unattended browser background downloader.

The connector token is no longer persisted automatically. The user explicitly
chooses Remember token on this browser/device only after an authenticated
status response; Forget saved token removes stored credentials without altering
library units or recovery records. Existing older browser credentials are
removed from persistent storage unless remembered explicitly by the new UI.
Native requests deny redirects and validate bounded response content and
operation identity. The extension has the standard action shortcut suggestion
Alt+Shift+L; browser shortcut support/conflicts may vary, and the toolbar
action still grants the real activeTab permission.

The browser collector now preserves unambiguously structured personal names
(and explicit JSON-LD given/family) vs literal organizations, selects bounded
scholarly JSON-LD types/venue/date/identifier values, and does not override
native inferred item types with a generic webpage when no specific evidence
exists. It strips known credential-like page URL query parameters. The native
capture boundary also redacts known credential-bearing URL parameters, hidden
meta tokens and sensitive snapshot attributes; no external URLs are opened by
the native capture API. This is not a guarantee that arbitrary article text
or all user-authored page content is secret-free: review shared .lit files.

**Actual current native Linux CLI SHA-256
1ddf85a2c11dd8cc21c69440bdc5d1b310dd80311a4c53f6093f95da75cd698c** passed
the production popup command path with a browser tabs/activeTab/scripting/
storage **host double** and actual authenticated native HTTP requests: response
was deliberately lost after a real committed POST, the native connector was
actually restarted, the reopened popup recovered the original unit without a
second POST or recollection, a separate direct native POST replay returned the
same unit, changed payload/scope and tombstone replay were denied, and an
unknown operation on a changed active page was blocked until explicit discard.
Actual token opt-in/forget, authority verification and unchanged source unit
were checked. Reproduce with:

    node integrations/browser/test_popup_command_path.js /path/to/litshop

The same exact native CLI passed actual sandbox-enabled Chromium Headless Shell
DOM collection and native capture on its own loopback page, including structured
author/organization names, JSON-LD journal/type/date, source URL redaction, exact
selection, HTML image and stylesheet resources, no unwanted rewritten path
requests. This is separate actual runtime evidence, not installed extension
permissions. Fresh current environment AF_UNIX socket creation again failed
EPERM, and full headed Chromium executable is unavailable; prior Firefox
safety denial was not bypassed. Actual installed toolbar/activeTab validation
remains outstanding on an ordinary supported desktop. Source ZIP generation
for separate Chromium and Firefox manifests passed and contains only manifest,
popup HTML and popup JS with the minimal existing permissions. See
（external validation archive） and
capture-browser-headless.txt.

## V17 exact date and offline stylesheet fidelity

The browser collector sends the complete raw scholarly date. The native
capture boundary is the single calendar authority for both metadata-only
and offline HTML capture. It retains valid year/month/day precision,
closed intervals and single-date approximation; validates complete calendar
and clock syntax; and preserves malformed, uncertain or unsupported dates
as literal instead of truncating an apparent year. Explicit caller-supplied
structured CSL `issued` remains authoritative. The original source date is
preserved alongside the canonical bibliographic projection.

Offline capture now uses the actual browser CSSOM for loaded same-origin
stylesheets, including bounded recursive imports and inline `<style>`
rules converted to local stylesheet resources. The browser collector resolves
quoted and escaped URLs to local captured assets. The native CSS tokenizer
independently verifies decoded resource URL targets against the exact declared
snapshot resource set, including nested relative paths and local CSS imports;
unsafe, remote, missing, malformed or oversized references/styles are omitted,
not downloaded by the native server. The native unit records a CSS omission
count when relevant. Both received and stored resource budgets remain bounded.
The snapshot is not a pixel-exact full browser emulator: inaccessible sheets,
unsupported constructs, inline style attributes, scripts and active content
are not promised. CSS is retained for a sandboxed browser viewing path; the
native semantic HTML reader does not execute CSS.

The opt-in actual headless test below serves only self-authored loopback pages,
uses the production DOM collector and actual authenticated native connector,
verifies both capture modes, exports/reconstructs independent `.lit` units and
renders the restored snapshot from a separate static local origin after the
original server is stopped. It inspects real browser computed styles for nested
imports, ordinary stylesheet rules, the inline stylesheet and image loading.
The direct hostile CSS test independently exercises the native boundary. This
is not an installed browser toolbar or activeTab permission test, and does not
use an account or external website.

```sh
python3 integrations/browser/test_headless_snapshot_fidelity.py /path/to/litshop --chromium /path/to/chromium-headless-shell
```

## Wave19 explicit-click and retry-storage reliability

Save now starts the active-tab query at the click, before connector status or
recovery network I/O. The isolated collector compares its document URL against
the selected tab URL before collecting, and refuses a URL navigation during
collection. The selected text is sampled before asynchronous asset capture, so
a user changing the selection during image/style retrieval cannot substitute a
different note. Same-URL reloads and dynamic page updates are not a general
atomic DOM snapshot. If startup cannot read local retry storage, capture stays
disabled until the popup is reopened successfully, rather than authorizing a
new identity while a previous one may have committed.

Verified against the immutable previous Wave18 optimized CLI SHA-256
`ca525ad37a9b20e0d460b75a0b826b79eb24b61d98a1493fc58dccdbab687137`:
production popup host-double command handlers with actual native connector
passed simulated active-tab switches, unavailable retry storage and prior
response-loss/restart cases. Actual sandbox-enabled Chromium Headless Shell
156.0.8078.159 tested stale URL and real History API URL changes, actual DOM
selection clearing during the first asynchronous asset fetch, 12 captures and
12 independent `.lit` restorations, rendered offline styles/images, no external
requests. The full-browser toolbar remains **not validated**: this environment
still denies AF_UNIX socket creation, a prerequisite for the previously observed
full Chromium process singleton failure. No sandbox or safety-control override
was made. Evidence: `（external validation archive）`.

## PDF full-text capture (connector 0.3)

The compact Chinese/English popup now offers **Download accessible PDF**
(independent of **Include offline page**). On an explicit Save click the
extension reads an exact declared same-origin `citation_pdf_url` or alternate
PDF link, or the current PDF URL, through the browser's normal session.
No cross-origin link downloads, redirect following, generated authorization,
blanket site permissions or paywall workarounds are used. If the built-in PDF
viewer forbids content scripts, the connector tries only the clicked tab URL
through normal temporary `activeTab` access, verifying the tab URL before and
after the fetch. When PDF access is denied, HTML/metadata/selection can still
be saved and the status explicitly says full text is unavailable. If the
viewer also denies scripting, a known `.pdf` tab can retain only safe minimal
URL/title metadata; no bibliographic details are invented. Cross-origin publisher
CDNs are not silently followed; open an already authorized direct PDF tab and
save it when the browser permits. This is not simultaneous link browsing or
a universal translator/download service.

The native connector advertises `pdf_capture` and `max_pdf_bytes` on authenticated
status. The new optional request field is `pdf:{mime:"application/pdf",
sha256:"<lowercase original byte SHA256>",data_base64:"..."}`. Native validation
checks exact MIME, bounded base64 decode (48 MiB PDF), PDF version header and
terminal `%%EOF`, hash, and total decoded HTML/resources/PDF ≤64 MiB. The wire
limit remains 96 MiB. A malformed native PDF POST cannot create a partial unit.
The original bytes are stored separately as the safe attachment `fulltext.pdf`
(version 1, exact SHA), beside optional offline HTML snapshot and selection note
in **one** staged native literature unit. No rewriting or embedded annotation
modification is performed. Header/EOF/hash checking is not full PDF conformance
or malware analysis; treat downloaded PDFs as untrusted reader documents.
Absent PDF fields are omitted from canonical serialization, preserving existing
capture-request hashes and exact pre-PDF operation replay. The popup refuses
PDF acquisition against an older native connector rather than silently dropping
bytes. The retry digest includes the exact full text, so a changed PDF cannot
reuse a prior operation identity.

Download limits are intentional; a larger document can be attached locally
using the native UI. PDF hashing requires a secure browser context (HTTPS or
loopback) for injected scripts; nonsecure pages can still save metadata if PDF
hashing is inaccessible. The extension uses normal browser cookies only for the
same-origin access; no cookie/token or signed download URL is persisted as
bibliographic metadata. Captured page content/PDF are local user-selected
material and may themselves contain private text; review before sharing a `.lit`.

The source packages generated by `python integrations/browser/build_extension.py
output-directory` include the respective Chrome/Edge and Firefox manifest,
XML-derived 16/32/48/128 RGBA blue literature icon from the same native app
vector, and genuine `_locales/en`/`_locales/zh_CN` WebExtension locale data.
Buttons are one English word / two Chinese characters. Chrome/Edge load the
extracted source directory under developer mode; Firefox temporary install
requires its manifest (permanent distribution still requires signing). Test
`test_extension_package.py` checks deterministic ZIP packaging, exact locale
keys, permissions and icon dimensions. `test_headless_pdf_capture.py` uses
actual sandboxed Chromium and native CLI on self-authored local accessible and
unavailable PDF fixtures, and verifies independent `.lit` recovery after the
original HTTP site stops. Its direct PDF viewer helper uses a tab API double;
no claim of installed full extension toolbar or cross-origin permission tests.

### Actual isolated Wave24 PDF connector validation

Exact PDF-capable native CLI SHA-256
`d701ed50d06649041d0bdaf1e077ccef5c91ac712e40df10f6d7362494e0ad67`:
22 native capture tests passed, actual authenticated popup handler/connector
operation recovery passed (tabs/scripting/storage host double). Actual sandboxed
Chromium Headless Shell 156.0.8078.159 SHA-256
`fc1b1029f02f013697f519fe9b525dd97bda3114cceecabc955191223f30cd11` ran 9
captures, 3 exact original PDF attachments, 9 independent `.lit` restorations
with source site stopped, original PDF exact, real browser same-origin session
access, cross-origin/redirect denied, denied/unavailable/opt-out metadata saved,
wrong SHA and changed replay denied, zero outside requests. Direct-viewer helper
was tested with actual page fetch and a tab API double. An initial real test
found a signed access URL leaking into raw HTML source metadata; both browser
clone and native extraction now exclude ephemeral PDF delivery locators, and
final real fixture checks the signed synthetic value is absent from native
manifest. The existing actual browser date/snapshot regression also passed 12
captures and 12 independent restores. `test_pre_pdf_replay.py` verified an
actual old native operation replay from pre-PDF binary SHA
`b7a7cd30ba3d98e3fb14cbc92ccac869b274d48ddfccd3fd024e16bdc9e5bc84` through
the exact new CLI; manifest unchanged and only one unit. All tests used only
self-authored local fixtures and no external account. Actual installed Chrome,
Edge or Firefox toolbar remains unverified due prior AF_UNIX/safety environment
boundaries; no browser sandbox or security bypass used.

The final verified source ZIPs (version 0.3.0, native PDF-capable connector
required for PDF option) are deterministic and have SHA-256:

- Chromium/Edge: `829a602f9a3577bfa79afd8a29fad806afea0ba4f5cc5243c5170834e49a94fc`
- Firefox: `674825f98316b3d58296302cab2602340358ea4a55a82c38f8d0c5793b18eb1f`

## Native desktop owner connector

Open **Settings → Capture → Browser connector**. Set the loopback port (default
17653), start, and copy the generated 64-character random session token into
the extension. Token is not automatically persisted, is not an encryption key,
and changes on restart. Stop or opening another profile invalidates queued and
future captures; an already-claimed atomic capture may finish and be recovered
using its operation UUID in the same library. The GUI moves its existing owner
through a serialized background job, not a second writer. A busy library
rejects a request without mutation. Status uses read-only native authority.
The bounded owner HTTP/1.1 adapter checks Host, extension Origin, authorization,
concrete Content-Length (no chunking), header/body limits, exact source scope,
UUID, deadlines and stopping. A slow partial body is interrupted on stop.
Native tests cover auth/CORS, wrong scope, duplicate framing, busy, queued/expired
admission, claimed atomic completion and durable replay/rebind.

To exercise the real owner transport against the self-authored browser PDF
fixture (not installed toolbar/GUI interaction):
```
cargo build -p litshop-capture --example desktop_owner_fixture
python integrations/browser/test_headless_pdf_capture.py /path/to/litshop \
  --chromium /path/to/chromium-headless-shell \
  --owner-fixture /path/to/desktop_owner_fixture
```

## Multi-record identity guard (V85)

When a search/result page carries multiple scholarly JSON-LD articles, the
collector now requires a unique exact page URL or normalized title match;
conflicting signals, duplicate competing identities and distinct citation
meta titles/DOIs stop the capture before PDF/snapshot retrieval or native
submission. A sole related JSON-LD paper whose title or DOI conflicts with
explicit citation metadata cannot supply the active paper's author/other
fields. The localized popup asks the user to open the intended article.
This is a conservative identity guard, not multi-select batch download or a
universal publisher translator. Exact matching can refuse legitimate pages
with duplicate or incomplete JSON-LD. The user may open a single-article page.

`node test_collect_identity.js` exercises production collector and actual
popup command code with owned DOM/browser host doubles (no network), including
ambiguous cases in both PDF modes and a unique matching article. This is not
an installed toolbar/browser-runtime test.

### V87 explicit result-list selection (metadata only)

An ambiguous JSON-LD search/results page no longer necessarily requires
opening each result. If it presents 2–32 independently identifiable article
records, click Save once to display a compact selector, choose one article,
then click Save again. The selection is metadata-only regardless of the
normal PDF/offline options; the listing's title/creator/URL/HTML/PDF are not
mixed into the selected record. Candidate URL must be a unique clean HTTP(S)
identity (no credentials, query or fragment) or a syntactically valid DOI;
duplicate or conflicting candidate identities are omitted. The exact selected
bounded record is recollected from the same tab and URL at confirmation.
Changed, absent or duplicate selections are rejected before allocating a
native operation ID, sending a POST or fetching resources. No other article
is fetched or saved, and no extra host permissions are requested. Existing
single-operation retry/commit recovery remains in force. This is deliberately
one explicitly selected article at a time, not a multi-record batch import,
arbitrary Zotero site translator support, full-text download from lists, or
a verified installed toolbar runtime.

Test exact production popup and collector with a synthetic owned DOM/browser
host double and an actual native authenticated connector:

```sh
node integrations/browser/test_select_articles.js /path/to/litshop
```

### V88 optional PDF for a selected article

The result selector marks a record with PDF when an explicitly nested
JSON-LD `encoding` MediaObject declares `encodingFormat: "application/pdf"`
and a unique `contentUrl`. The result-specific checkbox initially is off and
resets on changing selection. It does not inherit the regular page PDF
checkbox. Page-level PDF links, unrelated result links, competing PDF
declarations, and URLs with query, fragment, credentials, or different origin
are not used. The association is the site's structured declaration, not a
claim that PDF content independently proves its DOI or authorship.

After explicit opt-in and Save, exactly that same-origin URL is requested
with credentials omitted, no referrer, no redirects, and no connector token.
The existing 48 MiB PDF ceiling, MIME/signature validation and digest are
applied. The exact selected article and PDF declaration are independently
recollected after download; the active tab is checked again. Failure does not
silently save metadata or a partial unit: deselect PDF and Save explicitly.
No delivery URL itself is sent to or persisted in the native unit. The same
idempotent connector path stores metadata and verified original PDF together.
No broader host permissions or arbitrary third-party PDF access are added.

`test_selected_article_pdf.js /path/to/litshop` exercises the production
handlers with a synthetic browser API/DOM/fetch host double, an actual native
authenticated server, exact PDF bytes and an independent .lit restore. This
does not claim an installed toolbar or arbitrary publisher support.

### Installed selected-article PDF acceptance

The result picker hides the page-level PDF and offline controls while a
specific result is being chosen. The selected-result PDF control is disabled
until an eligible record with a unique associated PDF is selected, and each
selection resets its opt-in. It remains metadata-only by default. Existing
save-time identity and PDF checks remain mandatory independently of UI state.

On a dedicated authenticated X11 test display, with an official/full headed
Chromium and its sandbox enabled, run:

```sh
python test_installed_selected_pdf.py /path/to/litshop --chromium /path/to/chromium --xdotool /path/to/xdotool --manual --timeout 120
```

The test opens an owned local two-article fixture in a new disposable profile,
invokes the installed extension's real keyboard action, and asks the operator
to select Beta and independently opt in to its PDF. The native library must
contain exactly one unit with Beta's DOI and original PDF bytes; no Alpha PDF,
cookie or referrer request is allowed. A standalone .lit export must restore
the exact bytes into a second independent library. It does not navigate
directly to the extension popup, call the capture endpoint itself, use any
existing profile/account, or disable the browser sandbox. The optional
non-manual mode only works when Playwright exposes the genuinely opened popup
target; otherwise the manual action is required. Do not use a personal display
for this synthetic test.

v89 development result: the signed Debian Chromium 156.0.8078.159 and Xvfb
were provisioned, but the execution environment refused local AF_UNIX socket
creation (Chromium ProcessSingleton EPERM and Xvfb listener failure). The
actual installed action remains **unverified** in this environment; no
sandbox bypass was attempted. Production popup host-double tests against
the exact optimized v88 native CLI passed selected PDF, no-eligible-PDF control,
metadata-only result, changed-selection and replay/restore cases.

## 0.6 publisher article review (IEEE / CNKI)

On ordinary HTTPS pages on the official IEEE/CNKI domains, the toolbar action
now opens a bibliographic review before publication. It extracts only bounded
citation/Dublin Core/structured JSON-LD bibliographic fields; conflicting
identifiers are rejected, and ambiguous structured records require selection.
The owner sees the exact fields, sanitized source URL, identifier strength,
and the exact native-reviewed collection (or Library). The active tab,
document epoch, extracted record and collection scope are checked again
before saving.

There is **no hidden PDF fetch for either provider**, including a direct PDF
viewer tab. Complete any publisher sign-in or verification manually in the
ordinary browser, download an authorized PDF using the publisher's normal UI,
return to the article page, and explicitly select that local file in the
review. A uniquely declared same-origin HTTPS PDF link with no query,
fragment or access-like path may be displayed; **Open** only opens that exact
reviewed link in a normal browser tab at the owner's click. The link is never
submitted to the connector; the file bytes and SHA-256 are checked and stored
as a native attachment. PDF file association is the owner's selection, not
a verified claim of publisher ownership or rights. There are no additional
host permissions, cookie or credential APIs, page downloads or CAPTCHA
automation. Authenticated page shells and selected text are not captured.

The compatible native connector advertises `provider_capture_review` and
only the already-reviewed logical collection label, never a library path or
collection enumeration. The sole writer rejects a duplicate normalized DOI
or exact typed publisher coordinate (including a tombstone), without merging
or revealing existing item details. Exact operation retries retain their old
idempotent recovery behavior. Missing identifiers are visibly marked unknown;
similar titles are not automatically merged. A repeated or malformed CNKI coordinate (including mixed-case duplicates) removes all publisher coordinates, so a third value or fallback database name cannot be promoted to an exact identity. Previously authorized provider
metadata-only clients remain supported; provider PDF requests must now carry
the explicit owner-selected-file indication. The native connector independently
checks the file bytes, not the publisher's source or download process.

Reproduce the synthetic production parser/popup-flow validation with
`node integrations/browser/test_provider_owner_review.js`. It controls all
provider-shaped metadata fixtures and local connector responses, verifies no
hidden provider request, exact selected PDF hash, stale page/scope rejection,
duplicate rejection and owner-triggered normal tab navigation. It does not
claim live provider HTML or installed extension validation. Actual native
bridge and duplicate/attachment tests are separate Rust tests.

## 0.6.1 owner-confirmed selected-tab navigation

The default **Preview / Share** remains text-only and compatible with earlier
native connectors. Explicitly tick the optional same-origin visible-links
checkbox before previewing to include (at most 16) literal eligible links and
the exact source URL/document identity. The complete selected disclosure is
shown in the popup; links with queries, fragments, credentials, encoded or
private/action routes, cross-origin destinations, hidden/covered or offscreen
text, and ambiguous links are not accepted. This is a conservative eligibility
gate, not a guarantee that every same-origin GET is harmless or public.

With a fresh native profile separately permitting the navigation tool and an
exact reviewed selected-page grant, the Agent may request only a listed `L1`–
`L16` link ID. The desktop owner reviews the exact source and destination;
acceptance creates a 90-second pending **handoff**, not a navigation result.
Open the extension on the same unchanged tab, click **Navigation**, review the
exact destination and click **Open** (or **Deny**). The popup verifies the live
tab, full URL, document epoch and exact visible snapshot digest before the
single-use claim and again before asking the browser to update that tab. The
old snapshot is revoked at claim. No new page is read automatically; inspect
and share it manually. No background polling, arbitrary URL or tab selection,
script calls from an Agent, credential access, publisher/paywall bypass,
CAPTCHA automation, or automatic success claim is provided. If a page requires
verification, use the normal browser interface manually.

The bridge requires the authenticated extension origin and connector token for
every endpoint. Old installed extensions and text-only shares have no
navigation capability. Install the versioned 0.6.1 source package explicitly;
no existing installation is automatically overwritten. Native read-only link
disclosure and navigation requests have independent profile switches, and the
navigation switch requires read/write-level reviewed scope.

Tests: `node integrations/browser/test_browser_navigation_commands.js` checks
the exact production popup command paths using local tab/bridge doubles,
including initial opt-in, deny, stale tab/document, changed claim and one-shot
navigation. The native connector and ACP integration tests separately exercise
actual local HTTP and stdio. Neither the synthetic popup test nor a claimed
handoff proves actual installed browser navigation or successful remote page
load. An actual Chromium toolbar runtime requires a working headed Chromium
installation and disposable test profile; no sandbox bypass is used.

The separate read-only `find_selected_browser_identifiers` tool accepts no
arguments and returns at most 32 literal DOI, modern arXiv and PMID candidates
with exact UTF-8 offsets in the selected owner-reviewed text. These are not
verified bibliographic records; the tool performs no resolution, web request,
normalization, import or unrelated text disclosure. Every candidate result
requires independent owner confirmation. Existing exact profile ceilings do
not gain this tool automatically.

## 0.6.2 publisher result selection and ordinary link handoff

CNKI structured results can now be reviewed and saved even without a DOI when
their same-origin detail URL declares a unique valid database and filename.
Only the native duplicate check's typed publisher coordinates are retained.
Unknown query fields, credentials, tracking/delivery parameters, fragments,
and competing coordinates are never used as an exact identity. IEEE result
links use the same canonical document-number rules as direct article capture.
Distinct records claiming the same typed publisher identity are excluded from
the result picker. Selecting an eligible result remains an explicit action
followed by the existing exact bibliographic and collection review; it does
not imply full-text acquisition.

When a provider page lacks usable structured article records, an alternative
**Open** picker lists bounded currently visible ordinary same-origin article
anchors. It excludes hidden, transparent, covered and off-viewport links,
download controls, foreign hosts, conflicting labels and coordinates, and
any URL with unknown query fields. Choosing a link does not save a metadata
record. On the owner's separate Open click, the active tab, exact
document epoch, selected label and canonical URL are checked again before
opening the ordinary browser tab; nothing is fetched by the extension itself.
The popup independently checks the exact provider path and allowed
coordinates before requesting navigation. Publisher browser redirects or
login/challenge steps still belong to the user, not to this tool. Review and
save the article from the newly opened page normally. No CAPTCHA handling,
credential access, guessed search URL or publisher API key is added.

`node integrations/browser/test_provider_result_links.js /path/to/litshop`
exercises the actual production picker and owner capture commands against a
controlled publisher-shaped DOM and actual local native connector. It
requires no publisher account or live website, tests CNKI exact URLs without
DOIs and ordinary CNKI/IEEE link handoff, and verifies a native committed unit.
Installed toolbar/real publisher site runtime is not established by this test.

## 0.6.3 owner-selected PDF for ordinary articles

On an ordinary article HTML page, choose **File** (文件), review the
bibliographic fields and current native collection, select a PDF that you
downloaded normally, then Save. This path does not request the publisher,
read page selection, collect an offline snapshot, or invoke the automatic
PDF fetch path. The popup checks exact tab ID, URL, document epoch and
re-collected fields before and after hashing the selected file; the native
connector checks its current collection authority, byte length and SHA-256
and commits the original PDF and metadata to one new literature unit.
Existing literature is not automatically merged or modified. The provenance
is explicitly a user-selected file assertion, not publisher authentication.

The provider-specific IEEE/CNKI review remains separate. No CAPTCHA handling,
credential recovery, publisher download automation or new browser permissions
are introduced. The source package and production popup handler tests use
local fixtures; installed toolbar validation still needs a full browser.

## 0.6.4 concurrent capture recovery

The existing IEEE/CNKI handoff remains owner-operated: copy the literal query,
open the fixed official homepage, perform ordinary search and any sign-in or
verification in the visible browser, choose a result, review bibliographic
fields/collection, then save (optionally with an already obtained local PDF).
IEEE documents its separate Xplore API as requiring a registered API key
([official quick start](https://developer.ieee.org/Quick_Start_Guide)).
There is no automatic credential request, guessed publisher endpoint, CAPTCHA
solver, unattended publisher download or new Agent capability.

Capture, confirm, retry/discard and local-file review now use one exclusive
nonblocking [Web Lock](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API)
in the extension origin, where the shared local retry record is read again
before any mutation. A second popup with stale recovery state refreshes its
receipt and requires another deliberate action; it cannot erase or replace
another popup's uncertain receipt. Lock contention does not queue a delayed
capture. Unsupported locking and private capture contexts fail closed. The
lock protects participating windows of the same installed extension, not
separate browser profiles/installations or older versions. Only the operation
UUID, connector scope, port and request digest are persisted; page contents and
PDF bytes are not newly persisted by recovery. A missing final native receipt
is described as unverified, not proof that no commit occurred.

`node test_popup_command_path.js /path/to/litshop` uses the production popup
code in independent VM contexts, shared Node 24 Web Locks, shared storage/tab
API doubles and an actual authenticated native loopback connector. It exercises
response loss after the native commit, concurrent save/discard, stale receipt
refresh, exact status recovery and unsupported-lock/private-browser denial.
The two source ZIPs remain deterministic, and permissions are unchanged.
Installed Chrome/Edge/Firefox extension runtime and live publisher use remain
unverified in this environment.

## 0.6.5 selected IEEE result handoff

In Literature Search, choose the IEEE public metadata source (Crossref member
263), select a result and a collection (or explicitly choose Library). **Open**
opens that result's canonical DOI resolver in the ordinary system browser.
Complete any institutional access, sign-in or challenge manually. **Connect**
binds the owner connector to that exact DOI and reviewed destination; copy its
token into the extension. Confirm the displayed DOI and classification before
saving the article metadata, optionally with a PDF you downloaded normally and
selected through the file picker. No IEEE API key, hidden publisher fetch,
credential copying or automated verification is involved.

This connector is capture-only: unrelated page sharing/navigation, generic
capture, and a different DOI or provider are rejected by native code. A stale
collection revision or old token cannot publish a new unit. If you change the
selected result or destination in the native search dialog, the old connector
generation is stopped; use Connect and copy the new token. Closing the search
dialog leaves the explicitly connected capture active until Stop. Saving is
creation of a new literature unit, not overwriting/attaching to an existing DOI;
exact duplicates are refused. An owner-selected PDF records user-supplied
provenance and verified bytes, not a claim that the publisher signed the file.
