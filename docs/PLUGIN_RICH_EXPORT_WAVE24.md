# Wave24 scoped rich native citation export and exact OAuth review

The independently authored `Zotero.Translate.Export` adapter retains the
existing three Lit translator IDs and adds `lit-csv`, an explicitly native
metadata-only format. It is not a claim of arbitrary official exporter parity.
All require bibliography:read plus citation:export. A bounded native request
checks all aliases, exact authorized parent scope and unique IDs before
loading any requested manifest; unknown legacy aliases are not resolved by
scanning. Worker setItems supplies already-loaded stable native identities.
Duplicate citation keys are denied, including a collision with a fallback.
The existing plugin CSL id equals the effective citation key; native document
CSL identity remains its separate native UUID contract.

The native projection constructs a new allowlisted CSL DTO from only the
visible current native metadata, typed effective bibliographic fields and
structured creator projection. Full visible native date is parsed independently
of imported raw source date. Canonical clear remains authoritative. Current
schema-valid publication/container, publisher/university/institution,
edition, place, ISSN, ISBN, page, volume, issue, language, short title,
journal abbreviation, normalized arXiv and DOI, author/editor/translator
are mapped where represented by the shared format. URL uses the existing
credential-free HTTP(S) boundary. No raw imported CSL object, opaque extra,
provenance, attachment paths or hashes, notes, relationship targets or
account information is emitted. This is a categorical metadata projection,
not blanket redaction of arbitrary free text already authorized for reading.

The same native citation renderer formats the projected CSL/BibTeX/RIS/CSV
values with existing plugin 100 item / 256 KiB input / 384 KiB output limits.
CSV quotes fields and neutralizes spreadsheet formula prefixes; it is a
native extension and is not byte-lossless for formula-like text. Native
thesis/report BibTeX renders the effective publisher as institution.
Unchanged native .lit remains the lossless transfer format. No clipboard,
network, arbitrary files or unknown XPI execution is introduced; existing
separate reviewed output proposal is still required for saving.

The MCP app-internal consent card retains the local OAuth decision model.
Approval-critical client name/ID, complete callback, resource, library,
exact canonical scope, decoded keys and native details are displayed without
truncation in a bounded scrollable review. Invisible controls are escaped
visibly and visual wrapping does not remove suffixes. Malformed, mismatched
or oversized native review details fail closed and the approval control is
unavailable; the exact request decision independently checks the same bound.
The compact management list can still abbreviate already-recorded summaries.
No external authorization server, callback policy change or implicit consent.
