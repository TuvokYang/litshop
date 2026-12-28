# Wave20 typed read-only plugin UI providers

Independently implemented subset of the [official Zotero 7 plugin UI contracts](https://www.zotero.org/support/dev/zotero_7_for_developers).
The existing native reviewed menu lifecycle now carries two additional
descriptor types, not a Gecko item tree/pane implementation.

- `await Zotero.ItemTreeManager.registerColumn({dataKey,label,pluginID,dataProvider})`:
  dataProvider(item,dataKey) executes only on explicitly reviewed selected items,
  with read-only typed native Item APIs. Return registration ID is
  `column.<dataKey>`; unregisterColumn accepts that exact ID.
- `Zotero.ItemPaneManager.registerInfoRow({rowID,label,pluginID,editable:false,position:"afterCreators",onGetData})`:
  position defaults to afterCreators; optional multiline/nowrap must be false.
  label is static plain string or a literal l10n ID object (token shown in
  brackets, not Fluent translation). onGetData receives frozen
  {rowID,item,tabType:"library",editable:false}. Return ID `info.<rowID>`.
  No onSetData, arbitrary section, SVG/icon, DOM or other positioning support.
- Providers are in the same bounded catalog (32 registrations/64 actions,
  64 KiB), with plain labels, exact plugin ownership and no callback code
  serialized. Catalog schema version 2 invalidates v1 persisted catalog
  and review: explicitly rediscover exact installed package. Existing menu
  descriptor fields and strict review commands remain compatible.
- Native `MenuEntry.is_value_provider()` distinguishes provider targets
  `main/library/column`, `itemPane/info/row`; additional descriptor fields
  data_key and optional position. Existing menu commands return scalar unchanged.
- Discovery has empty native scope and register capability only. No provider
  runs on discovery, on scroll, hover, or selection change. Action review
  binds exact installed payload, catalog, entry, physical root, ordered 1–100
  UUID/revision/title/manifest digest, expiry and one-shot approval digest.
  Fresh strict process rebuilds catalog before execution and shuts down;
  native revision and exact scope revalidated at release. No writes/network/
  arbitrary SQL/filesystem/resource/output privileges; preferences changes
  not committed. No trusted fallback.
- Provider returns one scalar per reviewed item: null, Boolean, finite
  number or at most 512 UTF-8 bytes of plain control-free text, total
  encoded values at most 64 KiB. Rust independently validates cardinality,
  type, limits and native scope and binds UUID/revision from trusted selection
  projection, not plugin-supplied identifiers. Result `UiBatchResult` is
  `{kind,entry_id,rows:[{unit_id,revision,value}]}`; kind is column or info_row.
  Native result rendering must label plugin origin, never treat string as
  markup or trusted authorization UI, should invalidate on scope/revision
  change and never persist ambient callbacks.

The existing CLI sequence `plugin-menu-authority/discover/list/review/run`
accepts either provider entry ID. No automatic execution on installation.
A positive internal self-authored TS fixture exercises typed providers;
strict native sandbox may be unavailable on a given host and must fail
closed. Third-party XPI compatibility remains unverified.

Self-authored sample: zip `crates/litshop-plugin-host/examples/providers/{manifest.json,bootstrap.ts}` at the archive root. Entry IDs are `column.title-length` and `info.title-preview`. Installation does not execute the sample.
