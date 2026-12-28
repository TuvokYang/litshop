# Wave19: bounded operation-private verified ciphertext scratch
No remote format/authority/reclaim change. Ordinary resolver/writer and
per-source strict DELETE proof still use the existing full validation
paths. Read-only retention inspection previously made repeated whole
container GETs after separate legacy-target and origin/history walks;
the same whole ciphertext was authenticated repeatedly. The Wave18
same-provider proof measured 355.76MB GET responses even though the four
legacy targets contain 115,355,135B total. Four exact target lengths
39,846,081 / 33,554,472 / 20,982,882 / 20,971,700B had 3/2/5/3 GETs.
This is the target of the new optimization.

Within one immutable map snapshot, retention's existing two-entry
memory cache and complete legacy/bundle checks share a single
resolver. Only after complete strong ETag, exact length, whole
ciphertext digest and required bundle-origin slice digest proof may a
physical ciphertext be appended to optional private scratch. All
legacy records still undergo individual ciphertext digest and AEAD/AAD
checks. Repeated historical reads use exact checked offset/length and
original ciphertext SHA, and existing independent chunk AAD/plaintext
digest and complete file SHA validation. Whole target proof is not
replaced by HTTP Range or by a validator. Final fresh strong ETag+length
HEAD of every retained current target detects drift after full read,
in addition to existing authenticated head/catalog guards.

A live archive proof separately authenticates each complete outer pack
and all source ciphertext/AAD and plaintext digests before writing
the pack's inner ciphertext bytes to scratch. Each requested archived
root/page exact ciphertext digest is checked again, and the existing
independent map/page AAD+plaintext SHA validation remains. The complete
live archive index and every pack receive final fresh ETag/length HEAD.
Outer archive AEAD is monolithic: no partial HTTP Range shortcut.

Each scratch store has fixed 128MiB maximum, two together ≤256MiB.
Private anonymous tempfile handle, no reopen by path, no native
plaintext, no durable receipts, and no cross-operation reuse. Optional
scratch creation/append error disables further writes and falls back to
ordinary full remote reads; previously authenticated slots remain
bounded. No slot is published before complete write, and no attempts to
clean arbitrary paths. Read failure or wrong local digest fails proof
closed. Fresh operation re-verifies remote full targets. Memory retains
the previous two 64MiB bounded resolver containers plus existing bounded
current slice/archive working buffers; scratch is not a RAM cache.
A malicious same-ETag corruption present at read fails full digest; a
provider deliberately changing bytes after the authenticated read and
lying about its validator cannot be made atomic by HEAD. All later
operations re-authenticate, and reviewed deletion retains independent
fresh per-source full validation, leases and intent journals. This
read-only proof is not a deletion authorization.
