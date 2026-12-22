# SPDX-License-Identifier: GPL-3.0-or-later
# Vespera Launcher, based on the DILIH build script. Uses the .NET Framework compiler supplied by Windows.
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $csc)) { throw "No $csc (the .NET Framework 4 compiler)." }
$out = Join-Path $repo 'target\launcher'
New-Item -ItemType Directory -Force $out | Out-Null
$exe = Join-Path $out 'vespera-launcher.exe'
$icon = Join-Path $repo 'assets\vespera.ico'
$logo = Join-Path $repo 'assets\vespera-logo.png'
foreach ($f in $icon, $logo) { if (-not (Test-Path -LiteralPath $f)) { throw "No $f" } }
# The icon is both the program's (Explorer, the taskbar) and the windows' (read back as a resource).
$res = @("-win32icon:$icon", "-resource:$icon,vespera.icon.ico", "-resource:$logo,vespera.logo.png")
$res += "-win32manifest:$(Join-Path $repo 'launcher\app.manifest')"
$backdrop = Join-Path $repo 'launcher\backdrop.jpg'
if (Test-Path -LiteralPath $backdrop) { $res += "-resource:$backdrop,vespera.backdrop.jpg" }
foreach ($f in Get-ChildItem -LiteralPath (Join-Path $repo 'launcher\art') -File) { $res += "-resource:$($f.FullName),vespera.$($f.Name)" }
$res += "-resource:$(Join-Path $repo 'launcher\fonts\VesperaSora.ttf'),vespera.sora.ttf"
& $csc -nologo -codepage:65001 -target:winexe -platform:x64 -optimize+ "-out:$exe" @res -r:System.dll -r:System.Core.dll -r:System.Drawing.dll -r:System.Windows.Forms.dll -r:Accessibility.dll -r:System.IO.Compression.dll -r:System.IO.Compression.FileSystem.dll (Join-Path $repo 'launcher\*.cs')
if ($LASTEXITCODE -ne 0) { throw 'the launcher did not compile' }
"built $exe"
