# Native public literature discovery authority

**Status:** Rust/ACP/XML provider with explicit Agent settings and draft session launch grants. Scheduled study tasks still cannot grant it. The separately owned desktop acquisition dialog does not grant an Agent network permission.

- Native name: `search_public_literature`. Arguments are exactly literal
  `query` (nonblank, at most 512 UTF-8 bytes, no controls or outer whitespace)
  and integer `limit` (1–10). No provider override, URL, authentication,
  path, upload, import, download, browser or command argument.
- The local owner must first select the provider and approve an independent
  network lease. Existing profile migrations retain their original ceilings;
  this new name is off by default. The owner enables the profile switch, chooses the provider in a draft and selects independent Public-only scope (or explicitly grants another local scope). The owner sets the fixed provider and
  immutable Literature proxy route, not the Agent.
- Each requested literal query and limit receives a fresh owner decision
  with exact endpoint, route and disclosure notice. A session allows at most
  eight review attempts; denial does not authorize a retry. Approval expires. The local synchronous owner callback must return on cancellation/close and before the review deadline (exposed in the review DTO); any late approval is rejected before traffic. The Agent owned-dialog queue enforces the exact deadline and conversation cancellation gate.
  Cancellation, stale project authority, revocation and turn expiry fence
  result release. Cancellation after the actual approved HTTP request starts
  cannot retract a query already received by the provider.
- The only production network executor is the typed capture provider. Returned
  citation metadata is explicitly untrusted and capped at 64 KiB, never
  interpreted as instructions and never automatically stored or downloaded.
- Native ACP requires the guarded dispatcher and exact reviewed catalog;
  XML uses the same decoder/lease and still requires explicit whole-response
  owner review. There is no MCP service and no direct filesystem authority.
- The scheduler's independent exact tool allowlist does not include public
  search. External Agent executables remain subject to their existing launch
  policy; this metadata tool is not a claim of process-level network sandboxing.

Synthetic stdio and XML exercises use a private test-only executor with no
external network or private data. Actual provider HTTP behavior is tested
separately in the capture crate; native operating-system runtime verification
must be reported independently.
