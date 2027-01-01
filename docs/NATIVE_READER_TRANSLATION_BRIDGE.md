# Native reader Translator selection bridge

Independent source `4d1102b0a63fa307ca3594a94d8663eeae88e4d1`,
tree `b84e6d1b95b1dd4e0419b326b04d7f07e4802cbd`, based on Alpha85.
Closed-protocol repair `26c85ea86a4f350eaf6fa2739408656f78d5266f`,
tree `fd922f081ce7074928a364228692573e5a92514a`.

The native owner captures only a completed current ordinary PDF or rendered
publication selection from the existing reader. Root and retained owner
identity, scope and epoch, PDF open serial/selection token/page or publication
view/render epoch/page/offset/block, plus exact source/anchor/selected text
remain native. They are not synthesized from the page's data.
The page snapshot contains only availability and an opaque single-use alias.
A closed native intent may open the original Translation owner modal, not
specify selected text, attachment/source/path, target language, profile,
approval, provider, upload or tool access. The native owner independently
rechecks the actual visible selection immediately before opening. Stale
scope, owner, text, open serial, selection epoch and navigation fail closed.
A used alias cannot be replayed or silently regenerated from the same
unchanged selection. A disabled/retained/comparison/source-mode/undecoded
selection is not reinterpreted as a new document selection.

The original native Translation dialog still owns language/model choices,
reviewed launch and prompt, translation cache, storage and one-shot worker
retirement. The persistent Reader Assistant and Quick Assistant are separate
roles and are not invoked by this bridge. It does not add full-document
context or upload any PDF. The independent whole-document size/context/File
API policy is not altered here. Successful adapter consumption only opens the
actual native dialog; it is not model admission or a saved translation.

## Corrected-source acceptance

The original combined build exposed a real Serde internally-tagged unit
command issue: an unknown inner field could be ignored. The repaired typed
closed command struct rejects unknown fields and raw duplicate JSON keys
without changing the legitimate `{"kind":"open-translation"}` wire.
The original negative tests were not weakened.

Root local normal-merge candidate
`b85979763f5179dda5076df9309cf488b277222b`,
tree `ec37c63de7049f1afee6938989ca77267b537577`,
locked native GUI test binary built in 1m12s
(`canonical-native-action-final-test.log`).

* Repaired `native_reader_translation_bridge::tests`: 2/2 passed.
  The gate tests exercise exact closed intent, duplicate raw fields and
  one-use/foreign/stale selections. These are not provider invocations.
* `publication_ui::reader_selection_tests::native_translation_selection_retains_exact_rendered_text_and_view_epoch`:
  1/1 passed using an actual local Markdown rendered fixture, exact selected
  UTF-8 text and original-file invariance, with stale/dragging/source-mode
  exclusions. It is not a physical mouse or WebView test.

## Actual existing Translator runtime regression

The original `litshop-research --test reader_assistant_runtime` test
`actual_reading_assistant_translation_cache_conversation_and_cancel
--ignored --exact` ran with isolated local fixture configuration and
temporary directories. The locked build finished in 3m14s and the actual
test passed 1/1 in 1.78s (`native-translation-runtime-real-test.log`).
It uses a controlled local ACP peer and real library/cache/conversation and
cancellation behavior; no commercial provider, private user data or real
credential is used. The actual source/test blob IDs are unchanged between the
GUI candidate above and the later local composite
`2753e76d65e8abe0f3ed7ec3b82ffcc08a9e80ce`:
runtime `8ba5653113c122e2fed25a8cd6da4e3120dd05c4`,
test `7599940472ecea86b9872c48e706f1c36258c141`.

Four focused entries passed (two corrected gate tests, one real rendered
publication fixture, one original actual runtime regression). Actual native
host gesture routing/modal mounting and physical Windows GUI remain separate
acceptance. Windows product native linking is not claimed: the current
environment lacks MSVC `lib.exe`. Linux metadata with inactive Wry does not
establish physical WebView2 readiness. No dev/main release is asserted.
