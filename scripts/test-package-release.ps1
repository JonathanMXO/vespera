#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-or-later
# Test the manifest without a build. Pass -VerifyArchive after packaging.
param([switch]$VerifyArchive)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$missing = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$plan = @(& (Join-Path $PSScriptRoot 'package-release.ps1') -DryRun -RuntimePath (Join-Path $missing 'vespera.exe') -LauncherPath (Join-Path $missing 'vespera-launcher.exe'))
$entries = @($plan | Where-Object { $_ -notlike 'Dry run:*' })
$allowed = @('VERSION', 'bin/vespera.exe', 'vespera-launcher.exe', 'README.md', 'README.es.md', 'CREDITS.md', 'CREDITS_LARP_DILIH.md',
    'LICENSE', 'controls.ini', 'notices/D3D12MA-LICENSE.txt', 'notices/D3D12MA-NOTICES.txt',
    'notices/NIS-LICENSE.txt', 'notices/Sora-OFL.txt', '1-Select-Game-Folder.bat', 'cache/', 'data/', 'logs/', 'screenshots/')
# The libraries the package carries, so that no one has to find them elsewhere, and their licenses.
$allowed += 'bin/D3D12/D3D12Core.dll', 'bin/dlss/nvngx_dlss.dll', 'bin/dlss/nvngx_dlssg.dll',
    'bin/streamline/nvngx_dlssg.dll', 'bin/streamline/sl.common.dll', 'bin/streamline/sl.dlss_g.dll',
    'bin/streamline/sl.interposer.dll', 'bin/streamline/sl.pcl.dll', 'bin/streamline/sl.reflex.dll',
    'bin/fsr/amd_fidelityfx_framegeneration_dx12.dll', 'bin/fsr/amd_fidelityfx_loader_dx12.dll',
    'bin/fsr/amd_fidelityfx_upscaler_dx12.dll', 'bin/SDL3.dll', 'bin/msvcp140.dll', 'bin/vcruntime140.dll',
    'bin/vcruntime140_1.dll', 'bin/mfg/MFGUnlocker.dll', 'notices/AMD-FidelityFX-LICENSE.md',
    'notices/MFG-Unlocker-LICENSE.txt', 'notices/Microsoft-D3D12-Agility-SDK-LICENSE.txt',
    'notices/NVIDIA-DLSS-LICENSE.txt', 'notices/NVIDIA-Reflex-LICENSE.txt', 'notices/NVIDIA-Streamline-LICENSE.txt',
    'notices/SDL3-LICENSE.txt'
foreach ($console in 'SeriesS', 'SeriesX') {
    $allowed += "3-Play-$console-KBM.bat", "4-Play-$console-Gamepad-Xbox.bat", "5-Play-$console-Gamepad-PS.bat"
}
# The replacement shaders (186cd43): one entry per source under shaders\replace,
# a .hlsl as its compiled .dxil, a .views or .interface as it is.
foreach ($source in Get-ChildItem -LiteralPath (Join-Path $repo 'shaders\replace') -File) {
    switch ($source.Extension) {
        '.hlsl' { $allowed += 'bin/shader-replace/' + [IO.Path]::ChangeExtension($source.Name, '.dxil') }
        { $_ -in '.views', '.interface' } { $allowed += "bin/shader-replace/$($source.Name)" }
    }
}
if (Compare-Object $allowed $entries -CaseSensitive) { throw 'Unexpected portable release manifest.' }
'Dry run passed without either executable.'
if ($VerifyArchive) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $dir = Join-Path $repo 'target\release-pkg'
    $name = 'Vespera-windows-x64.zip'
    $path = Join-Path $dir $name
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant()
    $sums = @([IO.File]::ReadAllLines((Join-Path $dir 'SHA256SUMS.txt')) | Where-Object { $_ })
    if ($sums[0] -cne "$hash  $name") {
        throw 'Archive checksum mismatch.'
    }
    $zip = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        # The executables inside, each with its own line after the ZIP's.
        foreach ($inside in 'bin/vespera.exe', 'vespera-launcher.exe') {
            $stream = $zip.GetEntry($inside).Open()
            try {
                $sha = [Security.Cryptography.SHA256]::Create()
                $got = -join ($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('x2') })
            } finally { $stream.Dispose() }
            if ($sums -cnotcontains "$got  $inside") { throw "No checksum line for $inside ($got)." }
        }
    } finally { $zip.Dispose() }
    $zip = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        if (Compare-Object $allowed @($zip.Entries | ForEach-Object FullName) -CaseSensitive) {
            throw 'Missing or forbidden ZIP entry.'
        }
        foreach ($entry in $zip.Entries) {
            if (($entry.Length -eq 0) -ne $entry.FullName.EndsWith('/')) {
                throw "Unexpected size of entry $($entry.FullName)"
            }
        }
    } finally { $zip.Dispose() }
    "Verified $($allowed.Count) ZIP entries and SHA-256."
}
