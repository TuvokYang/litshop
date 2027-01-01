# Quick Assistant selected material review (native host transport, no UI activation)

Native owner-selected literature/material context is separate from a file tool,
attachment upload, workspace access or sandbox. The new marked, exact tool-free
Quick owner route uses the existing SessionManager. UI @/+ remain disabled in
this checkpoint; no accessible button is claimed before native picker and
owner-consent integration and actual tests.

## Owner selection and review

- **@** selects an existing literature unit at its exact current revision.
  The preview contains only title, creators, date, publication and normalized
  DOI when valid. No abstract, file, notes, original URL, internal IDs,
  attachment paths, result seal or arbitrary metadata is sent.
- **+** selects a literal bounded UTF-8 range of a managed original (unit,
  revision, attachment, version, SHA, byte offsets and exact quote) or a range
  from a separately owner-picked ordinary local text file with the existing
  strict native decoder and physical source proof. No entire document,
  upload, binary, guessed quote, PDF conversion or model-supplied path.
- Up to 8 materials, each proper partial excerpt ≤8 KiB, question ≤16 KiB,
  complete material payload and owner-visible text ≤64 KiB. These are byte
  caps, not fabricated provider-token limits. Selected managed originals are
  fully verified up to 1 MiB and checked against the live guard outside the
  selected range to prevent a partial secret/locator escaping disclosure.
- The preview is typed, and native history uses human-readable source labels,
  not a rendered internal JSON object. Only the actual reviewed new question
  and selected text/bibliography enter the bounded prompt envelope.

## Actual native owner boundary

`QuickAssistantConversation::prepare_material_review` obtains the current
owned Ready actor; a move-only review pins lease/chat/session epoch, actual
profile binding, remote identity digest, observed model/config revision,
completed/admitted counters, fresh review nonce and exact wire/visible
payload. The review itself is not a provider grant. `send_material_review`
requires the exact explicit approved digest, same actual actor, fresh
120-second redemption and actual owner-current callback (native caller must
revoke on view/library switch/close). The consumed review has no Clone/replay.
The same conversation ResultGuard is used at every boundary.

The new private-in-practice host-only SessionManager lane requires a marked
fresh Quick Assistant actor, no workspace, research or independent project
binding, ordinary tool-free lifecycle, and no queue/attachments/compaction/
environment or fallback envelope. For a provider that requires a fixed
initial setup fallback, use the ordinary explicit first text turn before
material review; no material payload silently includes a different frame.

Release proof revalidates selected root/units/unit physical identities,
exact source revision/content, same live disclosure and owner callback outside
State locks before exact queue admission, again before worker journaling,
and again after ACP frame encoding immediately before actual writer queue
admission. The final check also revalidates reviewed executable/route and
actual epoch/config/turn/cancellation. Writer queue admission is not physical
OS pipe transmission or provider receipt. The unavoidable race after final
admission is not described as OS sandbox/protection from arbitrary same-user
mutation. No enabled MXC, file/program/network tools, workspace copy or upload.

Existing Quick archive preflight checks exact physical catalog and actor turn,
then appends the exact approved visible text only on real local worker
admission. Terminal messages originate only in actual provider observations.
A source drift or uncertain append after admission refuses further reuse,
stops/reaps and never retries the same review automatically. An attempted
owner-visible request is not proof that a provider saw it. Plain send remains
the ordinary text-only path, not the material-review admission surface.

## Fixture selectors

`cargo test --locked -p litshop-research --lib quick_assistant_materials::tests::`
for real local source proof tests. In an isolated canonical local config/HOME/
TMPDIR, the ignored fixture
`quick_assistant_lifecycle::tests::actual_quick_material_review_sends_only_selected_and_denies_after_journal_source_drift`
uses a controlled actual Python ACP peer: selected bibliography + literal
excerpt only, no paths/IDs/unselected bytes, exact durable visible answer,
same real actor, stale revision denial before admission, and actual late
source mutation after the immutable second transcript start but before
writer admission. It requires no second provider prompt and no fabricated
assistant answer. No tests were executed in this source checkpoint.
Windows physical behavior, production native picker/consent and further
providers remain unverified.
