# Local browser development preview

Development-only localhost bridge for the canonical shared Webview components. This is **not** a network API or a new production backend. It starts one real read-only `litshopd` child through the existing typed, framed Protobuf client. The frontend receives actual bounded library and persisted research progress projections, never fixture JavaScript or fabricated transcripts. Writes, Agent actions, arbitrary file opens and provider credentials are not exposed.

Use an isolated development fixture (never your regular user library). Explicitly prepare a canonical directory with a real initialized `library/`, optional real `studies/` and `.litshop-preview.json` containing exactly `{"version":1,"purpose":"litshop-dev-preview"}`. Keep the fixture independent from normal library storage. The repository's locked `app/vscode` dependencies are reused; there are no additional packages.

```bash
LITSHOP_PREVIEW_DAEMON=/absolute/build/litshopd \
LITSHOP_PREVIEW_ROOT=/absolute/isolated/development-fixture \
PORT=4173 npm --prefix app/browser-preview run dev
```

Managed local tooling may equivalently pass `npm --prefix app/browser-preview run dev -- --host 127.0.0.1 --port 4173 --strictPort`. The port must match `PORT` if both are specified; any other host or port conflict fails closed.

Open the printed `http://127.0.0.1:4173` in a local browser. No public listen, remote origins, CORS, external connections or reverse-proxy trust. Only exact localhost Host and same-origin API requests with `X-Litshop-Preview: 1` are accepted. POST is only selection state: JSON same-origin Origin required. The server serializes bounded read requests and stops the child when closed; no permanent data directories are created by the preview itself.

The source can also run its same-process HTTP + genuine daemon verification using the above fixture and `npm --prefix app/browser-preview test`. The actual test requires nonempty fixture literature and research tasks. Missing fixture configuration skips only that actual test; it does not fabricate a successful preview.
