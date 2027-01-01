# CUA core / Computer Use

This crate is the common owner-reviewed CUA broker, **not a cross-platform
computer-control claim**. Platform adapters must demonstrate real scoped
native acceptance before advertising capabilities. Default capability flags
are false. No ACP or MCP tool is registered by the common crate.

- Native owner picker/discovery produces an opaque one-use selection. Only
  the explicitly selected surface, including native object/process incarnation,
  can be revalidated. Native handles never appear in serialized snapshots.
- Session review binds a selected surface and separate screenshot, accessibility
  tree, click, set-text and scroll ceilings. Action ceilings require element-tree
  access. Neither session review nor a read grants permission to act.
- Snapshots are bounded, generation-tagged **owner-local** untrusted data, not
  automatically disclosed. A separate one-shot exact disclosure review of
  current generation/digest and actual pixels/text is required before a
  serializable result. Approval revalidates the exact native lease/incarnation
  and current OS capability using the same bounded worker, without a new
  capture or permission prompt. Loss/change, timeout or cancellation during
  validation revokes the lease and releases no serializable result. Already
  disclosed bytes cannot be retrospectively recalled. Accessibility elements
  use opaque snapshot-specific UUIDs; PNGs are dimension/size-checked,
  fully decoded and canonically re-encoded without native ancillary metadata.
- An action requires immutable preview of target, exact argument, surface and
  current snapshot digest, followed by separate owner approval. The broker
  reobserves the exact native element and surface before the adapter's final
  effect fence. No global input sequences/coordinates, subprocesses, shell,
  arbitrary OS API, hidden replay or agent-directed surface discovery.
- Calls have bounded deadlines and cancellation. The adapter must check the
  supplied context at the actual native effect, never queue work beyond it.
  The sole per-broker worker gate stays busy until a backend truly returns;
  caller timeout cannot spawn a second competing call. An uncertain effect
  revokes the session and must not be retried automatically.
- Each picker lease is distinct and released exactly once on drop/rejection/revocation by a bounded independent cleanup worker; adapters must retire the exact native lease. An unresponsive hook cannot block the owner or generate unlimited picker leases. Native cleanup is not assumed complete before the adapter actually acknowledges it.
- Session revocation is one-way, expires after 30 minutes, has no persisted
  token, and invalidates all old action/snapshot authority. Separate picker
  and action reviews expire after two minutes.

Host GUI/ACP adapters must call these synchronous bounded-wait entrypoints from a background worker, not the rendering thread. The common crate itself does not register any native provider in the tool runtime.

The crate's fixture tests exercise the real broker, including timeout and
revocation while a backend is blocked; they are **not physical OS tests**.
A malicious or uninterruptible native adapter is outside the Rust broker's
containment authority. The product must never advertise unsupported native
capabilities or claim that cooperative cancellation forcibly stops OS work.
