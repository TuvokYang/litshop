# Word live citation add-in

This is an independent Office.js task pane for Word (WordApi 1.3+), not Zotero's add-in. It searches the local native library, inserts one/multiple references as a persistent tagged citation content control, refreshes every linked citation and bibliography in one CSL run, changes CSL style/locale, and unlinks a selected content control while preserving text. Document settings store stable unit IDs and cluster metadata, never your local token. The adapter checks exact refreshed serialized settings, stable control IDs/tags, displayed values and selected citation before applying a result. Duplicate or missing mappings are rejected.

1. Build the Windows Rust program. Start the read-only citation bridge with a locally trusted development HTTPS certificate whose SAN covers `localhost` (and optionally `127.0.0.1`). Use Word's standard trusted add-in development certificate/manifest workflow; do not disable certificate verification. Example in PowerShell:

```powershell
$bytes = New-Object byte[] 32
$rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
$env:LIT_CITATION_TOKEN = [Convert]::ToBase64String($bytes).TrimEnd('=').Replace('+','-').Replace('/','_')
# Keep the token private and paste it into the local Word task pane.
.\target\release\litshop.exe --library C:\ResearchLibrary citation-connector --port 17654 --certificate C:\certs\localhost.pem --private-key C:\certs\localhost-key.pem
```

2. The provided `manifest.xml` points to `https://localhost:17654/word/taskpane.html`. It can be sideloaded using Word's supported trusted-catalog/custom add-in workflow. If you choose a different port, update all manifest URLs correspondingly. The Rust bridge serves the task pane and local endpoints; it deliberately does not install a machine-wide certificate, change Office trust settings, or write documents without the user's action.
3. Open Lit Citations, enter the private bridge token, choose Connect, search and select references. **New** opens a draft: add/remove/reorder references; each reference has its own locator, locator type and citation purpose; prefix and suffix apply to the complete cluster. Position a collapsed cursor in the body and choose **Apply**. For an existing linked citation, put the cursor inside it and choose **Edit**. The stable Word control ID and citation tag survive editing, complete-document rendering, style changes and bibliography updates. **Bibliography** creates one linked bibliography or updates the existing one; **Unlink** preserves selected rendered text.

The editor renders before mutating settings or controls. A rejected render (including missing literature, unsupported CSL options or stale state) leaves the existing linked citation unchanged. A new connector resolves exact existing IDs to current live titles whenever a draft opens; cached search labels are not used as proof of availability. Missing or deleted entries stay unresolved and cannot be rendered from tombstone metadata rather than being silently replaced. Render responses must identify the full set of requested unit revisions. With older connectors the stable ID is shown instead. Keep the Word document saved; the document settings carry cluster metadata without the connector token.

The supported control scope is standalone rich-text content controls in the document body, not nested citation controls, footnotes, or document headers. Cursor ordering uses the WordApi 1.3 range comparison. Concurrent changes are checked using refreshed settings and exact managed control state, but Office's [Settings API](https://learn.microsoft.com/en-us/javascript/api/office/office.settings) is not an atomic coauthoring transaction or compare-and-swap. Do not edit linked fields concurrently from multiple add-in instances. If Office fails after settings are saved, the add-in reports that explicitly; a user may refresh after resolving the conflict. There is no automatic overwrite or retry.


The standard Microsoft Office.js runtime script is loaded from Microsoft's official CDN; library search/render requests use only the authenticated local HTTPS bridge. No Zotero or app cloud login. Actual Word desktop runtime/sideload must be tested on the user's Windows installation. `node test_taskpane.js` tests document-order, stale response prevention, and production command lifecycle against a mocked Office.js host and citation service. The separate offline DOCX adapter is also provided.


Wave 9 adds strict exact plain-text equivalence and inert CSL inline markup
validation before Office.js insertHtml, including rejection of script, unsafe
attributes, unknown tags/entities and conflicting vertical alignment. The
local bridge refuses redirects. The production task-pane command-state and
lifecycle host-double fixture passes; this is not actual Windows Word
installation/field/ribbon validation, which requires a supported desktop.

### Connector capability display

Connect confirms the authenticated local native Rust CSL engine and shows its
actual capability status. External Pandoc is unavailable until MXC sandbox
containment is implemented; the task pane refuses rendering through an
unconfirmed or external backend. It does not select or transmit an executable
path or silently change the citation engine. The Node host-double verifies
this refusal and native connection behavior; actual Word desktop remains a
separate validation gate.

### Windows Word acceptance (desktop runtime, not the Node host double)

Use Microsoft's documented [Windows shared-folder add-in catalog](https://learn.microsoft.com/office/dev/add-ins/testing/create-a-network-shared-folder-catalog-for-task-pane-and-content-add-ins)
and a [trusted local HTTPS development certificate](https://learn.microsoft.com/en-us/office/dev/add-ins/concepts/requirements-for-running-office-add-ins).
The add-in requires WordApi 1.3 for [range location comparison](https://learn.microsoft.com/en-us/javascript/api/word/word.range?view=word-js-1.3-hidden-document).
The native binary provides local assets and the connector; this is not a COM/VSTO installer, auto-deployed ribbon, or a change to Office trust policy.

On a supported Windows Word desktop installation, use a disposable document and synthetic local library, not an existing manuscript:

1. Confirm the manifest opens the local HTTPS task pane, Connect reports the selected native backend, and an empty/incorrect bearer token is rejected. Search for two synthetic items with distinct authors and years.
2. Insert one cluster with both items, e.g. Jane Doe (2024) page 42 and Alice Other (2023) chapter 7; use a Unicode prefix and suffix. Verify both actual locators and exact affixes appear, with no changes to neighboring document text. Create the bibliography and refresh twice; there should be one bibliography and one citation control, not duplicates.
3. Save the document, close and reopen Word, reconnect, select inside that citation and Edit. Reverse the references, change each locator independently, and apply. The same stable `lit:cite:<id>` tag must survive; compare the control count, citation text and bibliography before and after. Change CSL style/locale and repeat Refresh without inserting another field. Word numeric control IDs are checked during updates; durable identity is the tag.
4. Delete one referenced item from the disposable local library. Refresh must fail without modifying the linked citation or bibliography; Edit should display the unresolved stable ID rather than substitute it. Explicitly remove the unavailable reference in the draft, then Apply. Verify the remaining reference renders correctly.
5. Test selection outside a collapsed body cursor, nested controls and a deliberately moved selection while a render is pending. Unsupported insertion/changes must be rejected without automatic replacement. Unlink one citation only after explicit selection; its rendered text remains, while other linked controls keep their stable tags.
6. Confirm unrelated document content and native library unit revisions are unchanged by citation generation. Inspect the saved DOCX (ZIP) for stable tags and that the connector token is absent. Record Word version/build, OS, add-in loading and save/reopen behavior, exact inputs, output screenshots, and any Office error.

The automated Node fixture and authenticated local Rust HTTP tests cannot prove actual Word WebView, sideloading, certificate trust, Word formatting, or document save/reopen behavior. Those remain a separate Windows desktop acceptance gate.
