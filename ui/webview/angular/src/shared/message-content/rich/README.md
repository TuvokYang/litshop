# Closed rich content projection

The rich slice accepts typed fenced/inline blocks from the already bounded
message parser. Call `projectRichFences(inputs)` **once per message** (original
source order), not once per fence; it limits total source bytes, safe tree
nodes/depth and the number of specials (32). Render the returned sealed
projections with `<lit-rich-fence [projection]="p"/>`.

Inputs:

- `{language:'latex'|'tex',source}`: actual KaTeX, trust disabled, strict errors,
  maxExpand 256, maxSize 10, fresh macros and MathML only. parse5 creates an
  inert AST; only the closed MathML element/attribute grammar is transferred.
- `{language:'svg',source}`: the existing closed SVG tag, numeric/color/path,
  dimension, transform and attribute grammar. No URLs, animation, references,
  external images, script, styles, arbitrary event attributes or foreign HTML.
- `{language:'png',source}` or `{kind:'inline-image',source:src,alt}`:
  reuse the original `checkedInlinePng` (canonical base64, PNG signature,
  chunk CRC/ordering, static chunks, byte/pixel limits). The inline path
  never normalizes arbitrary URLs. Failed images never create an img.
- HTML fences: closed static HTML, using parse5's inert AST and the
  same safe structural tag/layout grammar as the archived renderer.
  Exact source token coverage rejects parser-discarded wrappers,
  ambiguous rewrites or unknown markup. Arbitrary class/style/id/event
  attributes, scripts, forms, URLs and remote resources are rejected as
  complete literal source, not silently stripped. Checked inline PNG and
  sealed SVG may reuse their existing validators inside this static tree.
  There is no active HTML/JS runtime or remote fetching. Unfenced raw
  markup remains literal; full artifact viewing is a separate authority.
- Other fenced code: inert literal code with syntax label.

Include the existing `static/rich-content.css` to preserve rich math/SVG/image
sizes and styles. The MathML/SVG/static HTML directive materializes only immutable trees
issued by the parser itself using native namespace DOM nodes. It does not parse
markup in the DOM, inject HTML, bypass the Angular URL sanitizer, or call the
old full Markdown DOM renderer. PNG and fallback are declarative templates;
forged projections fail closed. Shared source limits and grammars mirror the
existing rich-content.ts; PNG validation is linked directly rather than copied.

Full HTML artifact, mixed-run inline image layout, and plain inline SVG mapping
remain the responsibility of MessageBody/host integration. These tests prove
bounded AST and actual Angular DOM node output, not physical browser layout or
remote content behavior.
