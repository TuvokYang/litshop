# LibreOffice Writer live UNO citation macros

Copy `litshop_citations.py` to the LibreOffice user macro Python directory (Windows normally `%APPDATA%\LibreOffice\4\user\Scripts\python`; create the directory if missing). Use the normal Writer macro trust/selection mechanism; do not disable macro protections globally. Start the local read-only citation service and launch LibreOffice from a shell with the same environment:

```powershell
$env:LIT_CITATION_TOKEN = (python -c "import secrets; print(secrets.token_urlsafe(32))")
$env:LIT_CITATION_URL = 'http://127.0.0.1:17654'
.\target\release\litshop.exe --library C:\ResearchLibrary citation-connector --port 17654
# In a second shell set LIT_CITATION_TOKEN to the same token, then launch Writer.
```

Writer → Tools → Macros → Organize Macros → Python → My Macros → litshop_citations. Entrypoints: `insert_citation`, `refresh_citations`, `bibliography`, `change_style`, `edit_citation`, `remove_citation`, `unlink_citation`. Insert/edit dialogs expose exact cluster-level prefix/suffix (outside the complete rendered citation), and edit exposes locator label plus per-reference CSL purpose. The native CSL backend supports normal/prose/author/year/full where the reviewed style permits; unsupported rendering is refused before document mutation. External Pandoc execution is disabled pending native sandbox acceptance. The same cluster ID, note number and other reference metadata are retained on edit. Modal insertion/edit reject changed body, raw metadata, managed bookmark text or selection before mutation. Search and selection use native UNO dialogs; references are attached to persistent Writer bookmarks ordered by native `compareRegionStarts`. State is kept in document user properties and survives an ODT save, while the connector token remains environment-local. Refresh is version-checked and uses native CSL rich inline formatting with exact plain-text validation. Unlink removes the bookmark while preserving displayed text. Body ranges only; inside incompatible tables/headers the macro fails closed instead of guessing. The offline ODT adapter is also supplied for independently verifiable file mutations.

`python -m unittest -v test_lit_citations.py` verifies document ordering/revision/mapping logic. Actual UNO rendering/dialogs require a local installed LibreOffice instance; not verified in the Linux fixture environment.

## Ordered cluster editor

Place the cursor in an existing linked body citation and run `edit_citation`.
The native list dialogs display the exact linked references in order (unavailable
IDs remain explicit), and allow adding after the selected row, replacing,
removing, moving to a selected position, editing per-reference locator/purpose,
and setting cluster affixes. Choose **Apply changes** to publish the entire
draft as one prospective native CSL render; **Cancel** in the cluster editor
discards all draft edits. Cancelling an individual operation returns to the
draft. The cluster can contain 1–128 references. Existing stable cluster ID,
note number, other item metadata, and every other linked citation remain intact.
The original body, selection, managed ranges and raw metadata must still match
before applying. The connector is contacted directly on loopback, ignoring
ambient HTTP proxy settings, and its response is never applied on cancel.

Native list model and selection API follow the official
[UNO ListBox model](https://api.libreoffice.org/docs/idl/ref/servicecom_1_1sun_1_1star_1_1awt_1_1UnoControlListBoxModel.html)
and [XListBox](https://api.libreoffice.org/docs/idl/ref/interfacecom_1_1sun_1_1star_1_1awt_1_1XListBox.html).
To test the actual macro command and native CSL bridge in a fresh temporary
library without a Writer document:

`python test_cluster_native.py /path/to/litshop`

This tests the real connector and production draft/transaction functions with
controlled dialog and document host doubles. It does not prove the native
Writer dialog presentation or physical Windows Office runtime.

## Actual Writer UNO integration smoke test

Run `python3 test_live_uno.py /path/to/litshop` with the matching LibreOffice Python UNO bindings available. This script uses a fresh isolated headless Writer profile, an actual Writer UNO remote connection over loopback and the native Lit CLI citation connector: insert bookmark, render APA with locator, change to IEEE, insert bibliography, save/reopen ODT, and verify persisted bookmarks and unrelated text. No user documents or accounts are touched. The build image lacked a bundled Python UNO bridge; the isolated split-runtime test below supplied a genuine Debian Python UNO client. The full native-connector test and the separate actual LibreOffice offline DOCX/ODT open/export tests passed.

### Wave 4 isolated Linux UNO evidence

A real remote UNO document-lifecycle test **passed** using a separately isolated Debian snapshot Python UNO 26.8.3.1 client and a preinstalled LibreOffice 26.8 alpha Writer server in a distinct process. The test exercised the production Writer bookmark adapter against actual documents: insert, refresh, APA page locator, IEEE style change, multiline bibliography, ODT save/reopen and re-refresh. Both independent test modes passed: fixture responses first, then the full native Lit citation connector using the freshly built Linux CLI. Actual native output was APA `(Doe, 2024, p. 42)`, followed by IEEE `[1, p. 42]` after style change and again after saving/reopening, preserving the page locator. The actual Writer bibliography bookmark and unrelated text/state survived the round trip. The isolated Debian Writer itself returned exit 1 due to the uninstalled package layout; no whole-system install or system-library replacement was performed. Separate-process remote UNO interoperability avoids loading mismatched client libraries into the server.

For an already installed LibreOffice server and separately available matching Python UNO client environment:

```sh
/usr/bin/python3 integrations/office/libreoffice/test_live_uno.py \
  --fixture-citations --separate-runtime --soffice /path/to/soffice
# Full real connector path, after building the native CLI:
/usr/bin/python3 integrations/office/libreoffice/test_live_uno.py \
  /path/to/litshop --separate-runtime --soffice /path/to/soffice
```

The optional `--separate-runtime` removes client loader variables only from the spawned Writer server, and uses a temporary Writer home/config/runtime/profile. Normal installations with the Python UNO package use the standard interpreter and need no split runtime argument.

Exact Linux test-client package provenance: Debian snapshot 2026-12-21, trixie-security, epoch/version `4:26.8.3.1-0+deb13u1`. These packages were downloaded without installation and extracted to an isolated temporary directory using `dpkg-deb -x`: `python3-uno libreoffice-core-nogui libreoffice-writer-nogui libreoffice-common libreoffice-base-core ure uno-libs-private libuno-cppu3t64 libuno-cppuhelpergcc3-3t64 libuno-purpenvhelpergcc3-3t64 libuno-sal3t64 libuno-salhelpergcc3-3t64`. The Debian UNO client `uno.py` hardcodes installed filesystem paths; to use only the isolated client, rebase its `/usr/lib/libreoffice/program` path and the extracted `fundamentalrc` `file:///usr/lib/libreoffice` path to the isolated root, copy the packaged registry default into the isolated config location, and set:

```sh
r=/path/to/isolated-root
export LD_LIBRARY_PATH="$r/usr/lib/libreoffice/program:$r/usr/lib/x86_64-linux-gnu"
export PYTHONPATH="$r/usr/lib/python3/dist-packages:$r/usr/lib/libreoffice/program"
export URE_BOOTSTRAP="vnd.sun.star.pathname:$r/usr/lib/libreoffice/program/fundamentalrc"
/usr/bin/python3 -c 'import uno; print(uno.getComponentContext())'
```

No downloaded packages or third-party LibreOffice code are included in Lit.


## Wave 9 actual rich live Writer and unlink

The production UNO macro now parses and validates the native CSL service's
strict inline formatting grammar before modifying any managed document range.
No HTML is executed or remote content fetched. It formats exact native Writer
character ranges for italic, bold, underline, small-caps and superscript/
subscript, clears previous CSL marks on refresh, preserves other character
properties, rejects unexpectedly changed managed ranges, and encloses a
refresh in one unique native undo context. If exact selection/formatting fails,
it attempts rollback only of that verified own undo context, never an earlier
user action. A managed citation cannot be nested into another managed range.
Unlink removes the actual native bookmark and associated cluster while
retaining displayed text. If subsequent bibliography refresh fails, it
reports that unlink already succeeded instead of silently restoring it.

The actual remote UNO test passed against the current native CLI SHA-256
1ddf85a2c11dd8cc21c69440bdc5d1b310dd80311a4c53f6093f95da75cd698c:
real Writer document insertion, real native CSL APA page locator, verified
actual journal italic property on the bibliography text range, IEEE
refresh, ODT save/reopen with locator and bookmark state retained, and actual
unlink preserving displayed citation and unrelated document text. Separate
actual Writer deterministic fixture-response test additionally verified
italic-to-plain mark clearing. It is not a claim that the Windows macro
trust/registration UI or every Writer structure is verified.

The client was the authenticated Debian trixie package series
4:25.2.3-2+deb13u9 (Python3 UNO, core-nogui/common/base-core/URE and UNO
libraries), extracted into a temporary directory with dpkg-deb -x. The
existing preinstalled LibreOfficeDev26.8 alpha Writer server ran separately
in its own disposable profile. Client loader paths and the packaged registry
were rebased only within the isolated client, following the split-runtime
approach documented above. No system install or global trust modification,
no user document, account or external network request from the macro.
Downloaded packages and isolated client were removed after verification.
Raw logs: （external validation archive） and
citation-uno-fixture.txt.

### V12 operator-selected interval citation backend

Start the same authenticated local citation connector with an explicitly
installed trusted `--pandoc /absolute/path/to/pandoc` (optional; native Rust
remains default). It adds actual date-interval support for in-text citations,
with the previously documented local adapter limits. The document macro
does not choose the executable. To opt in to the actual Writer integration
test using this engine, supply `--pandoc /absolute/path/to/pandoc` to
`test_live_uno.py` with the native CLI and matching UNO runtime. It checks
interval APA and IEEE output, native journal italics, ODT reopen, unlink,
and the final empty bibliography refresh. No macro trust/registration
bypass, external account or existing user document is involved.

### Wave20 native Writer edit/remove and render-first lifecycle

`edit_citation` changes an existing reference or locator after the user selects
one linked citation and reviews the dialog. Other items in that cluster remain
unchanged. `remove_citation` requires explicit `REMOVE` and deletes only that
managed citation text, re-renders every remaining linked cluster in document
order, and refreshes the bibliography; `unlink_citation` still retains displayed
text. `insert_citation`, `bibliography`, `change_style`, and `refresh_citations`
now render prospective complete state before changing native document text or
properties. Insertion requires a collapsed body text cursor, never overwrites
selected user text, and refuses existing managed-range overlap. State must
contain exactly the existing managed citation bookmarks; unreadable or missing
metadata does not authorize recreation. Render failure leaves document text
and state unchanged. Native mutation errors roll back only the operation's own
uniquely named undo group, explicitly restore the prior property state, and
check exact managed anchor text/order. If rollback cannot be verified, the
operation reports the failure rather than claiming success. This tests rollback
of a failed operation, not a general guarantee that external/manual Writer undo
of a successfully committed operation also rewinds document custom properties.
Refresh after a manually unlinked/deleted bookmark fails closed on inconsistent
state. Live macros support body bookmarks; the separate offline adapter supports
verified managed footnote/endnote ranges in DOCX/ODT.

Actual isolated Writer remote UNO 26.8.3.1 client + separate preinstalled
Writer server, actual Wave19 optimized CLI SHA-256
`6d23bb4df912f3e00629680182ea85e7182361b78419d830bf21c576ba41b67f`, passed
render-first insertion, selected text refusal, APA/IEEE/locator update,
reference replacement, injected connector failure with no mutation, injected
second native anchor failure after changing first with verified rollback,
actual managed text deletion and IEEE 2→1 renumbering, bibliography exclusion,
new ODT save/reopen and refresh, and unchanged original saved document SHA.
The exact existing offline rich note test also passed with genuine local
Pandoc and LibreOffice, two note anchors and one bibliography in both DOCX
and ODT, native rich PDF rendering/refresh/save/reopen and original hashes
unchanged. This is actual remote Writer UNO and Writer document rendering,
not Microsoft Word UI, live Google Docs, or Writer GUI macro registration.
Evidence: `（external validation archive）`.

### v89 fail-closed unlink transaction (actual Writer)

Unlink preserves rendered text but now checks exact managed bookmark/state
membership before any document mutation. Bookmark removal and metadata commit
are enclosed in a uniquely named Writer undo context. A failed metadata write
restores only that operation's native undo action and the original raw
document property, verifying managed anchors, exact body text and property
bytes; a failed verification reports an unresolved rollback rather than
claiming success. An unavailable connector after a successful unlink does
not undo the user's local operation: the result explicitly reports that
remaining citations need refresh. The read-only refresh also compares the
full persisted citation state after rendering, not merely its revision.

Actual isolated synthetic Writer UNO 26.8.3.1 client and separate preinstalled
LibreOfficeDev 26.8 alpha Writer server, using the authenticated v88 CLI SHA
`ede4fb318f67bbd23f8c47acec4c18666aed9e0f05321e9941d608a5ef637285`,
verified actual APA/IEEE, insert/edit/remove/reopen, and a fault injected
**after** native property write during unlink: exact text, anchors and raw
state restored. Orphaned state was refused without mutation, and offline
bibliography unlink retained exact displayed text and valid remaining state
while reporting the failed optional refresh. No system macro settings or user
documents/accounts touched. This is actual remote UNO on Linux, not
Windows/Word UI or Writer GUI registration.

### v91 exact edit/refresh transaction

The existing multi-range edit path now keeps the exact original serialized
citation property bytes and full body text alongside managed anchor text.
It rejects a render result when the body or raw property changes during the
service request (including semantically equal but byte-different metadata).
A failed post-render native property write restores the original raw property
directly rather than invoking the failed state writer again. Undo and
rollback are verified against all managed anchors, body and property bytes;
an unverified rollback is reported explicitly. Refresh likewise verifies
native rollback of a partially applied multi-range update.

Five owned Python unit tests passed, including simulated post-property-write
failure, partial multi-anchor refresh failure, and concurrent raw metadata
or body edit. The real Writer test harness also contains a post-write failure
and raw-property concurrency check. Current v91 preinstalled Writer 26.8
alpha failed to establish a usable UNO Desktop bridge before document
mutation; matching isolated Debian Writer 26.8.3.1 likewise exited before its
UNO bridge became ready. This round has not verified those assertions in a
real Writer process; v89 real Writer acceptance above remains historical.
No sandbox restrictions were bypassed; no user document was used.
