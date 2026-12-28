#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo test --locked -p litshop-core -p litshop-external -p litshop-import -p litshop-sync -p litshop-sync-native -p litshop-plugins -p litshop-mcp -p litshop-capture -p litshop-citations -p litshop-plugin-host -p litshop-pdf -p litshop-publication -p litshop-media -p litshop
cargo test --locked -p litshop-plugins --features test-agent
if [[ "${LIT_RUN_64MIB_SYNC_TEST:-0}" == 1 ]]; then
    cargo test --locked -p litshop-sync --test webdav -- --ignored --exact actual_64mib_note_only_incremental_transfer --nocapture
    cargo test --locked -p litshop-sync --test webdav -- --ignored --exact packed_v2_actual_64mib_media_append_faults --nocapture
fi
if [[ -n "${LIT_PDFIUM_PATH:-}" ]]; then
    if [[ -n "${LIT_TEST_PYTHON:-}" ]]; then
        cargo test --locked -p litshop-pdf --test pdfium -- --ignored --nocapture
    else
        cargo test --locked -p litshop-pdf --test pdfium -- --ignored --nocapture --skip actual_external_pdf_annotation_interoperability --skip actual_external_authored_mixed_page_annotation_reconciliation
        echo "Independent PDF annotation interoperability not run: set LIT_TEST_PYTHON to trusted Python with PyMuPDF/pypdf." >&2
    fi
    cargo test --locked -p litshop --test v1_cli -- --ignored --exact cli_remote_only_recovery_reextracts_pdf_fulltext --nocapture
else
    echo "Native PDF runtime tests not run: set LIT_PDFIUM_PATH to the pinned PDFium library." >&2
fi
if [[ -n "${LIT_TEST_PYTHON:-}" && -n "${LIT_TEST_CHROMIUM:-}" ]]; then
    cargo test --locked -p litshop-pdf --test note_html_native -- --ignored --nocapture
else
    echo "Native static note layout not run: set trusted Playwright Python and Chromium paths." >&2
fi
if [[ -n "${LIT_ZOTERO4_FIXTURE_DB:-}" ]]; then
    cargo test --locked -p litshop-import --test genuine_zotero_v4 -- --ignored --nocapture
fi
if [[ -n "${LIT_ZOTERO11_FIXTURE_DB:-}" ]]; then
    cargo test --locked -p litshop-import --test genuine_zotero11 -- --ignored --nocapture
fi
if [[ -n "${LIT_GENUINE_FORMAT_FIXTURES:-}" ]]; then
    cargo test --locked -p litshop-capture --test genuine_formats -- --ignored --nocapture
fi
if command -v python3 >/dev/null && [[ -f integrations/office/test_apply_citations.py ]]; then
    python3 integrations/office/test_apply_citations.py
fi
if command -v soffice >/dev/null && command -v python3 >/dev/null && [[ -f integrations/office/test_headless_libreoffice.py ]]; then
    python3 integrations/office/test_headless_libreoffice.py
else
    echo "Real headless LibreOffice interoperability test not run: install LibreOffice." >&2
fi
if [[ -n "${LIT_PDFIUM_PATH:-}" && -n "${LIT_TESSERACT_PATH:-}" ]]; then
    cargo test --locked -p litshop-pdf --test ocr_native -- --ignored --nocapture
else
    echo "Native OCR runtime tests not run: configure PDFium and absolute local Tesseract path." >&2
fi
if [[ -n "${LIT_MPV_PATH:-}" ]] && command -v ffmpeg >/dev/null; then
    cargo test --locked -p litshop-media --test native -- --ignored --nocapture
else
    echo "Native media runtime tests not run: configure libmpv and ffmpeg for silent fixture." >&2
fi
