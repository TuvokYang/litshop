# Native Agent configuration owner boundary

The canonical `AgentSettingsView` retains its original model configuration,
MCP, Skills, Workflows and Rules presentation. The native-only entry is
`mountNativeAgentSettingsOwner`; the ordinary browser preview continues to
have no owner settings channel.

`NativeAgentSettingsRead` reuses the existing settings owner's physical
device configuration fence and read projection. Profile rows contain only
the closed owner-display summary, not executable paths, arguments, custom
prompt bodies, secret values or arbitrary provider configuration. Exact
profile identity and revision remain private local presentation witnesses.
Catalog values are labelled reference data, not live ACP observations.
Global built-in selections and the global saved Rules layer are read from
their actual catalogues. Unavailable optional data is omitted; no project,
task or workspace permission is inferred from global settings.

`NativeAgentSettingsBridge` binds the existing native settings AgentWindow
to its actual Workbench/library epoch. Reading runs on the background lane.
A read-only presentation has no editing capabilities. A physical host that
can demonstrably reveal the existing GPUI native forms may request a
one-use form handoff; the exact view, profile revision, complete private
registry witness and owner lifetime are rechecked. Add uses the existing
owned add dialog, edit selects the same actual form, delete opens the
existing confirmation only, and a role switch changes only the visible
native draft. The original explicit Save or Delete confirmation and the
existing registry revision/CAS remain the sole persistence paths. The
renderer cannot provide a save decision, permission approval, arbitrary
path, resource write, model launch, or research/task Rules scope.

## Actual acceptance

- Read projection source `0179afba20c78dc8b0680a14e37f0b8bea40e6e1`,
  independently combined candidate
  `fefb42ef94253135d3e8d2463fedaa51be991cbe`: locked RPC test build and the
  two targeted tests in `native_agent_settings_view::tests` passed (2/2,
  0.16s), including real absent-config read without initialization, exact
  saved configuration projection, dynamic credential guard and stale
  registry refusal.
- Native bridge and canonical source
  `6d4844142c2a69d446d8549f85192898d73c6a50`, combined candidate
  `82d3b91f99f063123e24b383098d64f71aba99f9`: actual locked GUI test build
  completed in 1m44s. `native_agent_settings_bridge::tests` passed (2/2)
  for the exact existing owner scope and closed intent wire. The new
  TypeScript owner-controller tests passed (3/3), including the global-only
  display, stale/duplicate/forged intents and uncertainty without retry.

Reproduce with `cargo test --locked --offline -p litshop-rpc --lib native_agent_settings_view::tests::`,
the GUI binary's `native_agent_settings_bridge::tests::` selector, and
`cd ui/webview && node build.mjs && node --test test/native-agent-settings-owner.test.mjs`.
These are actual read-projection, owner-gate and presentation-contract
checks, not physical Windows WebView2 acceptance. The source does not
register a physical settings IPC lane or automatically activate native
form capabilities; that requires the genuine window owner and a proven
surface-takeover path.

## Read-only canonical settings lane

Source checkpoint `9bc65938149a373dd0a015cbf1185c693288ec90` adds the
host-only `NativeAgentSettingsReadLane` bound to the explicitly reviewed
same device config root and the actual owner/job lifetime. Each read has
a fresh view and revision; all seven action capabilities remain false.
The same `AgentSettingsView` can present the validated owner-only read
snapshot with no command host. The physical private main-frame read-only
mount does not discover a URL or enable ordinary preview. The existing
native form handoff mount requires a trusted user activation. Closing or
retiring views does not mutate the settings database or live prompts.

Future physical routing must enable only the closed `GET agent/settings`
read (no request body) if the actual host retains this same reviewed
device owner. The canonical top-level modal must not claim a new editor,
MCP connection, research/task Rules, save, or approval capability until
each is independently wired. The existing native GPUI editor remains an
actual separate handler. No physical route has been activated by this
checkpoint.

Actual normal-union integration commit
`41a5d419a49be6a88a029b0a3e01e58bfa8f6a2e`
(tree `e12d3c8c1b00552b06e53dabee270c81b6ef0402`):
- Locked RPC full suite: 42 passed, 0 failed, 3 ignored, 19.78s. All four
  settings read tests passed, including both new lane tests for exact
  reviewed root, owner retirement, truthful empty state, saved-config
  refresh, dynamic guard refusal and physical root replacement.
- Shared WebView `npm test`: 169 total, 168 passed, 0 failed, 1 browser
  skip. All five settings owner/read-only controller tests passed.

The latest Chromium DOM/real-gesture fixture source has not yet been
executed in this combined candidate. These results do not certify
physical Windows WebView2 rendering or actual settings route activation.

### Device saved outbound MCP presets (native display only)

The existing native MCP management UI's actual outbound preset storage is
`McpPresetStore` with the fixed device-local `outbound-mcp-presets.json`
leaf. Saved records hold nonsecret locator and route metadata, not an
enabled, connected or permitted state. The native read-only SettingsView
now includes an optional `mcpPresets` array of closed nickname-only rows
`{name,kind:"outbound",state:"saved"}`. Duplicate human names from
distinct actual saved IDs are valid; IDs are intentionally not exposed.
The data is read from the existing owner-reviewed same device root,
validated by the actual bounded storage loader plus physical root/control
checks and repeated semantic read. The nickname has a strict 128-byte
nonempty label bound, no controls/invisible/path separators, and the
actual current ResultGuard. All URI, endpoint, protocol, ID, path, route,
auth/argument details are withheld. An absent or actual empty verified
catalog is `[]`; malformed, aliased, changing, unsafe-name or guarded data
omits the entire optional category, not a fabricated empty or disabled
state. Profiles and other categories remain available. No catalog or lock
is initialized, no DNS/process/network/connection/permission action is
performed. Inbound grants and actual runtime connection status belong to
separate existing native owners and are not read or inferred here.

New focused source tests `actual_native_settings_saved_mcp_presets` use
real saved preset storage (duplicate name across two genuine records),
verify no endpoint/ID disclosure, no implicit write/initialization, guard
and path-label rejection, corruption and symlink denial. Actual execution
requires coordinated locked RPC build; canonical frontend exact optional
DTO and saved-only UI are independently integrated. No enable/grant
control is introduced by this projection.

### Actual native serial dispatcher settings read route

A trusted native host explicitly attaches the existing
`NativeAgentSettingsReadLane` via
`dispatcher.enable_agent_settings_reads(reviewed_config,guard,current)`.
The actual reviewed physical config directory must equal the existing
same dispatcher's dedicated native read-only conversation catalog root
(and actual local device-default settings root), not just match a path
label. The existing physical root witness therefore covers the config
across transient dispatcher retirement; reopening produces a fresh
ordinary scope without a settings lane. Only the native Workbench owner
may attach a fresh lane with its real shared result guard after exact
root/owner revalidation. `NativeWebviewRootWitness::verify_current` is a
host-only no-reopen physical identity/lifetime check for that handshake,
not a new path-based review.

Strict GET `agent/settings` accepts no body and returns the existing
closed read-only SettingsSnapshot using the actual selected host locale.
`agentSettingsRead:true` is emitted only for an attached lane whose actual
reviewed config/root and current callback verify; otherwise absent.
The dispatcher uses its existing serial admission, revocation and response
size/lifetime fences. It exposes no command, save, permission, process or
network route. The actual device snapshot contains optional saved-only
MCP data as documented above. Settings lane retirement/config displacement
cannot be resurrected by a request. Native UI/physical route and strict
canonical renderer remain separate host integration steps.

New source tests `native_webview_dispatch_agent_settings` use the actual
existing settings lane and real persistence on a separately isolated
fixture root (test-only exact expected device registry selector to avoid
mutating the process-wide default configuration environment). They cover
unconfigured/other-root/current guard denial, strict GET and no writes,
actual saved profile and MCP rows with managed matcher, repeated genuine
snapshot revision, and retirement/same-root witness rebind with stale
physical config replacement refused. These are source-only pending the
coordinated locked actual RPC check; default-device actual host setup is
also tested separately by the production native physical owner.

## Closed native GET adapter and saved MCP presentation

Source `e263cb2178ba7f1077e2f579cef65c31fe7e300d` follows the normal
merge of the settings bridge and canonical host-mode ancestor
`3aea9b78b9ab0c2a971792918c677c05e7e02b37`. The original shared SettingsView
remains the only layout. The native BrowserReadHost's closed GET
`/api/preview/agent/settings` requires the actual native-only optional
`agentSettingsRead: true` capability. A later capability probe, owner
retirement or abort fences that read. The modal helper requires a trusted
menu click, exact private top document, an already-open existing modal
and current owner lifetime; closing/retirement aborts and clears the view.
No automatic read on the HTTP preview, polling, save, role mutation,
provider launch or synthetic approval is introduced.

The optional saved MCP list depicts actual saved outbound device presets
only. The strict bounded shape carries name/kind/saved state, with no
endpoint, preset ID, enable control, connection status or permission.
Absent data is unavailable; an actual empty list means unconfigured.
Equal saved names are not fabricated into one preset.

Actual normal-union integration
`7ef7cf4ba9dd0c02ea6b3d1262cccfdcf15d3591`
(tree `d3019c47eb87d2f51a12db01cd44e9e6ba2b8162`) included the saved-MCP
Rust projection, settings GET adapter and actual Task transport. The
working BrowserReadHost's settings prevalidation and Task read fence
were preserved together; exact static asset whitelist entries were
unioned. Actual shared WebView `npm test`: 176 total, 175 passed,
0 failed, 1 skipped in 7.73s. All eight settings tests passed, including
saved MCP absent/empty/forged-row validation, closed native GET,
capability epoch, abort and owner retirement.

This is actual shared TypeScript regression evidence, not physical
Windows WebView2 activation or latest modal visual acceptance. The
actual native host must still wire the reviewed device settings read
route, capability and existing canonical modal opening.

Actual saved MCP and dispatcher-settings read acceptance: exact final
feature `789d3fb3c74caef352cff86f99609350eaf1c763` matches all four
changed Rust source files in normal integrated root
`7af62cd091b57f2ef001c9b172092c0e7ebc5d81` / tree
`93d58747ff04edb0f86a9a343b2bc89e1e835196`. Locked native RPC compile
36.40s, full unit suite **46 passed, 0 failed, 3 ignored** in 13.55s.
Both new actual saved MCP cases and both exact native settings dispatcher
cases passed, along with the four prior settings-read tests. The separate
`actual_native_settings_saved_mcp_presets` selector reran **2/2** in
0.17s, verifying genuine duplicate-name saved storage, output filtering,
no implicit writes, corrupt/alias denial. The dispatcher fixture used
actual persisted profile and preset data and the exact current native
scope with no arbitrary path input; a different or retired root cannot
rebind settings authority. These results establish the actual Rust
read-side contract, not physical Windows native GUI acceptance or MCP
connection/permission mutation.

## Existing canonical settings modal and real native editor handoff

Source `9f079d10a08db0f65109af4d8578651c979972e5` follows the normal
two-parent settings/pagination merge `0b1b0ea4a415b5ef56d7e47915e98ba49fc20456`
and retains the exact integrated BrowserReadHost and asset whitelist.
The existing Agent settings menu opens the original shared read-only
modal only on a trusted user click with the current real native settings
read capability. A single explicit Edit settings header action is
offered only if the native menu reports its actual existing AgentSettings
action. It re-fetches the real current menu capability and retires the
canonical modal and read projection before invoking original native
action19. That genuine editor retains its existing owner, form, save and
confirmation semantics. No per-profile action, role toggle or permission
is fabricated. Without a settings read capability the original native
editor menu action remains the actual fallback.

The exact physical `workbench.settings.clear` top-frame presentation
retirement event independently invalidates the modal and read permit.
It does not reuse reader or task clear events, launch a new modal or
authorize a write. A subsequent explicit Tools menu open may verify a
new actual read capability; there is no automatic read or reopen.

Actual integrated source `8baa5c6d9add826dcda4e3ad124423352620bb78`
(tree `e3f31b14fa7c6ed2e5cb84914ac68aa2687a0bb8`): full shared WebView
`npm test` 185 total, 184 passed, 0 failed, 1 skipped in 8.28s. The
new exact settings menu consumption/native-editor distinction and
settings-specific clear tests passed along with the existing settings
read and lifecycle tests. The optional
`node test/native-settings-workbench.browser.mjs` source uses a controlled
private-origin transport and real Chromium pointer events; this latest
fixture has not run successfully because the available Chromium wrapper/
CDP environment could not launch the required browser. No physical
Windows GUI or latest Chromium visual/click acceptance is claimed.

## Ordinary settings close retains the exact same read scope

Source `6dcaa1e2cab5b41201a8e60db2307e933bb81720` restores only a
read-withdrawn same displayed task or reader selection after ordinary
local settings close. The actual noncapability read fence marks the
settings GET start and clears prior reader aliases; no old opaque reader
choice survives. After the local read settles, owner surface witness,
physical epoch, exact selected identity/revision, view and page must
still match before using the existing read-only refresh path. There is
no selection gesture permit and no automatic action/open/launch.
Physical settings clear, native editor handoff, mode/scope/view changes,
owner retirement and application disposal do not restore; pending jobs
and unstarted reads are not disturbed.

Actual normal-union integration
`c2a3834cf073f6bf1acaffdc7436ea1c30b083a0`
(tree `2ccf1440629deb7cd677b038096ecc16b832de4a`) included the exact
normal-close fix. Full shared WebView `npm test`: 188 total, 187 passed,
0 failed, 1 skipped in 8.97s. All three
`native-settings-restore.test.mjs` controlled actual Workbench-prototype
tests passed, covering ordinary close after read settlement, duplicate
close, native editor/physical retirement, changed actor/view/epoch,
pending/unstarted read and changed reader revision/page. The exact
private-origin Chromium fixture source also covers same-row reader
refresh with no automatic attachment open; physical Chromium and Windows
WebView2 acceptance remain unavailable and are not claimed.
