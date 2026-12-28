param([string]$Destination="",[switch]$Force)
$ErrorActionPreference='Stop'
Set-Location (Join-Path $PSScriptRoot '..')
if (-not $Destination) { $Destination=Join-Path (Get-Location) 'runtime/mpv' }
$Destination=[IO.Path]::GetFullPath($Destination)
if ((Test-Path -LiteralPath $Destination) -and -not $Force) { throw "Destination exists: $Destination; inspect first or use -Force explicitly." }
$uri='https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip'
# Observed upstream release ZIP digest; reproducibility pin, not publisher signature.
$expected='8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce'
$manifest=Join-Path $PSScriptRoot 'mpv-0.42.0-lgpl-runtime.sha256'
$expectedFiles=@{}
foreach($line in (Get-Content -LiteralPath $manifest)){
    if($line -notmatch '^([0-9a-f]{64})  ([a-zA-Z0-9._/-]+)$'){throw 'Invalid pinned libmpv manifest'}
    $hash=$Matches[1];$relative=$Matches[2]
    if($relative.StartsWith('/') -or $relative.Split('/') -contains '..' -or $expectedFiles.ContainsKey($relative)){throw 'Unsafe or duplicate libmpv path'}
    $expectedFiles[$relative]=$hash
}
if($expectedFiles.Count -ne 10){throw 'Incomplete pinned libmpv release manifest'}
$parent=Split-Path -Parent $Destination
if(-not $parent){throw 'Installation destination must be a directory below a parent'}
New-Item -ItemType Directory -Path $parent -Force | Out-Null
# Staging and prior backup are siblings for same-volume rename. Never merge
# stale DLLs from an existing directory into an independently verified runtime.
$tmp=Join-Path $parent ('.lit-mpv-stage-'+[Guid]::NewGuid().ToString())
$prior=$null
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $archive=Join-Path $tmp 'libmpv.zip'
    Invoke-WebRequest -Uri $uri -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) { throw 'Pinned libmpv archive hash mismatch; nothing installed.' }
    $unpack=Join-Path $tmp 'unpack'
    Expand-Archive -LiteralPath $archive -DestinationPath $unpack
    $files=@(Get-ChildItem -LiteralPath $unpack -File -Recurse -Force)
    if($files.Count -ne $expectedFiles.Count){throw 'Unpacked libmpv member count differs'}
    foreach($relative in $expectedFiles.Keys){
        $path=Join-Path $unpack $relative
        if(-not (Test-Path -LiteralPath $path -PathType Leaf)){throw "Missing libmpv release member: $relative"}
        $member=Get-Item -LiteralPath $path
        if(($member.Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedFiles[$relative]){throw "Unsafe or changed libmpv member: $relative"}
    }
    foreach($item in (Get-ChildItem -LiteralPath $unpack -Recurse -Force)){
        if($item.Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Reparse point in runtime tree'}
    }
    Copy-Item -LiteralPath $manifest -Destination (Join-Path $unpack 'UPSTREAM-SHA256SUMS.txt')
    @("Upstream release URL: $uri","Archive SHA-256: $expected","All ten original members independently hash checked; retain complete upstream LICENSE.LGPL, headers, libbluray JARs, import library and runtime DLL.","This is a local runtime install, not a legal distribution/complete corresponding source determination.") | Set-Content -LiteralPath (Join-Path $unpack 'SOURCE.txt') -Encoding UTF8
    if(Test-Path -LiteralPath $Destination){
        if((Get-Item -LiteralPath $Destination).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Refusing to replace a reparse-point runtime directory'}
        if(-not $Force){throw 'Destination appeared during installation; no replacement authorized'}
        $prior=Join-Path $parent ((Split-Path -Leaf $Destination)+'.prior-'+[Guid]::NewGuid().ToString())
        Move-Item -LiteralPath $Destination -Destination $prior
    }
    try{Move-Item -LiteralPath $unpack -Destination $Destination}
    catch{
        if($prior -and (Test-Path -LiteralPath $prior) -and -not (Test-Path -LiteralPath $Destination)){Move-Item -LiteralPath $prior -Destination $Destination}
        throw
    }
    Write-Host "Installed pinned libmpv v0.42.0 runtime at $Destination (all ten upstream members verified)"
    if($prior){Write-Host "Previous runtime retained: $prior"}
    Write-Host "Set LIT_MPV_PATH to $(Join-Path $Destination 'libmpv-2.dll') before launching the application."
    Write-Warning 'Preserving upstream notices is not a complete LGPL/corresponding-source redistribution clearance.'
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
