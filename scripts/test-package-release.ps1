#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-or-later
# Test the manifest without a build. Pass -VerifyArchive after packaging.
param([switch]$VerifyArchive)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$missing = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$plan = @(& (Join-Path $PSScriptRoot 'package-release.ps1') -DryRun -RuntimePath (Join-Path $missing 'vespera.exe') -LauncherPath (Join-Path $missing 'vespera-launcher.exe'))
$entries = @($plan | Where-Object { $_ -notlike 'Dry run:*' })
$allowed = @('bin/vespera.exe', 'vespera-launcher.exe', 'README.md', 'README.es.md', 'CREDITS.md', 'CREDITS_LARP_DILIH.md',
    'LICENSE', 'controls.ini', 'notices/D3D12MA-LICENSE.txt', 'notices/D3D12MA-NOTICES.txt',
    'notices/NIS-LICENSE.txt', '1-Select-Game-Folder.bat', 'cache/', 'data/', 'logs/', 'screenshots/')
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
    if ([IO.File]::ReadAllText((Join-Path $dir 'SHA256SUMS.txt')).TrimEnd() -cne "$hash  $name") {
        throw 'Archive checksum mismatch.'
    }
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
