# Native scheduled grant fixture acceptance

The scheduled grant UI test uses an explicit Native transport and the exact
canonical path of its already-running test executable. Nothing launches that
binary as an Agent. This is a fixture correction, not a production approval
policy, profile permission or transport change.

The default Both transport intentionally requires a real current observed
capability witness. The original synthetic profile had no witness and
correctly exposed no selectable tools. Its subsequent checks explicitly
expected NativeRead and NativeWrite; `87d8071` makes that fixture premise
explicit. The actual next execution reached `scheduled_xml` -> profile review
and correctly rejected the nonexistent synthetic agent.exe; `a2ad6fb` supplies
the existing canonical test executable for the same normal review/hash.
The selected references, project scope, write/literature separation, exact
profile ceiling and final unsupported XML selection checks are unchanged.

Verified normally merged Linux GUI candidate
`adecc18a2519c40af2ee68dfcdea26a9465b19bd` (tree
`292da7fcbb9c5957b919baf51bc11a8525bd8c69`):
locked build completed in 1m10s; actual
`agent_ui::study_scheduler_ui::tests::scheduled_grant_selection_is_empty_by_default_and_cannot_exceed_ceiling`
**1/1 passed** in 16.95s. Full default GUI suite: **425 passed, 0 failed,
10 ignored** in 56.64s. No new production transport grant or real provider
launch, no Windows physical acceptance and no dev publish implied.
