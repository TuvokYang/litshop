param([string]$Destination = "", [switch]$Force)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
if (-not $Destination) { $Destination = Join-Path (Get-Location) 'runtime/pdfium' }
$Destination = [IO.Path]::GetFullPath($Destination)
$driveRoot = [IO.Path]::GetPathRoot($Destination)
if ($Destination.TrimEnd([char]92,[char]47) -eq $driveRoot.TrimEnd([char]92,[char]47)) { throw 'Select a dedicated PDFium runtime directory, not a drive root.' }
$Destination = $Destination.TrimEnd([char]92,[char]47)
$parent = [IO.Path]::GetDirectoryName($Destination)
if (-not $parent -or $parent -eq $Destination) { throw 'Select a dedicated PDFium runtime directory, not a drive root.' }
$uri = 'https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz'
# Observed SHA-256 of the upstream release asset, independently computed on a downloaded copy.
# A pinned digest protects reproducibility, not a substitute for publisher signature validation.
$expected = '836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6'
$expectedDll = 'b9324fe77556753e24443b8ff1d03b39a3aa01ccd6e56e7debb82922438e8965'
$dll = Join-Path $Destination 'pdfium.dll'
if (Test-Path -LiteralPath $Destination) {
    if (-not (Test-Path -LiteralPath $Destination -PathType Container)) { throw 'PDFium destination must be a directory.' }
    if ((Get-Item -LiteralPath $Destination -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Choose a dedicated real runtime directory, not a filesystem link.' }
    if (-not $Force -and @(Get-ChildItem -LiteralPath $Destination -Force).Count -gt 0) {
        throw "Existing non-empty runtime at $Destination; inspect it or use -Force explicitly (old directory will be retained as a backup)."
    }
}
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("lit-pdfium-" + [Guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $tmp | Out-Null
$stage = $null
$backup = $null
try {
    $archive = Join-Path $tmp 'pdfium-win-x64.tgz'
    Invoke-WebRequest -Uri $uri -OutFile $archive
    if ((Get-FileHash -Path $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) {
        throw 'Pinned PDFium archive digest mismatch; no DLL installed.'
    }
    $unpack = Join-Path $tmp 'unpacked'
    New-Item -ItemType Directory -Path $unpack | Out-Null
    tar.exe -xzf $archive -C $unpack
    if ($LASTEXITCODE -ne 0) { throw 'PDFium extraction failed.' }
    $source = Join-Path $unpack 'bin/pdfium.dll'
    if (-not (Test-Path $source -PathType Leaf) -or (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedDll) {
        throw 'Expected pinned x64 PDFium DLL missing or digest mismatch.'
    }
    foreach ($file in @('LICENSE','VERSION','args.gn')) {
        if (-not (Test-Path (Join-Path $unpack $file) -PathType Leaf)) { throw "Required upstream metadata/notice $file missing." }
    }
    $notices = Join-Path $unpack 'licenses'
    if (-not (Test-Path $notices -PathType Container) -or @(Get-ChildItem -LiteralPath $notices -File -Recurse).Count -eq 0) {
        throw 'Required upstream third-party license notices missing.'
    }
    # Stage the binary and all original license notices together on the destination volume.
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
    $stage = Join-Path $parent ('.lit-pdfium-stage-' + [Guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath $source -Destination (Join-Path $stage 'pdfium.dll')
    foreach ($file in @('LICENSE','VERSION','args.gn')) {
        Copy-Item -LiteralPath (Join-Path $unpack $file) -Destination (Join-Path $stage $file)
    }
    Copy-Item -LiteralPath $notices -Destination (Join-Path $stage 'licenses') -Recurse
    @("Upstream: $uri", "Archive SHA-256: $expected", "DLL SHA-256: $expectedDll", "Pinned digest is not a publisher signature.") | Set-Content -LiteralPath (Join-Path $stage 'SOURCE.txt') -Encoding UTF8
    if ((Get-FileHash -LiteralPath (Join-Path $stage 'pdfium.dll') -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedDll) {
        throw 'Staged DLL failed verification.'
    }
    if (Test-Path -LiteralPath $Destination) {
        if (-not (Test-Path -LiteralPath $Destination -PathType Container)) { throw 'Destination changed; refusing replacement.' }
        if ((Get-Item -LiteralPath $Destination -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Destination changed to link; refusing replacement.' }
        if (-not $Force -and @(Get-ChildItem -LiteralPath $Destination -Force).Count -gt 0) { throw 'Destination changed; use -Force only after review.' }
        # Preserve even an existing empty/older directory until the staged installation commits.
        $backup = Join-Path $parent (([IO.Path]::GetFileName($Destination)) + '.previous-' + [Guid]::NewGuid().ToString())
        [IO.Directory]::Move($Destination,$backup)
    }
    try {
        [IO.Directory]::Move($stage,$Destination)
        $stage = $null
    } catch {
        if ($backup -and -not (Test-Path -LiteralPath $Destination)) { [IO.Directory]::Move($backup,$Destination); $backup=$null }
        throw
    }
    Write-Host "Pinned PDFium 8179 x64 installed at $dll with upstream LICENSE, licenses/ and version metadata."
    if ($backup) { Write-Host "Previous dedicated runtime retained at $backup" }
    Write-Host "Set LIT_PDFIUM_PATH to that DLL or pass -PdfiumPath to build-windows.ps1."
}
finally {
    if ($stage -and (Test-Path $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
