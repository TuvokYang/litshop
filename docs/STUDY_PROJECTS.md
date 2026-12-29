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

`task-finish` records explicitly owner-supplied results against an eligible, exact task. It neither starts an Agent nor runs a program. There is a real claim/running/completion engine for the later Agent scheduler adapter; external execution and the GPUI scheduling board are not yet exposed.

## Native tool authority

The literature tools are now driven by one typed registry, canonical schema, exact reviewed selection and existing direct Core dispatcher. Native ACP and explicit XML use the same lease; raw incoming JSON rejects duplicate decoded properties. No MCP service is used for these tools.

A separate read-only project provider implements `get_study_project`, `list_study_references`, and `get_study_reference` with exact reviewed project snapshot, bounded paginated results, expiry/revocation and stale generation checks. These three provider functions are not yet offered through the desktop ACP launch dialog/profile. Project selection alone never grants tool access. Connecting them to the native ACP/XML consent workflow is a subsequent milestone.

The independent Linux workspace provider implements reviewed relative-path list/read, atomic write with expected content hashes, create-directory, recoverable delete/overwrite history and restoration. It rejects unsafe roots, traversal and links, and fails closed on unsupported platforms. Windows safe workspace I/O is not implemented; normal project metadata storage and task journal have separate Windows code paths. Workspace file tools, command execution, MXC sandbox, policy/network grants and automatic Agent DAG dispatch are not yet exposed through the desktop Agent. No command execution or OS sandbox is implied by this checkpoint.
