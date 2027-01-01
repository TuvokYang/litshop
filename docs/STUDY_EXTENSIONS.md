# Research skills and workflows

Litshop ships three authoring skills (skill, workflow, reusable PTC authoring)
and two workflows (publish and verify). The same five stable built-in IDs are
default enabled, with existing owner switches retained. The packaged PTC skill
contains a real declarative recipe example and separate TS/Python Schema 2
source-package drafts; it does not advertise executable tools as callable.
A study extension is reference material, not a tool grant, a script runner,
or permission to perform a step.

Use **Research → study details → Extensions**. Select a scope, inspect a
document, then select enabled/disabled and Apply. Cancel discards drafts.
Local Markdown is off until its exact contents are reviewed at workspace
scope. Disabling a built-in globally excludes it from all studies; workspace
and task switches can narrow an inherited selection, never broaden it.
Changes apply to the next reviewed launch, not a running provider session.

Research workspace conventions (not the literature library):

    .agents/skills/paper-check/SKILL.md
    .agents/workflows/check-evidence.md
    .agents/tools/ptc_project_brief.json
    .agents/tools/ptc_normalize_title_ts/manifest.json
    .agents/tools/ptc_normalize_title_ts/index.ts
    .agents/tools/ptc_normalize_title_py/manifest.json
    .agents/tools/ptc_normalize_title_py/main.py

Skills and workflows are UTF-8 Markdown, one document per entry with an H1
title. Use lowercase slugs with digits and hyphens. Documents are discovered
only through the confined workspace lease; symlinks and unsafe types are not
loaded. No install hook or executable is run by discovery. Per document:
12 KiB; aggregate local discovery: 64 KiB; frozen capability-directory text:
64 KiB. Only names and the description (up to 1024 UTF-8 bytes) go into the
initial directory, not the Markdown body. A body is served through the existing
explicit `load` for the exact live reviewed scope and revision. An over-budget
selection fails explicitly rather than silently truncating.

The owner CLI reads from the same storage as the native inspector:

    litshop study extensions <project> --inspect workspace/skills/paper-check
    litshop study extension-set <project> workspace/skills/paper-check --scope workspace --enabled true --digest <inspected-sha256>
    litshop study extension-set <project> builtin/skills/author-ptc --scope global --enabled false --digest <inspected-sha256>
    litshop study extensions <project> --task <task-id>

Selection and reviewed copies live in a device SQLite database. Editing or
removing a source document does not change a running session. A new session omits a missing or changed workspace resource. Review
the changed file before replacing its pinned version. A new coordinator
session and named-role child attempt seal the selected directory and reviewed
body revisions into the launch review and prompt fingerprint. This does not claim to modify an already-open
ACP provider session or to grant native tools. PTC definitions are loaded by
the separate PTC registry, not parsed or executed from Markdown.

The PTC directory has two distinct formats: only owner-selected v1 declarative
recipes have existing callable registration. Schema 2 executable packages have
an offline compiler/checking service and immutable artifact contract, but no
production compiler/load-to-execution endpoint or accepted execution sandbox.
The built-in authoring skill embeds complete portable templates for both
languages (with no external dependency); see [PTC_COMPILER.md](PTC_COMPILER.md).
A draft is not a checked package, and a check is not execution. Never create
fake compile/execution diagnostics or treat the reference workflows as an
instruction to bypass the unavailable runtime. No built-in skill grants rights
or starts a worker; independent chat is not silently given a research scope.
