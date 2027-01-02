# Owner artifact tab panel

This Angular migration is a presentation of the existing bounded, verified
artifact document protocol, not an artifact file loader.

```html
<lit-artifact-panel [snapshot]="currentResearchSnapshot" [locale]="locale"/>
```

On the real native owner callback, call the component's
`applyArtifactDocument(raw): Promise<boolean>`. The panel applies the same
`decodeOwnerArtifactDocument` pipeline: exact current receipt/opaque handle,
revision, scope, action, UTF-8 length, SHA-256 source, inert static HTML block
grammar, or canonical bounded RGBA raster. The controller clones direct owner
delivery and rechecks actual snapshot identity/scope after the digest. Only
actual published and still-authorized tabs remain. `available()` and
`collapsed()` are readonly signals for host layout. `clear()` retires pending
preview and clears documents. A snapshot change invalidates old documents;
a revoked source permission hides source even if preview remains allowed.

Use the original artifact CSS and SVG icons in the existing research.css
assets. The actual static preview groups adjacent table rows, renders text
headings/paragraph/quote/code using Angular templates, and displays verified
RGBA using a native canvas directive. Source text is inert preformatted
content and relative workspace path is never used for file access.

**Current legacy host protocol has no interactive HTML execution or iframe.**
It supports only a closed static HTML document or rasterized SVG. This slice
does not invent HTML/JS execution, URL/resource loads, or a sandbox bypass.
Read-only HTTP preview must not grant a native document capability. A later
reviewed independent interactive owner may extend its protocol; preserve the
current secure static alternative until that capability really exists.

The specs exercise real Web Crypto SHA-256, Angular DOM, tab lifecycle,
revision/authorization loss, inert HTML, verified pixel rendering and stale
digest rejection. The canvas test spies on native drawing calls; it does not
claim real GPU/browser painting or native owner bridge acceptance.
