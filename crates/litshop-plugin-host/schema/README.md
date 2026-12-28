# Public Zotero type/field contract, pinned structural data

This compact factual projection was independently generated from the public
Zotero schema data model, version 48, commit
`d090a8bb9967e135e8c2951002abd13a14275ca8` (2026-12-21).
Source: https://github.com/zotero/zotero-schema/blob/d090a8bb9967e135e8c2951002abd13a14275ca8/schema.json
(public API documented at https://www.zotero.org/support/dev/web_api/v3/types_and_fields).
The exact upstream schema bytes retrieved through GitHub's public Contents
API have SHA-256 `f5e1b70384dc8bc32b33ecce8e4ccf01976031571826b83f6862e57a5e5f872e`.
Only structural item type names, field names, base aliases, creator role
names and primary role flags are retained. No Zotero application code,
SQL, localized text, or other implementation is included. The pinned
projection is used by the independently written Rust and TypeScript/JS
compatibility validators, without runtime network access. Numeric adapter IDs
are local compatibility identities, not Zotero database IDs.

Regeneration: obtain exact upstream schema.json bytes from the pinned
commit, verify SHA-256, then project each `itemTypes` member's `itemType`,
each `fields` member's `field` and optional `baseField`, and each
`creatorTypes` member's `creatorType` and `primary` boolean. Preserve
source field/creator ordering; omit all other upstream properties.

Attribution: Zotero / Digital Scholar and the maintainers of the public
Zotero data-schema repository. No separate explicit license for the schema
data was verified in this review; the repository metadata license lookup
returned HTTP 403. This project does **not** redistribute the original
schema JSON, localization entries, implementation code or SQL. The bundled
projection is limited to factual type/field/role identifiers and their
published relationships, generated independently for interoperability.
Do not infer a license to redistribute the complete upstream source from
this attribution. The upstream Zotero developer documentation explicitly
describes the public schema as data for integrating clients.
