# Manual CNKI / IEEE Xplore acquisition

The native literature search includes an owner-initiated manual mode for
providers requiring a normal browser session. It is not an unattended
search API, web scraper, embedded browser, CAPTCHA solver, proxy bypass,
or subscription bypass.

## Provider routes

- [中国知网 CNKI](https://www.cnki.net/): the official homepage. A location
  dependent redirect (such as the official overseas service) may occur
  in the actual browser. No private KNS request or guessed query URL is
  constructed.
- [IEEE Xplore](https://ieeexplore.ieee.org/): the official library,
  identified by [IEEE's own overview](https://innovate.ieee.org/about-the-ieee-xplore-digital-library/).
  IEEE's [search help](https://ieeexplore.ieee.org/Xplorehelp/searching-ieee-xplore/global-search)
  explains its normal browser search/interface and subscription access.
  No private API or undocumented URL encoding is assumed.

The reviewed query remains separate literal text, with its own Copy action.
The explicit Open action hands only the fixed official HTTPS home URL to
the OS default browser through GPUI's platform URL opener. No Agent URL,
token, query, shell command, or credential enters that launch. The browser
controls redirects, login, institutional authorization and challenge UI.
The owner manually pastes/searches and completes any real site CAPTCHA.
No litshop credentials are sent to either provider.

## Capture to the reviewed library collection

1. Choose the intended collection in the native acquisition dialog.
2. Explicitly connect the local browser connector. Its ephemeral token
   and port are supplied only to the owner; copy the token to your installed
   litshop extension. Install the existing Chrome/Edge/Firefox extension
   following `integrations/browser/README.md`. Reload/upgrade the unpacked
   extension to version 0.4.0 (older authenticated snapshots are refused
   in new provider captures). The extension has no broad
   website host permission and runs only on the tab after the owner's Save
   click.
3. Open the intended scholarly article after completing any website login
   or validation yourself; click the extension's Save. The provider page
   must expose article-specific bibliographic signals; plain search,
   authentication, and challenge pages are not captured as papers.
4. The capture can include PDF bytes only if the browser can actually
   access the explicitly identified PDF with its authorized session.
   PDF delivery requests do not follow redirects or cross origins. A
   protected or unidentifiable PDF is not synthesized. If the normal
   publisher browser workflow provides a legitimate download, import
   that file with litshop's ordinary attachment/import operations.
5. The single native owner verifies the exact library scope and
   collection ID, organization revision, and historical collection path.
   The selected collection membership is written before the unit's first
   authoritative publication. A stale collection or changed service scope
   refuses capture; stop the old connector and explicitly reconnect with
   the newly reviewed target. The opaque capture scope includes the
   destination so a pending capture cannot be silently replayed into
   another collection. Existing committed units and idempotent recovery
   retain their identities.

For known provider hosts the extension captures bibliographic metadata and
possible authorized PDF, not the authenticated HTML shell, form contents,
page selections, or private delivery locator. Unknown query parameters
are omitted from saved URLs by both browser and native provider URL
sanitization; the native owner also refuses old provider HTML snapshots
and accepts only the actual source URL and known bibliographic fields
for these provider captures. CNKI article URLs may retain only strictly
formed dbcode, dbname, or filename bibliographic coordinates; direct PDF
viewer delivery paths are not persisted. This conservative policy can
omit metadata or attachment from pages that do not expose usable scholarly
identifiers. It does not promise every provider article format is supported.

The existing browser connector's local capture/upload, collection
membership, and replay tests use only synthetic data. There is no live
CNKI account, institutional IEEE subscription, real challenge, or
installed browser toolbar claim. External browser operations remain
manual. Native Windows browser activation needs desktop acceptance.
