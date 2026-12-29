param(
    [switch]$RequireNative,
    [string]$PdfiumPath,
    [string]$MpvPath,
    [string]$TesseractPath,
    [string]$TessdataDir,
    [string]$TestPythonPath,
    [string]$TestChromiumPath
)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
function Invoke-CargoChecked([string[]]$Arguments) {
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo command failed (exit $LASTEXITCODE)" }
}
function Resolve-Runtime([string]$Explicit, [string]$EnvValue, [string]$Default) {
    $candidate = $Explicit
    if (-not $candidate) { $candidate = $EnvValue }
    if (-not $candidate -and $Default -and (Test-Path $Default -PathType Leaf)) { $candidate = $Default }
    if (-not $candidate) { return $null }
    if (-not (Test-Path $candidate -PathType Leaf)) { throw "Configured runtime missing: $candidate" }
    return (Resolve-Path $candidate).Path
}
$env:LIT_PDFIUM_PATH = Resolve-Runtime $PdfiumPath $env:LIT_PDFIUM_PATH ''
$env:LIT_MPV_PATH = Resolve-Runtime $MpvPath $env:LIT_MPV_PATH ''
$env:LIT_TESSERACT_PATH = Resolve-Runtime $TesseractPath $env:LIT_TESSERACT_PATH 'runtime/tesseract/tesseract.exe'
$env:LIT_TEST_PYTHON = Resolve-Runtime $TestPythonPath $env:LIT_TEST_PYTHON ''
$env:LIT_TEST_CHROMIUM = Resolve-Runtime $TestChromiumPath $env:LIT_TEST_CHROMIUM ''
if ($TessdataDir) {
    if (-not (Test-Path $TessdataDir -PathType Container)) { throw 'Tessdata directory does not exist' }
    $env:LIT_TESSDATA_DIR = (Resolve-Path $TessdataDir).Path
}
$skips = [System.Collections.Generic.List[string]]::new()
Invoke-CargoChecked @('test','--locked','-p','litshop-core','-p','litshop-external','-p','litshop-import','-p','litshop-sync','-p','litshop-sync-native','-p','litshop-plugins','-p','litshop-mcp','-p','litshop-capture','-p','litshop-citations','-p','litshop-plugin-host','-p','litshop-pdf','-p','litshop-publication','-p','litshop-media','-p','litshop')
Invoke-CargoChecked @('test','--locked','-p','litshop-plugins','--features','test-agent')
# The first Cargo test invocation has prepared pinned DLLs in the profile
# directory. Test binaries live under deps/, so pass their verified adjacent
# profile DLLs explicitly for the ignored native integration test invocations.
$targetBase = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$testProfile = if ($env:CARGO_BUILD_TARGET) { Join-Path $targetBase "$($env:CARGO_BUILD_TARGET)/debug" } else { Join-Path $targetBase 'debug' }
$runtimeQa = @()
if (-not $env:LIT_PDFIUM_PATH) {
    $env:LIT_PDFIUM_PATH = Resolve-Runtime '' '' (Join-Path $testProfile 'pdfium.dll')
    if ($env:LIT_PDFIUM_PATH) {
        if ((Get-FileHash -LiteralPath $env:LIT_PDFIUM_PATH -Algorithm SHA256).Hash.ToLowerInvariant() -ne 'b9324fe77556753e24443b8ff1d03b39a3aa01ccd6e56e7debb82922438e8965') { throw 'Prepared PDFium DLL digest differs' }
        $runtimeQa += @('--runtime','pdfium')
    }
}
if (-not $env:LIT_MPV_PATH) {
    $env:LIT_MPV_PATH = Resolve-Runtime '' '' (Join-Path $testProfile 'libmpv-2.dll')
    if ($env:LIT_MPV_PATH) {
        if ((Get-FileHash -LiteralPath $env:LIT_MPV_PATH -Algorithm SHA256).Hash.ToLowerInvariant() -ne '94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4') { throw 'Prepared libmpv DLL digest differs' }
        $runtimeQa += @('--runtime','mpv')
    }
}
# Formal QA (Python available on the main-only Windows validation runner)
# independently verifies every pinned DLL/notice/reference before loading.
if ($runtimeQa.Count -gt 0 -and (Get-Command python -ErrorAction SilentlyContinue)) {
    & python scripts/verify-windows-runtime.py $testProfile @runtimeQa
    if ($LASTEXITCODE -ne 0) { throw 'Prepared runtime QA failed' }
}

if ($env:LIT_RUN_64MIB_SYNC_TEST -eq '1') {
    Invoke-CargoChecked @('test','--locked','-p','litshop-sync','--test','webdav','--','--ignored','--exact','actual_64mib_note_only_incremental_transfer','--nocapture')
    Invoke-CargoChecked @('test','--locked','-p','litshop-sync','--test','webdav','--','--ignored','--exact','packed_v2_actual_64mib_media_append_faults','--nocapture')
    Invoke-CargoChecked @('test','--locked','-p','litshop-sync','--test','webdav','--','--ignored','--exact','relocation_v3_actual_64mib_media_untouched','--nocapture')
}
if ($env:LIT_PDFIUM_PATH) {
    if ($env:LIT_TEST_PYTHON) {
        Invoke-CargoChecked @('test','--locked','-p','litshop-pdf','--test','pdfium','--','--ignored','--nocapture')
    } else {
        Invoke-CargoChecked @('test','--locked','-p','litshop-pdf','--test','pdfium','--','--ignored','--nocapture','--skip','actual_external_pdf_annotation_interoperability','--skip','actual_external_authored_mixed_page_annotation_reconciliation','--skip','actual_manual_cross_page_body_edit_patch_preserves_external_edition')
        $skips.Add('Independent PDF viewer interoperability (trusted Python with PyMuPDF/pypdf)')
    }
    Invoke-CargoChecked @('test','--locked','-p','litshop','--test','v1_cli','--','--ignored','--exact','cli_remote_only_recovery_reextracts_pdf_fulltext','--nocapture')
} else { $skips.Add('PDFium native reader/export') }
if ($env:LIT_TEST_PYTHON -and $env:LIT_TEST_CHROMIUM) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-pdf','--test','note_html_native','--','--ignored','--nocapture')
} else { $skips.Add('Static note native MathML/image layout (trusted Python Playwright and Chromium)') }
if ($env:LIT_ZOTERO4_FIXTURE_DB) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-import','--test','genuine_zotero_v4','--','--ignored','--nocapture')
}
if ($env:LIT_ZOTERO11_FIXTURE_DB) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-import','--test','genuine_zotero11','--','--ignored','--exact','official_zotero11_migration','--nocapture')
}
if ($env:LIT_ZOTERO11_SCALE_FIXTURE_DB) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-import','--test','genuine_zotero11','--','--ignored','--exact','derived_zotero11_10000_migration','--nocapture')
}
if ($env:LIT_ZOTERO11_RICH_FIXTURE -and $env:LIT_PDFIUM_PATH) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-import','--test','genuine_zotero11_rich','--','--ignored','--nocapture')
}
if ($env:LIT_ZOTERO11_TYPES_FIXTURE) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-import','--test','genuine_zotero11_types','--','--ignored','--nocapture')
}
if ($env:LIT_GENUINE_FORMAT_FIXTURES) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-capture','--test','genuine_formats','--','--ignored','--nocapture')
}
if ($env:LIT_TEST_PYTHON -and $env:LIT_TEST_CHROMIUM) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-publication','--test','native','--','--ignored','--exact','actual_chromium_explicit_hidden_html_semantic_index','--nocapture')
} else { $skips.Add('Independent HTML semantics (trusted Python Playwright and Chromium)') }
if (Get-Command ffprobe -ErrorAction SilentlyContinue) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-publication','--test','native','--','--ignored','--exact','actual_ffprobe_independent_caption_packet_times','--nocapture')
} else { $skips.Add('Independent VTT/SRT packet timestamp verification (ffprobe)') }
if ($env:LIT_TEST_PANDOC) {
    $env:LIT_TEST_PANDOC = Resolve-Runtime $env:LIT_TEST_PANDOC '' ''
    Invoke-CargoChecked @('test','--locked','-p','litshop-citations','--test','pandoc_local','--','--ignored','--nocapture')
    Invoke-CargoChecked @('test','--locked','-p','litshop-citations','--lib','--','--ignored','--exact','connector::tests::actual_operator_selected_backend_http_and_empty_refresh','--nocapture')
}
if ($env:LIT_PDFIUM_PATH -and $env:LIT_TESSERACT_PATH) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-pdf','--test','ocr_native','--','--ignored','--nocapture')
} else { $skips.Add('Tesseract scanned PDF OCR') }
if ($env:LIT_MPV_PATH -and (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    Invoke-CargoChecked @('test','--locked','-p','litshop-media','--test','native','--','--ignored','--nocapture')
} else { $skips.Add('libmpv playback and RGBA/subtitle (requires ffmpeg silent fixture)') }
if (Get-Command python -ErrorAction SilentlyContinue) {
    & python integrations/office/test_apply_citations.py
    if ($LASTEXITCODE -ne 0) { throw 'Offline Office adapter test failed' }
} else { $skips.Add('Offline Office adapter fixtures') }
if ($skips.Count) {
    Write-Warning ('Not executed: ' + ($skips -join '; '))
    if ($RequireNative) { throw 'Required runtime test gate incomplete' }
}
Write-Host 'Windows test script completed. This does not test desktop GUI interactions, actual Zotero performance, external Office hosts, or browser extension installation.'
