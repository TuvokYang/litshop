# Native Add Agent draft – owner seam and reusable Angular form

This candidate deliberately does not wire a general-purpose browser endpoint
or repurpose the production settings/reader route. The actual Add Agent
window is a separate owned GPUI window with its own form and catalog worker.
The new Rust module is a child of the actual catalog UI and reads its
private current state; native paths, executable/argv, detected candidate,
registry receipt, owner actor and modal identity remain in Rust.

- Existing native user selection flows through the current exact path
  metadata observation and catalog generation.
- NativeAddAgentDraftOwner new/read/prepare/retire uses the actual Add
  child actor + window ID + add receipt identity. Prepare consumes a
  current exact scope/revision + UUID request and checks the same actual
  form and scan witness. NativeAddAgentHandoff dispatch must only be
  called by a physical owner after it has concealed the WebView and
  consumed its separate UI activation/permit. It revalidates local state.
- Browse/file/directory uses the actual browse_picker_program trusted
  picker. NativeDetails returns control to the application's existing
  native manual path/argv form. Apply custom saves only the actual selected
  file metadata using save_profile (real registry load/validate/write)
  and existing owned-dialog close. Built-in and detected Apply merely
  prepare existing candidate/installation reviews; no install, probe,
  process launch, login or authorization call is exposed. Cancel uses the
  existing owned-child close mechanism.
- Angular NativeAddAgentForm is a reusable compact component intended to
  occupy the already modal owned window body (no second modal/close
  button). The host injects NATIVE_ADD_AGENT_PORT explicitly. The form
  uses typed owner projection, signals/two-way binding, native browse
  requests, exact one-use Apply/Cancel. It never discovers transport.
  The owner controls scope, settlement, handoff, physical conceal and
  resume; no optimistic indication that work was saved or installed.
- Form layout/status is Chinese, compact, existing icon assets, simple
  right-aligned Apply/Cancel. No raw path, argv, API key, provider secrets
  or protocol/internal IDs are rendered. Raw manual path/argv are edited
  only in the existing trusted native form.

## Remaining physical attach seam (not implemented or claimed)
The existing general SettingsSurface explicitly rejects add_profile_dialog
and embedded and is bound to a separate Workbench registry owner. It
cannot safely be reused for this child. A dedicated private Add-Agent
document/asset namespace, owner-gated wire decoder + scope binding,
same physical owned-window HWND/cookie/permit, automatic conceal/teardown
before handing native control, on-return mount/resume and Win32 close
replay are still needed. The new Rust owner seam and TS explicit-port are
connected to exact real business handlers but not yet mounted by a product
entry point. Keep the currently working native form fallback until that
attachment and physical interaction are tested.

No backend/API/prototype/Settings Rules/archived owner changes. No build or
test run. Source tests exercise Rust closed command shape/private projection
and actual Angular component/store boundary; the trusted event and
transport test harnesses are not physical owner acceptance.
