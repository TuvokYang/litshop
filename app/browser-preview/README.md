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
