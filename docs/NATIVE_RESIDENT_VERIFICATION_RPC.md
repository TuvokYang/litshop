# Native resident verification owner RPC

This private stdio lane is additive to the existing one-project native Research
owner. Tags 162/163 and the separate native host review capability do not give
ordinary browser, progress, or HTTP clients a live writer. The same
`StudyRunner` owns the coordinator and the persistent Verifier. There is no
separate scheduler, subprocess launcher, or direct model-supplied source
response in RPC.

## Owner operations

- **View (162):** exact selected research ID/generation, fresh Coordinator
  epoch, eligible standalone delegated Verifier choices, current resident
  attempt and observed actor, scoped reference choices (paged; up to 4096 in
  the project), and bounded claim-history summary. An opaque view is valid for
  a single control request. Eligible metadata does not claim a reviewed
  manifest hash; an actually reviewed association includes its manifest hash.
- **Control (163):** launch, renew the same task, attach reviewed DOI connector,
  select local-only, queue claim, cancel pending claim, stop exact attempt.
  Launch and renewal independently review the chosen references (at most 256),
  exact task revision and live Coordinator epoch. Launch also displays the
  actual reviewed executable, arguments, names of permitted environment
  references, route and bounded prompt. Profile credentials are off unless
  separately opted in; new provider login challenges are not authenticated.
- **Separate connector review:** only Crossref or DataCite, the actual fixed
  route summary and exact canonical approved DOI list. No fallback provider,
  arbitrary URL, file, title, author, key or local path is sent to that
  connector. Empty DOI set results in no query; local-only produces no
  official-source proof. Bibliographic metadata is not proof of the article
  contents or scientific validity.
- **Separate claim review:** exact attached reference and manifest, attachment
  version/hash, UTF-8 byte range or one-based PDF page and normalized fixed
  rectangle, exact owner-selected excerpt, and claim/hash. Before disclosure,
  core re-reads the actual original and checks the excerpt digest. A historical
  locator is not authorization to read or re-send its content. Pending claims
  may be cancelled by exact current actor and journal revision only.
- **Stop:** acknowledges the reviewed stop request, not completion. Opening,
  active, blocked, stopping, startup failure, and stopped are distinct. A live
  actor is never reconstructed from a persisted receipt. A second resident
  launch is not admitted while the prior actor is still reaping.

The daemon reverse request hashes the exact control request and the typed
preview (with its own digest cleared). The native host independently validates
both digests, asks for explicit approval and returns the exact review ID and
digests. The daemon rechecks the current scope/actor and the core's nonforgeable
review before applying it. A changed or unreviewed result is rejected; an
uncertain postcommit outcome requires inspection, not automatic replay.

Error codes: unavailable -32164; stale view/actor/scope -32165; denied review
-32166; outcome uncertain -32167; invalid fields -32602; frame too large
-32004. No raw provider errors or claim excerpts enter ordinary logs.

Tag 86 is an independent **read-only** evidence projection. It exposes
retained reference evidence and assessed or unassessed claim records (including
actual observed turn when recorded), not a live actor, provider secrets, raw
excerpt, or any ability to launch, retry, or disclose.

The integration fixtures use actual local synthetic ACP processes through the
native owner daemon, a no-DOI library (therefore no external registry query),
and the actual original excerpt. Source tests cover denial/forged reverse,
single resident actor, local-only and explicitly approved empty DOI source
edge, claim assessment, exact stop/reap, same-task renewal, stale epoch, and
ordinary held evidence read. Running them requires a verified local filesystem
and the separately built exact daemon. Commercial provider and Windows
physical acceptance are separate.
