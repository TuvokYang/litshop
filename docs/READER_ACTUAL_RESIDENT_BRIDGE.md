# Actual Reader host-owned resident bridge

Independent integration of the device SQLite ledger and resident host with
the existing real ReaderAssistantRuntime / ACP SessionManager. No GUI
change, timer, actual paid maintenance, cache-control, auto compaction or
generic resident send/config API. This is a native host entry point to
be wired into the actual owner window after source/fixture acceptance.

## Actual owner adoption and stop

A normal ReaderAssistantRuntime opened by the current modal carries the
window's live flag in its source authority. It cannot be adopted or
revived once that flag is revoked. A separate explicit owner-approved
`ReaderResidentLaunchReview` must be prepared **before** normal reviewed
launch, with the exact physical library identity, unit, original/selected
delta, attachment version/hash, anchor and quoted selection. It calls the
existing reviewed Reader runtime launch, including profile-use lease,
provider executable/model/route review and tool-free session setup.
The only difference is a typed non-modal retained source authority;
it is not a new provider grant or background prompt.

Before transferring actual runtime ownership, the owner obtains an
`ActualReaderAdoptionReview` on the same actual idle Assistant actor,
with an exclusive single-actor runtime, accepted exact config/model,
current physical source and a durably saved complete dialogue. The
existing actual terminal handler captures host-only pair digests for
this explicit launch only: exact turn, durable key, question/answer and
both saved timestamps. Adoption requires every actual admitted turn
was completed/save-eligible, matching the durable record's exact
pairs, retained predecessor prefix and configuration generation.
No unsaved, interrupted, canceled or forged note, other source, stale
actual model/epoch, ordinary modal actor or Translator can transfer.
The logical conversation identity uses the first retained model-lineage
record (not a successor note ID); exact source/selection and physical
library digest remain fixed. This retains cumulative budget scope
across separately reviewed actual generation successors.
The retained prefix digest is an opaque **local** record commitment,
not the provider's cache identity or a token-count proof.

Owner approval recaptures the exact saved original/record/config and
moves the actual ReaderAssistantRuntime into the host-owned actor port.
If admission fails, return the runtime to its original owner instead
of silently dropping its worker or adopting a new actor. Host owns
actual worker and profile lease independent of a view. Attach performs
another bounded exact original/record verification before yielding a
view ticket; detach removes only that ticket. Idle polling uses light
physical-root/manifest/source/saved descriptor observations, no automatic
full-PDF parse or provider prompt. An out-of-band raw edit with unchanged
manifest is checked on full owner reattach, not falsely described as
continuously rehashed. Actual future prompt admission would still
require the ordinary exact source/context/actor checks. Source/config
revocation or failure requests only existing owned-worker shutdown;
capacity stays occupied until actual worker handle joins and the
Reader profile lease is released.

Exact owner Idle Stop checks epoch, model, revision, tool-free reader
scope and actual idle status under the SessionManager State lock that
marks Closing. No new prompt or broad permission is enabled. The
resident host holds and reaps the actual returned worker even if the
projection is unavailable; a status string alone never releases it.
Host teardown closes/joins all owned actors on its dedicated background
owner lane, not a GPUI destructor. No generic resident send method is
exposed; future explicitly reviewed continuation and transcript
persistence need a separate actual owner entry, not raw runtime access.

## Ledger setup and current limitations

A separate move-only `ResidentLedgerSetupReview` uses the exact current
idle resident logical actor and full source proof at preparation/owner
approval. It delegates to the fixed physical device journal's actual
create/reopen review. Existing ledger budget is immutable; creating
one for this already completed Reader must use unknown prior spend,
which blocks all new paid maintenance until actual complete metering/
reconciliation is provided. ACP reported cost hints are not treated
as cumulative invoiced amounts. No automatic open/create/reset, budget
authorization, pricing inference or funded provider contact occurs.

The current modal still constructs ordinary runtimes; this independent
checkpoint intentionally does not change window plumbing. To migrate it,
create the host-owned authority before owner-reviewed launch, keep
initial composer review/actual send/save in the existing owner path,
transfer after exact durable save, and attach/detach only ephemeral
view handles to the background ActualReaderResidentHost. Do not transfer
an old modal-owned actor or keep its window live flag true as a fake
resident. A later user question needs a distinct exact host-owned
continuation/actual record save route (not yet exposed here). Actual
maintenance needs real quota/offer/TTL/billing capability, durable
reservation and fresh real writer grant; no ACP built-in compression
or timer call is inferred.

## Source acceptance

Linux ignored fixture `actual_host_owned_reader_adoption_detach_stop_reap_and_source_fence`
uses a local controlled ACP process and synthetic immutable Markdown,
actual completed turns/records, no provider account or external
network. Ordinary modal actor denied; unsaved record denied; actual
host-owned actor transfers after exact note commit, same actor
attach/detach, stale Stop review rejected, actual physical source tamper
denies reattach, exact owner Stop waits for actual worker reap. Trace
asserts only the two original explicit reading prompts and no hidden
prompt on attach/detach/Stop. Source-only checkpoint: no actual build,
Win device, paid maintenance, or UI lifetime migration yet.
