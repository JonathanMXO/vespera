#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [string]$RuntimePath,
    [string]$LauncherPath,
    [string]$ShaderReplacePath,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'target\release-pkg'
$name = 'Vespera-windows-x64.zip'
if (!$RuntimePath) {
    $target = if ($env:CARGO_TARGET_DIR) {
        [IO.Path]::Combine($repo, $env:CARGO_TARGET_DIR)
    } else { Join-Path $repo 'target' }
    $RuntimePath = Join-Path $target 'release\vespera.exe'
    if (![IO.File]::Exists($RuntimePath)) { $RuntimePath = Join-Path $target 'release\larp.exe' }
}
if (!$LauncherPath) { $LauncherPath = Join-Path $repo 'target\launcher\vespera-launcher.exe' }
if ((Split-Path -Leaf $RuntimePath) -notin 'larp.exe', 'vespera.exe' -or
    (Split-Path -Leaf $LauncherPath) -ne 'vespera-launcher.exe') {
    throw 'Expected a compiled larp.exe or vespera.exe and vespera-launcher.exe.'
}

# Each key is the complete ZIP entry. No staging directory, glob or recursive copy.
$files = [ordered]@{
    'bin/vespera.exe' = $RuntimePath
    'vespera-launcher.exe' = $LauncherPath
    'README.md' = Join-Path $repo 'README.md'
    'README.es.md' = Join-Path $repo 'README.es.md'
    'CREDITS.md' = Join-Path $repo 'CREDITS.md'
    'CREDITS_LARP_DILIH.md' = Join-Path $repo 'CREDITS_LARP_DILIH.md'
    'LICENSE' = Join-Path $repo 'LICENSE'
    'controls.ini' = Join-Path $repo 'docs\vespera\controls.ini'
    'notices/D3D12MA-LICENSE.txt' = Join-Path $repo 'crates\larp-gpu\d3d12ma\LICENSE.txt'
    'notices/D3D12MA-NOTICES.txt' = Join-Path $repo 'crates\larp-gpu\d3d12ma\NOTICES.txt'
    'notices/NIS-LICENSE.txt' = Join-Path $repo 'crates\larp-gpu\src\nis\LICENSE.txt'
}
$profiles = @(
    '1-Select-Game-Folder.bat',
    '3-Play-SeriesS-KBM.bat', '3-Play-SeriesX-KBM.bat',
    '4-Play-SeriesS-Gamepad-Xbox.bat', '4-Play-SeriesX-Gamepad-Xbox.bat',
    '5-Play-SeriesS-Gamepad-PS.bat', '5-Play-SeriesX-Gamepad-PS.bat'
)
foreach ($profile in $profiles) { $files.Add($profile, (Join-Path $repo "docs\launchers\$profile")) }
# The replacement shaders the runtime needs for RT (it stops at startup
# without them), compiled by apps/larp/build.rs from this tree's own sources
# into target\shader-replace. Each entry is named from a source under
# shaders\replace, never from what the output folder happens to hold:
# <name>.<stage>.hlsl gives <name>.<stage>.dxil, and a .views or .interface
# file beside a source is copied as it is.
if (!$ShaderReplacePath) { $ShaderReplacePath = Join-Path $repo 'target\shader-replace' }
$compiled = @{}
foreach ($source in Get-ChildItem -LiteralPath (Join-Path $repo 'shaders\replace') -File) {
    $leaf = switch ($source.Extension) {
        '.hlsl' { [IO.Path]::ChangeExtension($source.Name, '.dxil') }
        { $_ -in '.views', '.interface' } { $source.Name }
        default { $null }
    }
    if (!$leaf) { continue }
    $entry = "bin/shader-replace/$leaf"
    $files.Add($entry, (Join-Path $ShaderReplacePath $leaf))
    $compiled[$entry] = $source
}
$emptyDirs = @('cache/', 'data/', 'logs/', 'screenshots/')
$manifest = @($files.Keys) + $emptyDirs
foreach ($entry in @($files.Keys)) {
    $path = $files[$entry]
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) {
        if ($DryRun -and ($entry -in 'bin/vespera.exe', 'vespera-launcher.exe' -or $compiled.ContainsKey($entry))) { continue }
        if ($compiled.ContainsKey($entry)) { throw "Missing compiled shader $entry ($path): run cargo build --release -p larp" }
        throw "Missing release input for $entry ($path)"
    }
    if ($compiled.ContainsKey($entry)) {
        # A compiled file is no older than its source; a copied one is its source.
        $source = $compiled[$entry]
        $stale = if ($source.Extension -eq '.hlsl') { [IO.File]::GetLastWriteTimeUtc($path) -lt $source.LastWriteTimeUtc }
            else { (Get-FileHash -LiteralPath $path).Hash -ne (Get-FileHash -LiteralPath $source.FullName).Hash }
        if ($stale) { throw "Compiled shader behind its source: $entry ($path): run cargo build --release -p larp" }
    }
    $file = Get-Item -LiteralPath $path -Force
    if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked input: $path" }
    $files[$entry] = $file.FullName
}
if ($DryRun) {
    $manifest
    "Dry run: $($files.Count) files and $($emptyDirs.Count) empty directories; binaries optional."
    return
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$null = [IO.Directory]::CreateDirectory($out)
$id = [guid]::NewGuid().ToString('N')
$archive = Join-Path $out "$id.zip.tmp"
$sum = Join-Path $out "$id.sum.tmp"
$backup = Join-Path $out "$id.previous.tmp"
$zipPath = Join-Path $out $name
$sumPath = Join-Path $out 'SHA256SUMS.txt'
# Only one writer may publish the ZIP and its checksum at a time.
$lock = [IO.FileStream]::new((Join-Path $out '.package.lock'), [IO.FileMode]::OpenOrCreate,
    [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
try {
    $zip = [IO.Compression.ZipFile]::Open($archive, 'Create')
    try {
        foreach ($item in $files.GetEnumerator()) {
            $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, $item.Value, $item.Key, [IO.Compression.CompressionLevel]::Optimal)
        }
        $stamp = [IO.File]::GetLastWriteTime($files['bin/vespera.exe'])
        foreach ($dir in $emptyDirs) { $zip.CreateEntry($dir).LastWriteTime = $stamp }
    } finally { $zip.Dispose() }

    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        if (Compare-Object $manifest @($zip.Entries | ForEach-Object FullName) -CaseSensitive) {
            throw 'The ZIP contents differ from the release manifest.'
        }
        foreach ($dir in $emptyDirs) {
            if ($zip.GetEntry($dir).Length -ne 0) { throw "Nonempty directory entry: $dir" }
        }
    } finally { $zip.Dispose() }

    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText($sum, "$hash  $name`r`n", [Text.Encoding]::ASCII)
    if ([IO.File]::Exists($zipPath)) { [IO.File]::Replace($archive, $zipPath, $backup) }
    else { [IO.File]::Move($archive, $zipPath) }
    try {
        if ([IO.File]::Exists($sumPath)) { [IO.File]::Replace($sum, $sumPath, (Join-Path $out "$id.sum.bak")) }
        else { [IO.File]::Move($sum, $sumPath) }
    } catch {
        if ([IO.File]::Exists($backup)) { [IO.File]::Copy($backup, $zipPath, $true) }
        else { [IO.File]::Delete($zipPath) }
        throw
    }
    "$zipPath`n$hash  $name"
} finally {
    try {
        foreach ($temp in @($archive, $sum, $backup, (Join-Path $out "$id.sum.bak"))) { [IO.File]::Delete($temp) }
    } finally { $lock.Dispose() }
}
