# Wave17: remote pack target defaults

The user's 64 MiB default piece size remains configurable for ordinary
attachment sync. In Wave17 the four explicit maintenance plan CLI
entrypoints (compact, combined, direct consolidation, ancestry archive)
also default their target to 64 MiB, rather than the historical 32 MiB
target. Smaller values remain accepted. The target is a **wire** ceiling
for metadata maintenance packs, not a mandate to pad or re-upload a
64 MiB object: content length, authenticated framing and AEAD overhead
must fit. HTTP 413 permits adaptive splits at validated record
boundaries; a single record that cannot fit must use an existing
supported separate path, not a partially written published pack.

These are still unit-local immutable copies. No automatic deletion or
new reclaim eligibility follows from increasing a target. Only the
separate already-reviewed old-source reclaim operation, verified
independent offline backup and explicit operator flags can authorize
removing exact duplicated archived originals. Unknown paths, historical
authority, current map targets and Catalog are not eligible.

`（external validation archive） --verify-default-64mib`
omits the four target options to verify the real current CLI emits
64 MiB reviewed plans, validates the physical archive wire ceiling,
then exercises genuine isolated WsgiDAV and before/after independent
historical and source-only recovery. Large aggregate and HTTP 413
adaptive behavior are separate actual provider tests; a small plan
default proof is not a large-data throughput result.
