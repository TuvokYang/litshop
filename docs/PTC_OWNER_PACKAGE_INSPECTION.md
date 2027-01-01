# Owner inspection of research PTC packages

This feature exposes one read-only inspection in the existing research
tool-plugin settings dialog. Existing declarative recipe selection and
future-session pins continue unchanged. This is **not** registration,
compilation, diagnostic-log creation, execution, migration or a new tool
grant.

An owner explicitly supplies a portable `ptc_*` tool ID, not a root or
arbitrary path. The current research selection and library, physical
workspace binding, existing workspace/tmp proof, and exact outer
`.agents/tools/<id>` package are checked. The workspace is reviewed for
read-only access; it is not created or prepared by inspection. Bounded
outer name observation rejects ambiguous case/same-name JSON candidates,
and the existing legacy inner collision check remains. The exact manifest
and entry are read by the existing confined package reader; selected bytes,
scope and currentness are rechecked before yielding the observation.

The local owner can see the complete bounded decoded manifest, language,
authored version, relative manifest and entry names, and the exact
manifest/source/package commitments. The intended
`.agents/tools/<id>/log/compile.log` is explicitly labeled a *planned path*,
not a discovered log or a compile receipt. Neither source bodies nor log
contents, absolute device locations or raw failures are displayed. The
current managed disclosure guard checks the full raw and decoded package
inputs and the displayed metadata at observation, with a further
disclosure check at GUI release/render. No authorization is obtained from
this metadata. The dialog labels it a snapshot, not a continuing proof of
current disk contents; inspect again after edits.

The existing outer compiler/runtime precondition remains unavailable. No
managed compiler identity or separately reviewed executable worker is
invented, no provider/network/process is started, and there is no
executable enable button. An unavailable or invalid package is reported as
a bounded typed status (current scope, workspace, scratch, absent/unsafe
package, ambiguous names, legacy conflict, invalid contents, disclosure
withheld or changed observation); raw exceptions are never displayed.

## Source acceptance plan

On a canonical writable Linux local filesystem:

`cargo check --locked --offline -p litshop-research -p litshop-gui --tests -j1`

Run the Research lib `study_ptc_compiler::outer_package::tests::`
filter (six tests including both new real-filesystem fixtures), with
fresh isolated configuration/temp. Also run previous outer migration and
owner compile-preview fixtures, existing declarative PTC recipe/pin
regressions, and GPUI
`agent_ui::ptc_tools_ui::owner_package_inspection_tests::`.
The two new fixtures verify exact decoded manifest and no log/source
mutation, revoked disclosure and invalid-ID refusal, missing/ambiguous/
invalid package distinctions. These are source additions pending actual
linked tests; physical desktop interaction, compiler execution, and
executable tool activation are not claimed. 
