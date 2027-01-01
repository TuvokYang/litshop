# PTC reviewed broker domain fixture: actual acceptance

The independent `feature/ptc-executable-runtime` checkpoint
`534cd55bac13a2c6ed57cb12164e399e078024ca` (tree
`4ca7101193dd4497d9162131166b645606161072`) adds only a Unix test module
and its `cfg(all(test, unix))` declaration. No production execution path,
compiler invocation, UI, registration, or permission changes are included.

Actual Linux locked test acceptance: the five
`study_ptc_runtime::domain_fixture::` tests passed **5/5** in 2.69 seconds,
and passed again **5/5** in 0.86 seconds on the final combined test
checkpoint `205d78c717b41d2533cdce46f1c24076233decfb` (tree
`8fd0477c335da0338a7f5b8aeb6ac91b58042226`, locked Research build
2 minutes 7 seconds). The combined checkout retains exact original fixture
and module blobs `5a7594189f0e65b6cd98af16198f5deef0b9fb4b` and
`a780c90f1d5cb4f7eb87b6c699bb896328a88d99`.

The fixture uses a freshly generated real library and StudyProject, an actual
owner-reviewed StudyToolReview/ResearchSessionLease, the production Broker
framing, sequence and watchdog logic, and a native UnixStream pair. The
synthetic Rust test peer consumes real frames, receives the actual scoped
project read, and observes pipe shutdown. The tests also exercise:

- foreign project, absent dependency, revoked lease, inactive turn, and
  registered numeric opening input refused before opening the pipe;
- sensitive child arguments and unregistered dependency calls refused before
  the real dispatcher (zero dispatch attempts);
- an actual reviewed project result containing a registered synthetic marker
  withheld before the broker response; and registered numeric terminal JSON
  withheld before final release;
- revocation of the same actual lease causally after its genuine read reply
  and before terminal release, with actual pipe shutdown.

ResultGuard checks at these edges are an explicit **test-only composition
witness** for the future adapter, not evidence that production
`invoke_checked` already implements those guard hooks. The existing
production admission remains **Unavailable**. No TS/Python interpreter,
compiled artifact, plugin code, external worker, commercial provider or
secret access occurs in these tests. Independent fixed-worker filesystem
containment, native process-tree termination, live isolated pipe admission,
and the production registration/guard integration remain missing. A
successful fixture or MXC diagnostic must not unlock execution, fall back to
an ordinary interpreter, or grant new host authority.

Reproduce on an ordinary canonical writable Linux test filesystem:

```sh
cargo test --locked --offline -p litshop-research --lib study_ptc_runtime::domain_fixture:: -- --test-threads=1 --nocapture
```

The isolated fixture needs no PTC compiler/runtime environment variables,
provider credentials, network, sandbox permission changes, or real user
library. Its acceptance is not native Windows runtime acceptance.
