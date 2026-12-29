# Inspect task dependencies
`inspect_study_task_dependencies` is an independent, default-off read-only
native/strict XML tool for the existing explicitly reviewed project schedule.
It explains a transitive predecessor graph at a specific task revision and
schedule revision rather than inferring readiness from agent messages. It
does not schedule, recover, complete, retry, edit, delete, or execute tasks.
It never releases task prompts, saved outputs, paths, or credentials.

Required arguments: `id` (canonical task UUID),
`expected_revision`, `expected_schedule_revision`, `offset` (0–4096),
`limit` (1–32). Find both revisions from an independently granted task
list, or a currently reviewed task context. Every page requires exact
revisions; a changed committed journal requires a fresh query. The journal's
verified projection and both current usability and recorded dependency
revision fences are authoritative. The same journal head is checked again
before releasing the result.

Each unique transitive predecessor appears once, in ascending shortest
depth then UUID order. `toward_target` is a shortest-path pointer to the
next closer node (the target itself for direct predecessors); following
these pointers across pages reconstructs one deterministic shortest path
without unbounded per-row path arrays. The separate
`blocking_path_toward_target`/ `blocking_depth` follows only scheduler
unusable-dependency edges, or is null. A `blocking_frontier` node is
reachable along those edges and has no further blocked predecessors.
A previously succeeded task may be unusable because its consumed dependency
revision fence is no longer current. Organizational parent links do not
participate. A node status or readiness is not a scientific verification
or authorization to execute. Follow `next_offset` until null; counts cover
the same exact verified snapshot, not merely the current page.
