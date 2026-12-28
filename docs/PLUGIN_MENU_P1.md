# Declarative plugin menu adapter (P1)

This is an independently authored subset of Zotero 8's documented
`Zotero.MenuManager.registerMenu/unregisterMenu` API
([official API contract](https://www.zotero.org/support/dev/zotero_8_for_developers)).
No Zotero core or plugin source code is embedded. It is **not** a Gecko
DOM implementation or a claim that arbitrary existing plugins execute.

## Supported contract

- Registration is a separate explicit operation, not an automatic startup on
  installation or app launch. Each plugin is verified by installed authority
  SHA-256 (manifest, reviewed quota, sorted file hashes). Strict OS sandbox
  is required, and discovery opens an empty native data scope with only
  `ui:register`.
- Targets: `main/library/item` and `main/menubar/tools`. Supported node types:
  menuitem and one level of submenu, at most eight siblings and 64 action
  entries per catalog. Static plain `label` is a Lit extension; a documented
  `l10nID` token is shown literally in brackets (no claim of Fluent
  localization). Unknown fields/types, other targets, foreign pluginID,
  duplicate IDs, unsafe labels and oversized catalogs are rejected.
- Native catalog stores version, plugin identity, installed authority digest,
  flat action IDs, labels, submenu groups and visibility-hook presence, not
  Javascript closures or private data. It is device-local under the installed
  version directory; removing the version removes the catalog. Changed
  installed bytes/quota or incompatible catalog version invalidate it. The
  existing registry supports explicitly selected side-by-side installed
  versions; installing another version does not silently activate it or
  uninstall the older version. Remove the older version to invalidate its
  separately reviewed catalog.
- An explicit action review contains exact selected native unit UUIDs, native
  revisions, title and canonical typed manifest SHA; exact menu descriptor
  and catalog digest; strict read/register permissions; native root physical
  identity; expiry (180s); unique pending digest. A new review supersedes the
  previous per-version approval. Only the digest and expiry are stored
  locally as pending authority; the selected metadata resides in the review
  shown to the native operator. Pending authorization is durably consumed
  in-place before launch, even when launch fails.
- Fresh strict process copies and verifies the exact installed payload at
  launch, reruns registration, compares the entire native catalog before
  dispatching the one selected callback, runs clean shutdown and releases
  state. Callback receives frozen selected-item array and target; no native
  window/document, DOM or arbitrary file/network/database capability.
  `onShowing` is evaluated only in the explicitly reviewed action, with
  bounded Boolean setVisible/setEnabled. Hidden/disabled actions fail closed.
  No automatic hover, per-scroll, or startup ambient user-data access.
- Plugin-private preference state can be read but mutations in these
  disposable menu workers are not committed. Writes, network snapshots,
  arbitrary resources, output proposals and citation-export grants are not
  included. Result is null or bounded scalar; it is not rendered as trusted
  authorization UI. Native permission and exact current unit revision/root
  are checked before and after execution, with no authority cache across runs.
- No trusted-unsandboxed option exists for any reviewed menu interface.
  Missing supported sandbox refuses discovery and action. Actual behavior
  of third-party XPI packages is not established by owned fixtures.

## CLI example

Use the app's normal global library option. Inspect package identity before
explicitly approving registration:

```
litshop --library LIBRARY plugin-menu-authority PLUGIN_ID VERSION
litshop --library LIBRARY plugin-menu-discover PLUGIN_ID VERSION --approved-authority-sha256 SHA256 --confirm
litshop --library LIBRARY plugin-menu-list PLUGIN_ID VERSION
litshop --library LIBRARY plugin-menu-review PLUGIN_ID VERSION ENTRY_ID --unit NATIVE_UUID > review.json
litshop --library LIBRARY plugin-menu-run review.json --approved-review-sha256 REVIEW_SHA256 --confirm
```

Review output includes the label, submenu grouping, exact selected titles,
revision and digest; never approve an unreviewed digest. Multiple `--unit`
arguments are supported, 1–100 for item commands; tools commands may have
an empty scope. A review must be executed before expiry and only once.

Native interfaces use `PluginRegistry::{discover_menu_reviewed,menu_catalog,
prepare_menu_action,run_menu_reviewed}`. The current P1 surfaces are native
CLI/capability APIs; GPUI menu placement, ItemTree/ItemPane, native Fluent
resolution and other documented contexts remain subsequent work.

A self-authored TypeScript package is included at
`crates/litshop-plugin-host/examples/menu/{manifest.json,bootstrap.ts}`.
Zip those two files at the archive root, install with `plugin-install`,
and use the reviewed command sequence above. This fixture introduces no
third-party source or ambient privileges.

Wave20 adds explicit read-only column and info-row providers using the same
strict reviewed lifecycle; see `PLUGIN_UI_PROVIDERS_WAVE20.md`. Catalog schema
v2 invalidates old v1 discovery/review records; rediscover explicitly.
