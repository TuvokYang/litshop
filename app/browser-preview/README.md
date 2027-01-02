# Local browser development preview

Development-only localhost bridge for the canonical shared Webview components. This is **not** a network API or a new production backend. It starts one real read-only `litshopd` child through the existing typed, framed Protobuf client. The frontend receives actual bounded library and persisted research progress projections, never fixture JavaScript or fabricated transcripts. Writes, Agent actions, arbitrary file opens and provider credentials are not exposed.

Use an isolated development fixture (never your regular user library). Explicitly prepare a canonical directory with a real initialized `library/`, optional real `studies/` and `.litshop-preview.json` containing exactly `{"version":1,"purpose":"litshop-dev-preview"}`. Keep the fixture independent from normal library storage. The repository's locked `app/vscode` dependencies and shared WebView renderer dependencies are local; install once with `npm --prefix app/vscode ci --ignore-scripts` and `npm --prefix ui/webview ci --ignore-scripts`.

```bash
LITSHOP_PREVIEW_DAEMON=/absolute/build/litshopd \
LITSHOP_PREVIEW_ROOT=/absolute/isolated/development-fixture \
PORT=4173 npm --prefix app/browser-preview run dev
```

Managed local tooling may equivalently pass `npm --prefix app/browser-preview run dev -- --host 127.0.0.1 --port 4173 --strictPort`. The port must match `PORT` if both are specified; any other host or port conflict fails closed.

Open the printed `http://127.0.0.1:4173` in a local browser. No public listen, remote origins, CORS, external connections or forwarded-header trust. If a managed local relay exposes a different exact loopback HTTP origin, explicitly set `LITSHOP_PREVIEW_ORIGIN=http://127.0.0.1:4173`; only that configured local alias is accepted in addition to the listener host, and the transport must still be loopback. Optional `LITSHOP_PREVIEW_DIAGNOSTICS=1` logs at most 20 fixed rejection categories without request data. Only exact localhost Host and same-origin API requests with `X-Litshop-Preview: 1` are accepted. POST is only selection state: JSON same-origin Origin required. The server serializes bounded read requests and stops the child when closed; no permanent data directories are created by the preview itself.

The source can also run its same-process HTTP + genuine daemon verification using the above fixture and `npm --prefix app/browser-preview test`. The actual test requires nonempty fixture literature and research tasks. Missing fixture configuration skips only that actual test; it does not fabricate a successful preview.

## Live local asset reload

The dev process watches only the official shared `ui/webview/src`, `static` and icon source directories plus `tsconfig.json`, `build.mjs` and `package-lock.json`. CSS-only edits atomically replace the validated static snapshot; TypeScript edits are compiled and bundled by the locked local builder into a temporary output directory and published as one successful bounded production closure. A failed compile preserves the previous bundle without touching the real daemon. The same-origin `GET /api/preview/assets-version` requires the normal preview header and reports only two opaque SHA-256 versions. Fixed CSS assets accept only the `?v=<64hex>` cache-busting query; arbitrary query, path and fixture assets remain denied. The browser checks for these revisions and refreshes CSS or reloads the real page as appropriate; no WebSocket, network listener or daemon restart is involved.

### Metadata lookup and reload

The local metadata search accepts standalone DOI resolver links and DOI
prefix spellings as the corresponding bare identifier search. The host keeps
the original entered query for display, paging and the current-page reload
anchor; it sends the normalized lookup to the existing read-only RPC. This is
still literal metadata candidate search, **not exact DOI identity matching**,
automatic research relinking, or external DOI resolution. A title or
non-DOI query is unchanged. Nothing is sent to a DOI resolver.

The browser can reload the current ordinary library page with a one-use
opaque anchor that the preview owner privately binds to its start key and
query. It re-reads the current page and revalidates the selected record's
revision; old page and reload tokens are invalidated. Session storage holds
only the opaque anchor and selected record identity, not the search text.
If that anchor cannot be restored, the existing notification inbox explains
that the browsing position was reset.

To exercise these paths with a new isolated library created by the actual
CLI, optionally set `LITSHOP_PREVIEW_CLI` and `LITSHOP_PREVIEW_DAEMON` to
known local binaries when running the preview tests. The test creates its own
temporary marked fixture, including a positive Chinese-title match, DOI
aliases, a near-suffix control and a 65-result continuation. Optionally set
`LITSHOP_PREVIEW_RUSTC` to a known local compiler to compare the wrapper
adapter with the existing Rust identifier-normalization source. These optional
checks do not install or download binaries.

### Standalone conversation preview

Ordinary chat history is separate from the research DAG. For an explicitly
marked development fixture, set `LITSHOP_PREVIEW_INDEPENDENT_CHATS=read`
to inspect the real `config/litshop/research-chats.sqlite3` catalog. A
missing catalog is empty and is not created. For a fixture-only writable
creation scope, prepare an empty real `chats/` directory beside the
fixture library and set `LITSHOP_PREVIEW_INDEPENDENT_CHATS=create`.
The daemon creates the actual standalone record and its independent
`workspace/tmp/` under that reviewed directory. It never accepts a
workspace path from the browser.

The ordinary conversation pane pages durable text by exact revision
and UTF-8 cursor. It does not show research task controls or fabricated
assistant history. The preview does not attach a live ACP process,
send prompts, load provider profiles, approve helper execution, or edit
drafts. Those operations remain in the desktop owner-reviewed runtime.
Temporary helper activity is live desktop activity; no historical
helper cards are invented from saved text.

### Standalone conversation ACP acceptance

This is a separate explicit development-only listener, not the ordinary
browser-preview server. It uses the same standalone conversation and rich
content components, without a research board or scheduler controls.

Build using the existing locked dependencies, then run with a reviewed daemon
binary and a new nonexistent fixture directory, whose basename is
`litshop-independent-agent-fixture-<UUIDv4>`. The parent must already exist
and the paths must be absolute and canonical (Unix test runtime).

```sh
LITSHOP_DEV_INDEPENDENT_AGENT=1 \
LITSHOP_PREVIEW_DAEMON=/absolute/reviewed/litshopd \
LITSHOP_INDEPENDENT_FIXTURE_ROOT=/absolute/private/parent/litshop-independent-agent-fixture-<UUIDv4> \
LITSHOP_INDEPENDENT_PORT=4175 \
node dist/independent-agent-server.cjs
```

Open the local address using the private 256-bit token from
`webview-session.token` as the URL fragment. The browser removes the token
from the visible URL immediately; it is never a URL query, an application
profile, or a credential sent to a commercial model.

The dedicated listener creates one ordinary conversation by protobuf
application RPC and exposes only start, send (up to 4,096 UTF-8 bytes), stop,
close and status/history for this exact conversation. Close then connect
starts a fresh fixed ACP session while showing existing durable SQLite
history; it does not claim to resume or reinject prior provider context.
The normal browser listener never exposes these execution routes.
No arbitrary executable, workspace selection, role, model profile, network,
tool, API key, project, or research task is accepted from HTTP. The fixture
is not a commercial-model integration. Closing the owner process reaps its
daemon and fixture worker.

```sh
# Real HTTP → protobuf → compiled-in ACP → durable SQLite tests:
LITSHOP_PREVIEW_TEST_DAEMON=/absolute/reviewed/litshopd node --test dist/independent-agent.test.cjs
# Optional real Chromium UI interaction and geometry test:
LITSHOP_PREVIEW_TEST_DAEMON=/absolute/reviewed/litshopd node test/independent_agent_browser.mjs
```

Use a canonical temporary directory; the Rust fixture creates private test
HOME, registry, catalog and workspace under it. Do not point it at existing
owner storage. A real Windows or commercial ACP connection still requires
the native owner approval/launch path, not this development fixture.

## Angular migration preview (explicit local opt-in)

Install the pinned Angular dependencies and run
`npm --prefix ui/webview/angular run build:preview` from the repository root.
Build this preview server, set `LITSHOP_PREVIEW_ANGULAR=1` in the same existing
development preview command, and open `/angular/`. The server publishes the
bounded `dist-preview/browser` entry and its exactly reachable generated lazy
chunks, along with the existing SVG registry. The page receives an exact
read-only-owner marker. In the Angular opt-in mode, the root redirects to /angular/; old renderer
resources are not served. Existing local origin / fixture restrictions remain in place. The Angular route assembles real scoped library and research
board/history views; it does not admit native PDF/HTML file-reader, arbitrary
files, or live model sessions.
