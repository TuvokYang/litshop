# Executable PTC runtime checkpoint

The compiler reads a selected package at `.agents/tools/ptc_<name>/`.
Each package has `manifest.json`, either `index.ts` **or** `main.py`, and
a `log/` subdirectory for redacted, bounded `compile.log` and `execution.log`.
`tests/` is optional source material, not something silently executed on load.
Neither compiling nor editing a program registers a callable tool.

The executable worker protocol is a dedicated, non-ACP pipe. A host starts a
fresh isolated worker with only fixed bootstrap code and the checked artifact,
never a workspace path, shell command, environment credential or model profile.
The initial line contains the input object. The worker sends sequential
`call` frames, receives corresponding `result` frames, and finishes with one
`done` or `fail`. TS exposes `await ctx.call(name,args)`; Python exposes
`ctx.call(name,args)`. These are **not** capability grants. The broker
requires the intersection of declared dependencies, reviewed task tools and
the first-version local-read subset. Host calls use the existing guarded
research dispatcher. A program cannot call another PTC, grant itself tools,
perform a write, or open an external service through this version of the bridge.
Ordinary native or XML tool registration must not advertise executable PTC
when `study_ptc_runtime::admission()` is unavailable.

The broker bounds line size (32 KiB), aggregate wire data (128 KiB), host
calls (8), and lifetime (10 s). It rejects duplicate JSON fields, unknown
fields, sequence gaps/replays and expired or revoked turns. Normal completion,
worker disconnect and cancellation all tear down the worker. The OS backend
must guarantee kill-tree closes all pipes; the protocol is not an OS sandbox.

**Availability:** the checked guest bootstrap and Rust broker exist for both
languages, but there is no approved OS launcher for research-authored PTC
in this checkpoint. Linux/Windows invocation therefore rejects before
running project code. No environment switch enables a raw Node or Python
fallback. The old bounded declarative recipe runner is unaffected.
