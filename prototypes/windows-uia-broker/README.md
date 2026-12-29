# Windows selected-window UI Automation feasibility prototype (not shipped)

This isolated Cargo workspace is intentionally **not** a dependency or member of litshop's workspace, and is **not an ACP or MCP tool**. Do not distribute the helper or enable it from an agent profile. It is a narrow implementation candidate for a future owner-driven Windows picker, not native Windows acceptance or a cross-platform Computer Use feature.

## Boundary

- The owner-side `ForegroundReview` binds one already-selected foreground top-level window, not a desktop enumeration API. The identifier includes HWND, thread and process IDs, process creation time, native class/title and rectangle. Target process handle remains live; each worker action rechecks matching identity, visible/non-cloaked window, foreground and security identity. Same user, session and integrity level required.
- An explicit initial approval is required before the **separate fixed helper** captures anything. The helper receives one bounded identity record over stdin, uses only Windows UI Automation MTA, `ElementFromHandle` and a bounded rooted `RawViewWalker`. It cannot select another window, enumerate the desktop, send input, click, read edit values, use clipboard or filesystem tools, execute scripts or capture pixels.
- Each accessibility element must report the selected process; nonzero native HWNDs must be the selected root or descendants. Password, edit, document and combobox elements reject the entire capture. Only noninteractive content elements of static Text/Header/HeaderItem roles may contribute `CurrentName`, after visible-state, rectangle and native hit checks. Credential-like names and ambiguous controls reject; no `ValuePattern` or `TextPattern`.
- Bounds: one 8-second worker operation, 500 ms UIA connection/transaction timeouts, 256 visited nodes, depth 32, 128 labels, 1 KiB per label, 32 KiB total text, 128 KiB IPC. Worker exits after one response; parent kills on timeout. No partial accepted result, no stdout on rejection. Exact immutable local preview and SHA-256 must be reviewed before any future disclosure.
- UI Automation providers can be incomplete, dynamic or misrepresent geometry; native hit checks are not proof of visual occlusion or public content. Static labels can contain private data. This prototype is **not a DLP classifier**. Owner must review every returned label exactly; no agent access is implemented.

## Required before product integration

1. A real owner-only picker and explicit selection gesture (not an Agent-supplied HWND or automated global focus). Validate and pin the installed helper executable through the normal trusted runtime provisioning; replace the experimental path argument with that trusted handle. A job object/host lifetime guard should fence descendants and helper exits.
2. Actual Windows native controlled fixtures: same-window static labels success, overlapping/other window and process denial, password/edit denial, stale HWND/PID reuse and focus change, cancellation during blocked UIA provider, oversized/malformed UIA data. Test Windows 10/11 with actual owner picker and multi-window apps. Current type-check and portable policy tests are not native execution.
3. An exact immutable owner disclosure modal whose lifecycle remains valid when UI focus changes (the current experimental `is_current` deliberately fails closed if the original target loses focus). Add revocation/grant generation and pre/post callback guard before any tool registration; explicitly show that accessibility labels are approximate, not a screenshot. Implement Linux separately via owner-selected portal or AT-SPI scoped application object, no display/global input fallback. Wayland support requires its own real platform tests.

## Primary technical references

- [Microsoft UI Automation clients and threading](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading)
- [IUIAutomation2 timeout settings](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nn-uiautomationclient-iuiautomation2)
- [UIA tree walker and changing UI](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nn-uiautomationclient-iuiautomationtreewalker)

Build/check this **isolated prototype only**, outside the product build. Source dependencies pin the same versions as the project's lockfile; no download or test benchmark is added to the product.
