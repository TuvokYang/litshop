# Research projects and task plans

Research projects are independent local objects. Open **Research → Projects** in the desktop workbench (not a third primary mode). Create/select a project, then explicitly attach literature selected in the library. The project retains a citation snapshot (unit UUID, revision, title, DOI, URL, authors, bibliographic fields), not an attachment copy or global object store. Refresh, replace, mark missing and detach preserve all prior reference versions. An unavailable library does not erase the project; owner-only read-only recovery can recover the saved metadata without opening the literature or workspace.

Project metadata uses a bounded checksummed state file and generation-checked, locked atomic publication. Checksums detect corruption, not a hostile local user; an invalid authoritative file fails closed. Workspace and control data are separate subdirectories, and no project root may overlap the literature library.

## Owner CLI

Use an isolated library first. Pass absolute paths (examples use shell variables):

```sh
litshop --library "$LIB" study create "My study" --base "$PROJECTS"
litshop --library "$LIB" study list --base "$PROJECTS"
litshop --library "$LIB" study show "$PROJECT"
litshop --library "$LIB" study link "$PROJECT" --generation 1 "$UNIT_ID" --revision 1
litshop --library "$LIB" study mark-missing "$PROJECT" --generation 2 "$REFERENCE_ID"
litshop --library "$LIB" study recover "$PROJECT"
litshop --library "$LIB" study tool-catalog
```

Use the exact returned generation and revision, never assume the example numbers. The recovery command reads the existing saved project snapshot, not recovered documents; it does not rewrite project or library state.

## Shared task plan

The task journal is a local, independent SQLite transaction store: an append-only hash-chained history and replayable task projection, per-study exclusive owner lock, deterministic dependency ordering, cycle rejection, bounded concurrency, exact task revision and unique attempt token. Reopening a previously interrupted owner marks abandoned active attempts as interrupted, not successful or automatically rerun. Invalidation does not delete tasks or history. Failed or invalidated prerequisites prevent downstream dispatch; superseded output remains retained.

```sh
litshop --library "$LIB" study schedule-init "$PROJECT" --goal "Investigate a question"
litshop --library "$LIB" study task-add "$PROJECT" "Read sources" --prompt "Identify evidence"
litshop --library "$LIB" study task-add "$PROJECT" "Synthesize" --prompt "Compare evidence" --depends-on "$FIRST_TASK"
litshop --library "$LIB" study tasks "$PROJECT"
litshop --library "$LIB" study task-finish "$PROJECT" "$FIRST_TASK" --revision "$TASK_REVISION" --output "Owner's result"
litshop --library "$LIB" study task-history "$PROJECT" --after 0 --limit 100
```

`task-finish` records explicitly owner-supplied results against an eligible, exact task. It neither starts an Agent nor runs a program. In the desktop, open a selected project and choose **Tasks**. Add a task, choose its predecessors and optionally its parent, then review an exact ready revision with an Agent profile. The approval shows the command, route, options, task prompt and any predecessor output included in the prompt. Only separately approved ready tasks run; the shared journal records each attempt before launch, and a cancelled or completed attempt is finalized only after its owned ACP worker exits. The board offers bounded concurrency (1, 2 or 4), retry, invalidation and history. The CLI remains an owner-only manual path.

Scheduled agents default to no tools. For a ready task, choose **Tools** to explicitly select a fresh per-attempt catalog limited to the reviewed profile, exact project version, selected active literature references and separately reviewed managed workspace. The scheduler supports native ACP project/literature reads and workspace tools, not literature writes or automatic XML execution. Each workspace mutation requires a separate owner review. Stale project, task or dependency authority interrupts the attempt and fences results. Direct ACP filesystem/terminal capabilities and MCP servers remain disabled. The disposable working directory and advisory proxy are not an OS sandbox; trusted external executables can still act with their OS permissions. Authentication needs explicit review. Real paid provider sessions and native Windows UI remain separate acceptance gates.

## Native tool authority

The literature tools are now driven by one typed registry, canonical schema, exact reviewed selection and existing direct Core dispatcher. Native ACP and explicit XML use the same lease; raw incoming JSON rejects duplicate decoded properties. No MCP service is used for these tools.

A separate read-only project provider implements `get_study_project`, `list_study_references`, and `get_study_reference` with exact reviewed project snapshot, bounded paginated results, expiry/revocation and stale generation checks. These three tools can be enabled independently in an Agent profile (off by default, including existing profiles). In a fresh research conversation, bind the selected project explicitly and review the exact scope, tool schemas and data permitted by that grant. Project metadata-only authority has no live literature authority; combined scopes intersect the reviewed literature selection with active project references. Retained missing or detached references provide only reviewed bibliographic history, never implicit library access. Project changes, context changes or revocation invalidate the session authority. Native ACP and strict reviewed XML share the same dispatcher; no MCP service is involved.

The independent Linux workspace provider implements reviewed relative-path list/read, atomic write with expected content hashes, create-directory, recoverable delete/overwrite history and restoration. It rejects unsafe roots, traversal and links, and fails closed on unsupported platforms. The Windows backend uses pinned directory handles and handle-relative NTFS access; it refuses reparse points, hardlinks, alternate streams, nonprivate ACLs, unsupported volumes and non-durable operations. Windows physical execution and filesystem behavior are not yet verified, so it is not native runtime acceptance. An owner can prepare a review bound to the exact project workspace, not its control directory. The Agent now exposes seven independent tools: `list_workspace`, `read_workspace_file`, `create_workspace_directory`, `write_workspace_file`, `delete_workspace_file`, `list_workspace_transactions`, and `restore_workspace_file`. They are off by default, require explicit workspace binding in a fresh project-scoped research conversation or scheduled attempt, and disclose only relative paths and bounded untrusted data. Every mutation requires a separate exact owner review, including expected SHA-256 for replacement/delete/restore, proposed bytes for writes, and retained transaction identity for restoration. The provider supports UTF-8 or canonical base64, bounded pages, reads up to 32 KiB and writes up to 64 KiB. Authority is revoked on stale project, context or cancellation; the final handle-relative mutation checks the transport guard before publication. The root lease is exclusive, so competing workspace-enabled attempts fail closed rather than bypass locking. Metadata-only attempts can run in parallel. Native ACP and explicit reviewed XML use the shared dispatcher for ordinary research; scheduled attempts currently require native ACP. General program execution, enforceable MXC runtime and network authorization are not enabled in the desktop Agent. No arbitrary program-execution or OS-sandbox feature is implied by this checkpoint.
