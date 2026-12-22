#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [string]$RuntimePath,
    [string]$LauncherPath,
    [string]$ShaderReplacePath,
    # The libraries the package carries (bin\D3D12, bin\dlss, bin\streamline, bin\fsr, SDL3 and
    # the Visual C++ runtime) and their licenses, laid out as in the ZIP. Not in the repository:
    # each file is taken from its publisher's own distribution and pinned below by its SHA-256.
    [string]$LibrariesPath,
    # The package's version, written as its VERSION entry: the launcher compares it with the latest
    # signed release's (launcher\Update.cs). By default the build's tag without its v ($env:LARP_BUILD).
    [string]$Version = (($env:LARP_BUILD + '') -replace '^[vV]', ''),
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

if ($Version -notmatch '^\d+(\.\d+){1,3}(-[A-Za-z0-9.]+)?$' -and !$DryRun) {
    throw "No version for the package: pass -Version 1.2.5 or set LARP_BUILD (got '$Version')."
}
$versionFile = Join-Path $out 'VERSION'
if (!$DryRun) {
    $null = [IO.Directory]::CreateDirectory($out)
    [IO.File]::WriteAllText($versionFile, "$Version`r`n", [Text.Encoding]::ASCII)
}

# Each key is the complete ZIP entry. No staging directory, glob or recursive copy.
$files = [ordered]@{
    'VERSION' = $versionFile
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
    'notices/Sora-OFL.txt' = Join-Path $repo 'assets\fonts\Sora-OFL.txt'
}
$profiles = @(
    '1-Select-Game-Folder.bat',
    '3-Play-SeriesS-KBM.bat', '3-Play-SeriesX-KBM.bat',
    '4-Play-SeriesS-Gamepad-Xbox.bat', '4-Play-SeriesX-Gamepad-Xbox.bat',
    '5-Play-SeriesS-Gamepad-PS.bat', '5-Play-SeriesX-Gamepad-PS.bat'
)
foreach ($profile in $profiles) { $files.Add($profile, (Join-Path $repo "docs\launchers\$profile")) }
# Third-party libraries, each with the SHA-256 of its publisher's own file: a user who installs
# nothing else gets DLSS, DLSS frame generation, FSR, SDL's pads, the D3D12 runtime the program
# names and the Visual C++ runtime vespera.exe imports (without it the program does not start).
#  - D3D12Core.dll: Microsoft.Direct3D.D3D12 1.620.2 (NuGet), build\native\bin\x64; "distributable
#    files.txt" names it. Not d3d12SDKLayers.dll, the debug layer.
#  - nvngx_dlss.dll, nvngx_dlssg.dll: github.com/NVIDIA/DLSS at 9981c635, lib\Windows_x86_64\rel
#    (310.9.16). Not nvngx_dlssd.dll: the runtime asks for no ray reconstruction.
#  - sl.*.dll, nvngx_dlssg.dll: NVIDIA Streamline v2.14.16 release archive, bin\x64.
#  - amd_fidelityfx_*.dll: github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK at 7539ae8b,
#    Kits\FidelityFX\signedbin.
#  - SDL3.dll: SDL3-3.4.22-win32-x64.zip (github.com/libsdl-org/SDL).
#  - msvcp140, vcruntime140, vcruntime140_1: Visual Studio's redistributable folder,
#    MSVC 14.50.35710 x64 Microsoft.VC145.CRT (14.50.35719, not older than the 14.50.35717 tools).
#  - mfg/MFGUnlocker.dll: MFG Unlocker v1.7.3 by dashdogy (MIT), github.com/dashdogy/MFG-Unlocker release
#    MFGUnlocker-v1.7.3.zip (SHA-256 004a2274...1222), its only file. Loaded only with the launcher's
#    "MFG Unlocker" on, for DLSS frame generation through Streamline on an RTX 20 or 30 (apps\larp\src\mods.rs).
#    Its notice: the project's LICENSE and NOTICE.md at commit 7539537 (Intel's XeSS program data it embeds).
if (!$LibrariesPath) { $LibrariesPath = Join-Path (Split-Path -Parent $repo) 'third_party\vespera-libs' }
$libraries = [ordered]@{
    'bin/D3D12/D3D12Core.dll' = '70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0'
    'bin/dlss/nvngx_dlss.dll' = 'd00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e'
    'bin/dlss/nvngx_dlssg.dll' = '8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7'
    'bin/streamline/nvngx_dlssg.dll' = '8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7'
    'bin/streamline/sl.common.dll' = '38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75'
    'bin/streamline/sl.dlss_g.dll' = '3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f'
    'bin/streamline/sl.interposer.dll' = 'b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf'
    'bin/streamline/sl.pcl.dll' = '5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770'
    'bin/streamline/sl.reflex.dll' = '443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122'
    'bin/fsr/amd_fidelityfx_framegeneration_dx12.dll' = 'e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6'
    'bin/fsr/amd_fidelityfx_loader_dx12.dll' = 'e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb'
    'bin/fsr/amd_fidelityfx_upscaler_dx12.dll' = 'aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace'
    'bin/SDL3.dll' = '6cffcf8abea2d0368ac7685e1e9bdf02a4f8d02bc33f623801f5898de70c9aa1'
    'bin/msvcp140.dll' = 'def46aa6a8f72f27bafac0c43334419486a4d1dcdb6c479a8ef7034b3e1fa4cb'
    'bin/vcruntime140.dll' = '184146852727a9db4eea06178716bec3cdbb1015c911f6b0f915b184ad7775b2'
    'bin/vcruntime140_1.dll' = 'e6bfb3662ab4b1969a73441dbe35c96d51441b6bff8cf1fe7430bd5b246ca605'
    'bin/mfg/MFGUnlocker.dll' = 'ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c'
    'notices/AMD-FidelityFX-LICENSE.md' = '410f9c138e766e846acf2dc93db768198def0293a017d7e3296815b451688dbe'
    'notices/MFG-Unlocker-LICENSE.txt' = 'c19a037236a75babb5ed228b9add5fb3735578817e083caca7ed3af1beebc97a'
    'notices/Microsoft-D3D12-Agility-SDK-LICENSE.txt' = 'c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af'
    'notices/NVIDIA-DLSS-LICENSE.txt' = 'd4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0'
    'notices/NVIDIA-Reflex-LICENSE.txt' = 'ebf83c07fb3b2939908c3795d887afde3161c89a28ba391724efc784ce1bdabe'
    'notices/NVIDIA-Streamline-LICENSE.txt' = '7b6f23e7d6f3ad6292f9308d2b42cdc3d82ae4e9b2abb55f230279d83bedd43d'
    'notices/SDL3-LICENSE.txt' = '1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd'
}
foreach ($entry in $libraries.Keys) { $files.Add($entry, (Join-Path $LibrariesPath ($entry -replace '/', '\'))) }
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
        if ($DryRun -and ($entry -in 'bin/vespera.exe', 'vespera-launcher.exe', 'VERSION' -or $compiled.ContainsKey($entry) -or
                $libraries.Contains($entry))) { continue }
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
    if ($libraries.Contains($entry)) {
        $sha = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($sha -cne $libraries[$entry]) { throw "Library $entry ($path) is not the pinned file: SHA-256 $sha" }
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
    # The ZIP first, then the executables inside it (as the ZIP names them), so a player can check the
    # programs themselves, also after extracting.
    $lines = @("$hash  $name")
    foreach ($inside in 'bin/vespera.exe', 'vespera-launcher.exe') {
        $lines += "$((Get-FileHash -LiteralPath $files[$inside] -Algorithm SHA256).Hash.ToLowerInvariant())  $inside"
    }
    [IO.File]::WriteAllText($sum, (($lines -join "`r`n") + "`r`n"), [Text.Encoding]::ASCII)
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
