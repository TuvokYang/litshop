# Word live citation add-in

This is an independent Office.js task pane for Word (WordApi 1.3+), not Zotero's add-in. It searches the local native library, inserts one/multiple references as a persistent tagged citation content control, refreshes every linked citation and bibliography in one CSL run, changes CSL style/locale, and unlinks a selected content control while preserving text. Document settings store stable unit IDs and cluster metadata, never your local token. The adapter checks its document revision and control list before applying results and rejects duplicates or missing mappings.

1. Build the Windows Rust program. Start the read-only citation bridge with a locally trusted development HTTPS certificate whose SAN covers `localhost` (and optionally `127.0.0.1`). Use Word's standard trusted add-in development certificate/manifest workflow; do not disable certificate verification. Example in PowerShell:

```powershell
$env:LIT_CITATION_TOKEN = (python -c "import secrets; print(secrets.token_urlsafe(32))")
# Keep the token private and paste it into the local Word task pane.
.\target\release\litshop.exe --library C:\ResearchLibrary citation-connector --port 17654 --certificate C:\certs\localhost.pem --private-key C:\certs\localhost-key.pem
```

2. The provided `manifest.xml` points to `https://localhost:17654/word/taskpane.html`. It can be sideloaded using Word's supported trusted-catalog/custom add-in workflow. If you choose a different port, update all manifest URLs correspondingly. The Rust bridge serves the task pane and local endpoints; it deliberately does not install a machine-wide certificate, change Office trust settings, or write documents without the user's action.
3. Open the Lit Citations add-in, enter the private bridge token, select Connect, search for references, select one or more, and place the cursor before Insert citation. Use Refresh, Insert/refresh bibliography, or Unlink selected citation. Keep the Word document saved; the linked metadata uses the document's own Office settings so it travels with the document. A failed refresh leaves a labeled linked control so it can be retried, not an untraceable plain citation.

The standard Microsoft Office.js runtime script is loaded from Microsoft's official CDN; library search/render requests use only the authenticated local HTTPS bridge. No Zotero or app cloud login. Actual Word desktop runtime/sideload must be tested on the user's Windows installation. `node test_taskpane.js` tests document-order, stale response prevention, and production command lifecycle against a mocked Office.js host and citation service. The separate offline DOCX adapter is also provided.


Wave 9 adds strict exact plain-text equivalence and inert CSL inline markup
validation before Office.js insertHtml, including rejection of script, unsafe
attributes, unknown tags/entities and conflicting vertical alignment. The
local bridge refuses redirects. The production task-pane command-state and
lifecycle host-double fixture passes; this is not actual Windows Word
installation/field/ribbon validation, which requires a supported desktop.

### V12 connector capability display

Connect now shows the authenticated operator-selected citation backend in a
persistent local status line (native Rust, optional local Pandoc, or older
connector without capability metadata). For Pandoc it identifies actual
date-interval support and English numeric page locator/in-text limitations,
using an ASCII numeric range example. It does not select or transmit any
executable path or silently change the user's style or locale. The Node
host-double exercises the production Connect handler and safe status
rendering; this is not a real Microsoft Word desktop/registration test.
