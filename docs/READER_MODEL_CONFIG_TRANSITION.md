# Reader model/configuration transition

Owner-approved fresh same-document generation, not a mutation of the saved
model identity or a resume of an older ACP process. Existing ordinary
same-key continuation and translation cache remain unchanged. The original
selection, complete retained pairs, source bytes, document context, profile
role/launch, actual reported configuration, and each outgoing prompt are
still reviewed and fenced by the existing tool-free Reader lane.

## Native caller contract

1. Close/reap the old actual Reader actor when switching configuration.
   `ReaderAssistantLaunch::prepare(... explicit destination model ...)`
   followed by `prepare_model_transition(reader, saved_record, guard)`
   captures the exact current selected record and reviewable new profile.
   The caller must explicitly accept this new generation using
   `ReaderModelTransitionLaunchReview::approve`, then the existing native
   launch approval and source lease in `ReaderAssistantRuntime::open`.
   This is a new physical actor, no remote ID load/resume. No send happens
   at this stage. An unchanged exact old base/legacy key uses ordinary
   continuation, not a new generation; a transitioned record with the same
   base may only advance when its actual accepted configuration changes.
   Same selected active local conversation blocks transition
   until it really reaps. Separately owned hosts are not globally stopped;
   the exact predecessor record CAS prevents silent concurrent replacement.
2. The first `prepare_request` on the fresh Ready actor checks the actual
   accepted named destination model, saved choices, reported options and
   current source. It carries one exact `ReaderCacheNoticeStamp` (local
   actor UUID, actual config revision, opaque accepted-profile/actual-
   model/options/route fingerprint) compatible with the independent
   `model_catalog::reader_maintenance::ConfigWarning` API. Fingerprint
   excludes document/prompt policy, actor ID/revision and counters.
   The owning native UI should feed accepted stamps to the shared local
   warning latch, only mark shown after actual display, and explicitly
   confirm an initial warning when transitioning an old history whose
   accepted historic stamp was not recorded. For the same config already
   acknowledged, do not display another warning merely because the actor
   was replaced. Call the move-only review's
   `acknowledge_model_transition_notice(exact_stamp)` only after that
   exact native display (or the latch proves it is already acknowledged).
   This is a trusted native API, not a new authorization capability.
3. Separately show the actual complete old dialogue, new question,
   selection/document data and reported actual configuration (existing
   `outgoing_prompt` / `reviewed_history_configuration`). Only actual
   owner acceptance through `submit(review, true)` sends anything.
   Ordinary submit on a transition review without the exact configuration
   notice acknowledgement is denied. Config drift, modified source, changed
   saved record, denied review, and late/stale/duplicate reviews cannot
   regain authority. Existing exact actor/epoch/config and final writer
   disclosure guards remain in use. No automatic send/retry, cache
   maintenance call, or added model/tool/network permission.
4. A real Completed first response has
   `ReaderPoll.model_transition = Some(Candidate(record))`. Use **that**
   stable candidate in the existing sole writer, not an unrelated new
   record constructed from the terminal. If the bounded record cannot be
   constructed the provider response may still be completed, but
   `RecordUnavailable` means it cannot be saved as this generation.
   Candidate creation does not itself write. Explicit save must pass the
   exact original current predecessor CAS and source rehash. Uncertain
   writer completion is reconciled by reading the exact stable ID/body,
   not creating another generation. Before a second turn in the same
   physical actor the saved new record must be read back and reverified at
   worker release; if that continuation fails, retire the actor. On later
   same-config reopen of a transitioned record verify the recorded actual
   accepted configuration fingerprint before replaying quoted history.
   Repeat the complete prompt review for every actual send as before.

## Existing native Reader entrance

The confirmed Reader modal/history layout is retained. Use the existing
saved-history **Continue dialogue** action, select the saved profile and
submit a new question. A changed exact profile/context selects a new
generation at the existing launch review; same identity selects ordinary
continuation. A physical reported config mismatch discovered on a fresh
reopening closes that actor without sending. Only a subsequent explicit
owner action may prepare the new generation (exact saved record/profile
witness); no hidden fallback or replay. Configuration changes while an
older live actor is pinned still retire that actor on the existing fence.
After actual reap the profile list refreshes, and a new native launch uses
only the latest successfully saved local conversation record. The current
history and composer widths, footer actions and right-hand history
navigation are unchanged. The history shows a neutral generation boundary
between actual completed pairs, not invented historical model names.

The existing prompt review shows a single nonblocking cache advisory only
when the shared actual-configuration warning policy has a pending notice
(or a cold historical transition has no prior accepted stamp). Owner
approval of the exact model launch and outbound question/history remains
separate. The warning is not a second permission dialog. It remains pending
through Ready, a refused/cancelled-before-send prompt, or local queueing.
Only actual guarded text for the exact physical request or its verified
Completed terminal clears the matching local pending notice. Reopening
the same accepted configuration without an intervening change does not
warn again. Actual provider cache hit, billing and token behavior are
not inferred. A changed config stamp that is unidentifiable is not
fabricated. Rules/settings global reminder remains separate.

The existing automatic completed-reply save consumes the exact
`ReaderPoll.model_transition` candidate, independently verifies the
prior visible local record and terminal pair, and never falls back to
unlinked data if the candidate is unavailable. The old history is
unchanged. Save retry retains the same stable receipt. A first successful
new-generation save updates the local thread only after the sole writer
acknowledges it. No new browser/settings control or permission is exposed.
This source has not yet undergone actual native UI/build acceptance.

## Logical history and storage

* Old model generation is immutable; new generation uses a new UUID and
  record revision 1. Whole exact prior prefix is copied once, bounded by
  existing transcript/wire/message limits, then the first real new pair
  appended. The original prefix remains independently viewable even if
  an active predecessor is later deleted. Each bounded transition receipt
  binds exact previous ID/revision/model key, whole previous record SHA,
  prefix count/SHA, destination UUID/base model key and accepted config
  fingerprint. Reconstruct and verify every prior generation from the
  retained prefix rather than guess historical model names. Old key is
  never overwritten. UI can use `model_transitions()` to display the
  actual generation boundaries; hashes are content commitments, not
  signatures/proof of remote provider behavior.
* New model key derives from the existing base key plus reported accepted
  configuration fingerprint. Base key includes saved profile revision,
  explicitly chosen model, prompt policy/context. This distinguishes changed
  accepted configurations, including distinct reported options. Prior
  unreported provider defaults are not proved, and an old opaque key
  mismatch may be policy/context change rather than a known model name.
  Translation remains one-shot and retains its exact existing cache lookup;
  no old translation is relabelled for a new configuration.
* Existing records omit additive fields entirely; old bytes and cache keys
  unaffected. Sole-writer new generation admission rechecks active prior
  record precisely, physically rehashes bounded original on new generation
  and transitioned appends, and keeps every retained pair immutable. Current new-model lineage survives ordinary .lit roundtrip
  without raw config/path/credential. Duplicate-unit remap of a transitioned
  lineage is explicitly refused until exact provenance remap is supported,
  rather than silently rebinding signed-looking predecessor hashes.

## Controlled source fixtures

Core: `reader_model_transition_exact_predecessor_append_reopen_and_archive`
and `reader_model_transition_refuses_changed_live_predecessor_and_selection`.
Research ignored actual controlled peer:
`actual_reader_model_transition_fresh_actor_notice_exact_history_and_saved_generation`.
Run targeted locked local tests with isolated canonical XDG_CONFIG_HOME and
TMPDIR, no real provider/account. Existing Reader configuration-drift,
one-shot/cache, document-context and queued-writer tests remain regression
requirements. These sources have not been Rust-compiled/run by the author.
