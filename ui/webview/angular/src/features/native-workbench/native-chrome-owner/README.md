# Native workbench chrome owner

This is a frontend adaptation of the independently verified native host branch
`bcde9d9e68196fc0e385d29ca43691585394f83d`. It does not enable, install or
merge that independent native Rust host into dev. Wire/validation/controllers
come from that source's workbench-menu.ts and the **native-only** section of
browser-notifications.ts. Native menu and Notify remain distinct private
capabilities. No browser fallback, no generic external RPC, no fake record.

Bootstrap must call preparePrivateNativeChromeOwner(window, document) before
async Angular bootstrap, like the actual native task/reader lane. It binds only
the exact top-level https://litshop.localhost/browser.html WebView2 entry.
Provide the result as NATIVE_CHROME_OWNER; if absent, this is not a native
chrome capability. Call owner.start({local,settingsReadable,independentCreated})
once actual host handlers are ready. The local handlers are canonical
show-library, show-research, toggle-inspector and the **read-only** Agent
settings modal; the settingsReadable callback must come from the actual
native backend capability/fence. On explicit native settings edit, use
activateNativeSettingsEditor with fresh offered menu capability and actual
trusted event. Dispose on host retirement/pagehide.

Owner exposes current changed() signal and present(mode,locale), using native
fixed order bilingual sections (including conditionally offered Reopen).
NativeMenuAvailability.actions use exact native action names, not generic
command strings; sections contain each typed enabled item. localAvailability
only aliases the canonical previous local controls for transition compatibility.
Actual native dispatch must use activate(the exact presentation, action,
actual DOM event), so synthetic events cannot request native operations.
requestMenu() performs only the actual capability read on a top menu opening.
Set locale via setLocale when host locale changes; present can be invoked from
computed without signal writes. Optional sidebar create only uses
presentIndependentCreate('research') then createIndependent(one-use token,
actual trusted event); the durable owner event causes only catalog reread.

For the shared native bell, bind owner.notifications() (available, pending,
open, muted, optional badge and genuine localized rows with opaque string id,
nullable timestamp as a dash, actual owner transient). Never subscribe the
native shell to the browser NotificationInbox or pass its local errors to it.
Pending is not an optimistic mutation. Use notification({kind:'toggle'|'mute'|'clear'}
or {kind:'remove',id}, actual DOM event). No clock/timer guesses or invented
green state; if no validated push has arrived or clear retired it, the bell
is unavailable. Focus reducer for string ids is exported. The actual native
host sends bootstrap push/clear; this adapter introduces no speculative
ready message or generic lane.

Tests cover real wire decoder/controller behavior and controlled port
delivery; this is not Windows physical UI/COM acceptance.
