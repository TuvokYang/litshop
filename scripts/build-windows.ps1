param([switch]$CliOnly, [switch]$Debug, [string]$PdfiumPath, [string]$MpvPath)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
  throw 'Install stable Rust via https://rustup.rs/ and Visual Studio Build Tools with Desktop development with C++ and Windows SDK.'
}
$profileArgs = @()
$profileDir = 'debug'
if (-not $Debug) { $profileArgs = @('--release'); $profileDir = 'release' }
if ($CliOnly) {
  cargo build --locked -p litshop @profileArgs
  if ($LASTEXITCODE -ne 0) { throw 'CLI build failed' }
} else {
  if (-not $Debug -and -not $env:GPUI_FXC_PATH -and -not (Get-Command fxc.exe -ErrorAction SilentlyContinue)) {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    if (Test-Path $kits) {
      $fxc = Get-ChildItem -Path $kits -Filter 'fxc.exe' -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Name -eq 'x64' } |
        Sort-Object FullName -Descending | Select-Object -First 1
      if ($fxc) { $env:GPUI_FXC_PATH = $fxc.FullName }
    }
  }
  # Resolve the CLI + GPUI dependency/feature graph in one Cargo invocation.
  # Sequential builds can repeatedly recompile shared crates with a different
  # feature union and are slower; both executables must be from the same graph.
  cargo build --locked -p litshop -p litshop-gui @profileArgs
  if ($LASTEXITCODE -ne 0) { throw 'Unified CLI and GPUI build failed' }
}
# Verify actual PE fields even for a local build with no Python installed.
# An accidental Windows CUI GUI would otherwise allocate a terminal on
# Explorer launch; this is required for both debug and release.
function Assert-PeSubsystem([string]$Executable, [UInt16]$Expected) {
  $path = (Resolve-Path -LiteralPath $Executable).Path
  $stream = [IO.File]::OpenRead($path)
  $reader = [IO.BinaryReader]::new($stream)
  try {
    if ($stream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5A4D) { throw "Not an MZ executable: $Executable" }
    $stream.Position = 0x3c
    $pe = [long]$reader.ReadUInt32()
    if ($pe -lt 64 -or $pe + 24 -gt $stream.Length) { throw "Malformed PE header: $Executable" }
    $stream.Position = $pe
    if ($reader.ReadUInt32() -ne 0x4550) { throw "Invalid PE signature: $Executable" }
    $stream.Position = $pe + 20
    $optionalSize = $reader.ReadUInt16()
    $characteristics = $reader.ReadUInt16()
    if (($characteristics -band 2) -eq 0 -or ($characteristics -band 0x2000) -ne 0) { throw "PE is not an executable: $Executable" }
    if ($optionalSize -lt 70 -or $pe + 24 + $optionalSize -gt $stream.Length) { throw "Truncated optional PE header: $Executable" }
    $magic = $reader.ReadUInt16()
    if ($magic -ne 0x10b -and $magic -ne 0x20b) { throw "Invalid optional PE header: $Executable" }
    $stream.Position = $pe + 24 + 68
    $subsystem = $reader.ReadUInt16()
    if ($subsystem -ne $Expected) { throw "$Executable PE subsystem must be $Expected, found $subsystem" }
    Write-Host "$Executable PE subsystem: $subsystem"
  } finally {
    $reader.Dispose()
    $stream.Dispose()
  }
}
Assert-PeSubsystem "target/$profileDir/litshop.exe" 3
if (-not $CliOnly) { Assert-PeSubsystem "target/$profileDir/litshop-gui.exe" 2 }
if (-not $PdfiumPath -and $env:LIT_PDFIUM_PATH) { $PdfiumPath = $env:LIT_PDFIUM_PATH }
if (-not $PdfiumPath -and (Test-Path 'runtime/pdfium/pdfium.dll')) { $PdfiumPath = (Resolve-Path 'runtime/pdfium/pdfium.dll').Path }
if ($PdfiumPath) {
  if (-not (Test-Path $PdfiumPath -PathType Leaf)) { throw 'PDFium DLL path is invalid' }
  $PdfiumPath = (Resolve-Path -LiteralPath $PdfiumPath).Path
  $pdfiumSource = Split-Path -Parent $PdfiumPath
  $pdfiumDigest = (Get-FileHash -LiteralPath $PdfiumPath -Algorithm SHA256).Hash.ToLowerInvariant()
  $pdfiumOut = "target/$profileDir/pdfium.dll"
  if (-not (Test-Path -LiteralPath $pdfiumOut) -or (Resolve-Path -LiteralPath $pdfiumOut).Path -ne $PdfiumPath) { Copy-Item -LiteralPath $PdfiumPath -Destination $pdfiumOut -Force }
  if ((Get-FileHash -LiteralPath $pdfiumOut -Algorithm SHA256).Hash.ToLowerInvariant() -ne $pdfiumDigest) { throw 'PDFium output digest differs from input' }
  # Keep the redistributable notices tied to the exact DLL digest. Custom
  # runtimes may be used locally, but absence of notices is not permission
  # to redistribute or to call the ABI/runtime package verified.
  $pinnedPdfiumDigest = 'b9324fe77556753e24443b8ff1d03b39a3aa01ccd6e56e7debb82922438e8965'
  $expectedNotices = @{}
  foreach ($line in (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'pdfium-8179-notices.sha256'))) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    if ($line -notmatch '^([0-9a-f]{64})  ([a-zA-Z0-9._/-]+)$') { throw 'Invalid pinned PDFium notice manifest' }
    $hash = $Matches[1]; $relative = $Matches[2]
    if ($relative.StartsWith('/') -or $relative.Split('/') -contains '..' -or $expectedNotices.ContainsKey($relative)) { throw 'Unsafe or duplicate PDFium notice path' }
    $expectedNotices[$relative] = $hash
  }
  if ($expectedNotices.Count -ne 21) { throw 'Incomplete pinned upstream PDFium notice manifest' }
  $sourceProvenance = Join-Path $pdfiumSource 'SOURCE.txt'
  $noticesValid = ($pdfiumDigest -eq $pinnedPdfiumDigest) -and (Test-Path -LiteralPath $sourceProvenance -PathType Leaf)
  if ($noticesValid) {
    foreach ($relative in $expectedNotices.Keys) {
      $notice = Join-Path $pdfiumSource $relative
      if (-not (Test-Path -LiteralPath $notice -PathType Leaf) -or (Get-FileHash -LiteralPath $notice -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedNotices[$relative]) {
        $noticesValid = $false; break
      }
    }
  }
  $noticeState = 'unverified runtime notices; local use only'
  if ($noticesValid) {
    $noticesTarget = "target/$profileDir/pdfium-notices-$pdfiumDigest"
    New-Item -ItemType Directory -Path $noticesTarget -Force | Out-Null
    foreach ($relative in $expectedNotices.Keys) {
      $copy = Join-Path $noticesTarget $relative
      New-Item -ItemType Directory -Path (Split-Path -Parent $copy) -Force | Out-Null
      if (-not (Test-Path -LiteralPath $copy)) { Copy-Item -LiteralPath (Join-Path $pdfiumSource $relative) -Destination $copy }
      if (-not (Test-Path -LiteralPath $copy -PathType Leaf) -or (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedNotices[$relative]) {
        throw "PDFium notice copy missing or differs: $relative"
      }
    }
    $provenanceCopy = Join-Path $noticesTarget 'SOURCE.txt'
    if (-not (Test-Path -LiteralPath $provenanceCopy)) { Copy-Item -LiteralPath $sourceProvenance -Destination $provenanceCopy }
    if ((Get-FileHash -LiteralPath $provenanceCopy -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $sourceProvenance -Algorithm SHA256).Hash) { throw 'PDFium local provenance differs; review earlier build output' }
    $noticeState = "pinned DLL and complete independently hash-checked upstream notice set: $noticesTarget"
  } else {
    Write-Warning 'PDFium DLL or upstream notice set is not the pinned complete runtime. Local build may proceed; do not redistribute it as a verified runtime package.'
  }
  @("DLL SHA-256: $pdfiumDigest", "Notices: $noticeState") | Set-Content -LiteralPath "target/$profileDir/pdfium-runtime-reference.txt" -Encoding UTF8
} elseif (-not $CliOnly) {
  Write-Warning 'Native PDF reader needs pinned PDFium 8179 runtime. Run scripts/install-pdfium-windows.ps1, then rebuild or set LIT_PDFIUM_PATH.'
}
if (-not $MpvPath -and $env:LIT_MPV_PATH) { $MpvPath = $env:LIT_MPV_PATH }
if (-not $MpvPath -and (Test-Path 'runtime/mpv/libmpv-2.dll')) { $MpvPath = (Resolve-Path 'runtime/mpv/libmpv-2.dll').Path }
if ($MpvPath) {
  if (-not (Test-Path -LiteralPath $MpvPath -PathType Leaf)) { throw 'libmpv DLL path is invalid' }
  $MpvPath = (Resolve-Path -LiteralPath $MpvPath).Path
  $mpvSource = Split-Path -Parent $MpvPath
  $mpvDigest = (Get-FileHash -LiteralPath $MpvPath -Algorithm SHA256).Hash.ToLowerInvariant()
  $expectedMpv = @{}
  foreach ($line in (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'mpv-0.42.0-lgpl-runtime.sha256'))) {
    if ($line -notmatch '^([0-9a-f]{64})  ([a-zA-Z0-9._/-]+)$') { throw 'Invalid pinned libmpv manifest' }
    $hash = $Matches[1]; $relative = $Matches[2]
    if ($relative.StartsWith('/') -or $relative.Split('/') -contains '..' -or $expectedMpv.ContainsKey($relative)) { throw 'Unsafe or duplicate libmpv release path' }
    $expectedMpv[$relative] = $hash
  }
  if ($expectedMpv.Count -ne 10) { throw 'Incomplete pinned libmpv release manifest' }
  $pinnedMpv = ($mpvDigest -eq $expectedMpv['libmpv-2.dll'])
  if ($pinnedMpv) {
    foreach ($relative in $expectedMpv.Keys) {
      $member = Join-Path $mpvSource $relative
      if (-not (Test-Path -LiteralPath $member -PathType Leaf) -or ((Get-Item -LiteralPath $member).Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-FileHash -LiteralPath $member -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedMpv[$relative]) {
        $pinnedMpv = $false; break
      }
    }
  }
  $mpvState='custom/incomplete runtime; local use only; no verified upstream notice set'
  $runtimeFiles=@()
  if ($pinnedMpv) {
    # Stage only pinned runtime DLL and optional upstream Blu-ray companion JARs.
    # Keep all other original release members in digest-bound notice directory.
    $mpvNotices = "target/$profileDir/mpv-notices-$mpvDigest"
    New-Item -ItemType Directory -Path $mpvNotices -Force | Out-Null
    foreach ($relative in $expectedMpv.Keys) {
      $member = Join-Path $mpvSource $relative
      if ($relative -eq 'libmpv-2.dll' -or $relative.EndsWith('.jar')) {
        $copy = Join-Path "target/$profileDir" $relative
        if (-not (Test-Path -LiteralPath $copy) -or (Resolve-Path -LiteralPath $copy).Path -ne (Resolve-Path -LiteralPath $member).Path) { Copy-Item -LiteralPath $member -Destination $copy -Force }
        if ((Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedMpv[$relative]) { throw "libmpv runtime copy differs: $relative" }
        $runtimeFiles += "$($expectedMpv[$relative])  $relative"
      }
      # DLL appears once in executable directory; every other release member is retained.
      if ($relative -ne 'libmpv-2.dll') {
        $copy = Join-Path $mpvNotices $relative
        New-Item -ItemType Directory -Path (Split-Path -Parent $copy) -Force | Out-Null
        if (-not (Test-Path -LiteralPath $copy)) { Copy-Item -LiteralPath $member -Destination $copy }
        if (-not (Test-Path -LiteralPath $copy -PathType Leaf) -or (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedMpv[$relative]) { throw "libmpv notice copy differs: $relative" }
      }
    }
    $manifestSource=Join-Path $PSScriptRoot 'mpv-0.42.0-lgpl-runtime.sha256'
    $manifestDest=Join-Path $mpvNotices 'UPSTREAM-SHA256SUMS.txt'
    if (-not (Test-Path -LiteralPath $manifestDest)) { Copy-Item -LiteralPath $manifestSource -Destination $manifestDest }
    if ((Get-FileHash -LiteralPath $manifestDest -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $manifestSource -Algorithm SHA256).Hash) { throw 'Pinned libmpv manifest copy differs' }
    $mpvState="all ten exact upstream release members verified; notices at $mpvNotices; corresponding-source/redistribution review still required"
  } else {
    # The selected custom DLL is an explicit local-use runtime. Do not
    # copy every unrelated sibling DLL from an unverified folder; users with
    # additional dependencies should keep their reviewed runtime in its own folder.
    $member=Get-Item -LiteralPath $MpvPath
    if ($member.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unsafe runtime member: $($member.Name)" }
    $copy=Join-Path "target/$profileDir" $member.Name
    if (-not (Test-Path -LiteralPath $copy) -or (Resolve-Path -LiteralPath $copy).Path -ne $member.FullName) { Copy-Item -LiteralPath $member.FullName -Destination $copy -Force }
    if ((Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -ne $mpvDigest) { throw "Custom libmpv runtime copy differs: $($member.Name)" }
    $runtimeFiles+="$mpvDigest  $($member.Name)"
    Write-Warning 'Custom or incomplete libmpv source; local use only. No verified redistribution notice set.'
  }
  @("Selected DLL SHA-256: $mpvDigest","State: $mpvState","Pinned upstream archive SHA-256: 8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce","Copied runtime members:") + $runtimeFiles | Set-Content -LiteralPath "target/$profileDir/mpv-runtime-reference.txt" -Encoding UTF8
  Write-Warning 'Use a fresh output folder when staging a package; other pre-existing DLLs are not verified by this build. Native runtime hashes/notices are provenance, not LGPL corresponding-source and redistribution clearance.'
} elseif (-not $CliOnly) {
  Write-Warning 'Internal multimedia needs libmpv client API 2.x. Run scripts/install-mpv-windows.ps1 or set LIT_MPV_PATH.'
}
Write-Host "Build output: target/$profileDir/"
