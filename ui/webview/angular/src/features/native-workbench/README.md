# Native WebView read bridge (Angular)

Private native source reviewed: the existing native host integration checkout,
including the physical WebView2 custom protocol, native reader and task
transport. This adapter is intentionally not enabled by the ordinary HTTP
preview and does not replace or modify the shared BrowserReadHost decoder.

The canonical private top-level document must bind
connectPrivateNativeWorkbench(window, document) synchronously before
Angular application startup. Supply the resulting reader port as
NATIVE_READER_OWNER_PORT; a single NativeReaderStore for this mounted native
owner also supplies createReadHost(store) to the BROWSER_READ_HOST provider.
BrowserWorkbenchStore and ReadOnlyLibraryPort consume the subtype without
receiving raw reader projections. Project page continuation is available
via native projectsPage(token); existing common ProjectPage UI does not yet
expose that token as a control. Native library page continuation is already
compatible with the common LibraryPage contract.

If native task controls are mounted, bind the actual NativeTaskTransport
beginRead() closure via bindNativeTaskReadFence **before** the first read.
Do not manufacture task offer IDs. Only the actual successful private
custom-protocol response header can correlate that read. The native owner
still independently checks the surface and task admission. This visible
read bridge exposes no task execution, chat creation, HTTP search/restore,
or arbitrary settings/file routes. Agent settings read capability alone is
not a settings UI or callable action.

The native reader projection is held by NativeReaderStore; ordinary library
metadata is returned in the existing strict DTO without any private field.
Show real native attachment choices in the inspector projection slot; clicking
the actual choice is the separate trusted one-use native reader intent.
Every other actual non-capabilities native read retires those choices.
Ready/resume must reissue the exact current native selected-row read, not
replay a previously consumed opaque alias.

Tests run against explicit transport doubles using the exact reviewed
route/header/DTO contract, and existing inherited decoders. They establish
the Angular adapter boundary, not physical WebView2 opening, native task
admission or installed production GPUI packaging.
