# Native WebView owner actions — evidence and boundaries

This independent host-side feature is not a public browser action route. It reuses the existing embedded GPUI AgentWindow navigation and owner handlers, rather than creating a separate scheduler or session manager.

## Actual local acceptance

The normally merged GUI candidate `2753e76d65e8abe0f3ed7ec3b82ffcc08a9e80ce` (tree `26fb1d2d93a797b9265be5ace24ab8ece429d03f`) includes the exact source through `8b45214df5f8823711b95c3a34bb65614d590bc0`. The root's locked GUI test build and local test execution passed **5/5**:

| Selector | Result |
| --- | --- |
| `webview_actions::tests` | 3/3 |
| `native_webview_selection_rechecks_actual_project_task_and_retired_route` | 1/1 (0.20 s) |
| `lightweight_sidebar_load_requires_exact_record_and_presence` | 1/1 (0.10 s) |

The first selection fixture execution failed because it passed a nonexistent scheduler directory to `StudyStore::create`; `8b45214` corrects only that fixture to use the same create-new directory boundary as native initialization. The prior production checks were not relaxed. The subsequent actual fixture passed.

This proves the tested wire admission constraints, one-use revision and retired navigation ticket, actual temporary project/SQLite scheduler task revision and identity rechecks, and actual lightweight independent catalog exact-header/held-presence loading. It does not establish that a physical WebView owner has permitted, rendered, or executed these actions.

## Remaining production integration

The physical owner must retain and validate the native top-level owner cookie, actual window, held physical read scope, exact selected project/catalog row and continuously current route. The host-only selection receives no renderer-supplied path, raw profile or actor credential. Navigation succeeds only as a request and can be retired before asynchronous installation; the gate must observe the exact actual native selection before issuing a one-use action. Existing review modals and owner handlers remain authoritative. The native read worker cannot mutate, launch or dispatch an agent. Scheduled running-task local inbox remains distinct from provider Send; it cannot be advertised as resumable Pause or ACP delivery.

Full physical Windows product/workbench acceptance remains unverified (the combined platform check is blocked on missing MSVC `lib.exe`). No release to dev or production enablement is implied by these passing local tests.
