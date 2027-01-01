# Compact action label contract

The resource dictionary carries heterogeneous strings: labels, complete
tooltips, messages, placeholders, scopes, proper names and status values.
Only actual compact action consumers need two Chinese characters and one
English word. The explicit action-label inventory keeps qualified scope,
destructive/confirmation distinctions, proper names and icon tooltips exact.
All locale keys must still match and both fields remain nonempty. The
source guard inventories direct literal action/detail and visible label
consumers; indirect keys are reviewed explicitly in the inventory. Adding
another compact action requires classifying it.

## Verification

Root integration commit `adecc18a2519c40af2ee68dfcdea26a9465b19bd`
(tree `292da7fcbb9c5957b919baf51bc11a8525bd8c69`) included the source
checkpoint `8fa8738122ac2f2006fdd30b5db0d39c44d04cd4`. The locked Linux
GUI build passed in 1m10s; `i18n::tests` passed 8/8 including the new action
inventory test and all existing exact special-label checks. Full integrated
Linux GUI suite: 425 passed, 0 failed, 10 ignored, 56.64s. This is not a
physical Windows visual/runtime acceptance claim.
