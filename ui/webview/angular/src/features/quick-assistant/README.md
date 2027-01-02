# Private reading assistant

`QuickAssistant` is the standalone presentation of one owner-bound reading assistant.
It does not open a provider, start a chat, look up a filesystem path or create a
public bridge. The native owner still owns the overlay position and permissions.

- Put `QUICK_ASSISTANT_HOST` on **the owner injection boundary** for the mounted
  instance; do not register a global fallback. The component provides its own
  `QuickAssistantStore`. Multiple windows have separate draft and pending state.
- Deliver the existing opaque projection to `applyHostSnapshot(raw)`. On
  retirement call `detach()` and destroy the component. A detached instance
  will not accept a later snapshot.
- Use the existing `quick-assistant.css` and icon files from the same trusted
  asset bundle. A host with non-relative asset URLs may provide
  `QUICK_ASSISTANT_GLYPH` once to resolve those approved local SVGs.
- State comes from the existing `QuickAssistantController`. The local store
  exposes readonly computed presentation signals. The editor uses Angular Forms
  two-way binding, composition buffering and a thread-specific form model.
  Transport admission is **not** two-way bound: sends are explicit and never
  retried. The textarea keeps its DOM identity and caret across revisions of
  one thread, not across different threads.

`quick-assistant.spec.ts` is an Angular TestBed suite for a controlled owner.
It verifies native DOM text binding and admission semantics, not live provider
traffic, PDF rendering, overlay positioning, or a real browser drag.

For a private host (outside the library application's injector), use
`await mountQuickAssistant(element, host, {locale, glyph})` from
`mount-quick-assistant.ts` with a dedicated mount element. Forward validated
snapshot envelopes to the returned handle, then call `destroy()` on window
retirement, even if no snapshot arrived. Teardown removes only the child
created for that assistant; the embedding element and its other children
remain owner-managed. This is a programmatic entry point;
it never exposes a transport on `window`.
