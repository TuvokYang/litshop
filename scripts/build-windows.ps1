# Legacy convenience wrapper. The normal build is Cargo or build-windows.cmd;
# no PowerShell execution-policy changes or separate runtime scripts required.
param([switch]$CliOnly, [switch]$Debug, [string]$PdfiumPath, [string]$MpvPath)
$ErrorActionPreference = 'Stop'
if ($PdfiumPath) {
    $env:LIT_PDFIUM_PATH = (Resolve-Path -LiteralPath $PdfiumPath).Path
    Write-Warning 'Explicit PDFium runtime is local-only; keep LIT_PDFIUM_PATH set when launching.'
}
if ($MpvPath) {
    $env:LIT_MPV_PATH = (Resolve-Path -LiteralPath $MpvPath).Path
    Write-Warning 'Explicit libmpv runtime is local-only; keep LIT_MPV_PATH set when launching.'
}
$buildArgs = @()
if ($Debug) { $buildArgs += '--debug' }
if ($CliOnly) { $buildArgs += '--cli-only' }
& (Join-Path $PSScriptRoot 'build-windows.cmd') @buildArgs
if ($LASTEXITCODE -ne 0) { throw "Windows Cargo build or PE verification failed ($LASTEXITCODE)" }
