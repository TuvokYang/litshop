# Native reader assistant and Angular ownership

The private Angular workbench now issues the existing, exact-document open
request. On an admitted document Open, the physical native WebView yields to
the actual GPUI reader. Its owner intentionally conceals the full-viewport
WebView while a PDF, publication or editable text reader exists
(`native_webview_owner.rs::native_webview_input`). Consequently the ordinary
Angular workbench does not possess the current selected passage or native
selection identity.

The active PDF and rendered-publication selection controls use the common
`NativeReaderAssistantHandoff`: exact root, library-open identity, native
reader view, navigation/selection token, typed source, anchor and text; one
user click consumes an actual native receipt. The existing
`NativeReaderTranslationBridge` consumes its opaque selected-reader offer
before entering this same native handoff. It admits only the one-shot
Translator dialog, not a model request or completion. Conversation opens the
separate, document-bound persistent reader assistant. Summary remains an
independent role use. The existing dialog owns the configured role, guarded
launch and prompt state, translation cache, actual response and record
persistence. Translation has no chat input and does not select a model
repeatedly. Conversation history stays tied to the exact literature source.

The general movable Quick Assistant is a different worker and session. Its
existing Angular mount requires an already-reviewed `QuickAssistantHost`.
The GPUI `NativeQuickAssistantBridge` has a different exact native wire and
is not registered as a physical WebView ingress. It cannot be used to
fabricate a document assistant or infer an active reader selection.

A real Angular reader/assistant replacement requires a separately attached
native reader/dialog owner surface (or verified physical handoff) carrying
only the already-reviewed exact reader selection. Its read/result events,
one-shot request, persistent document conversation and owner-retirement
receipts must be wired to the actual reader dialog/worker, with no generic
IPC, provider credential, raw path or browser-supplied selected text. Until
that physical owner replacement is wired and tested, keep the functional
GPUI reader and its assistant/translation surfaces. An Angular preview-only
button or a mock translation result is not evidence of that integration.
