# SPDX-License-Identifier: GPL-3.0-or-later
# Kestrel Launcher, based on the DILIH build script. Uses the .NET Framework compiler supplied by Windows.
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $csc)) { throw "No $csc (the .NET Framework 4 compiler)." }
$out = Join-Path $repo 'target\launcher'
New-Item -ItemType Directory -Force $out | Out-Null
$exe = Join-Path $out 'kestrel-launcher.exe'
$res = @()
$backdrop = Join-Path $repo 'launcher\backdrop.jpg'
if (Test-Path -LiteralPath $backdrop) { $res += "-resource:$backdrop,kestrel.backdrop.jpg" }
& $csc -nologo -codepage:65001 -target:winexe -platform:x64 -optimize+ "-out:$exe" @res -r:System.dll -r:System.Drawing.dll -r:System.Windows.Forms.dll (Join-Path $repo 'launcher\*.cs')
if ($LASTEXITCODE -ne 0) { throw 'the launcher did not compile' }
"built $exe"
