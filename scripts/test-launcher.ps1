# Compiles the launcher with launcher\tests\*.cs into target\launcher\launcher-tests.exe and runs it, then
# asks the launcher itself what Play would start (--print-env; nothing is started, its own settings file is
# kept in a temporary folder).
#   .\scripts\test-launcher.ps1
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$out = Join-Path $repo 'target\launcher'
New-Item -ItemType Directory -Force $out | Out-Null
$exe = Join-Path $out 'launcher-tests.exe'
& $csc -nologo -codepage:65001 -platform:x64 "-out:$exe" -main:Larp.LauncherTests -r:System.dll -r:System.Core.dll -r:System.Drawing.dll -r:System.Windows.Forms.dll -r:System.IO.Compression.dll -r:System.IO.Compression.FileSystem.dll (Join-Path $repo 'launcher\*.cs') (Join-Path $repo 'launcher\tests\*.cs')
if ($LASTEXITCODE -ne 0) { throw 'the launcher tests did not compile' }
& $exe $repo
if ($LASTEXITCODE -ne 0) { throw 'launcher tests failed' }

& (Join-Path $PSScriptRoot 'build-launcher.ps1') | Out-Null
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ("vespera-launcher-test-" + [Guid]::NewGuid().ToString('N'))
$previousStore = $env:LARP_LAUNCHER_DIR
try {
    $null = New-Item -ItemType Directory $testRoot
    $launcher = Join-Path $testRoot 'vespera-launcher.exe'
    Copy-Item -LiteralPath (Join-Path $out 'vespera-launcher.exe') -Destination $launcher
    $env:LARP_LAUNCHER_DIR = $testRoot
    function Assert-LaunchPlan([string[]]$Expected) {
        $said = (& $launcher --print-env | Out-String)
        if ($LASTEXITCODE -ne 0) { throw 'Launcher --print-env failed' }
        foreach ($want in $Expected) {
            if (-not $said.Contains($want)) { throw "--print-env missing '$want'`n$said" }
        }
    }
    Assert-LaunchPlan @('--console series-s --execute', 'LARP_RESOLUTION=1920x1080', 'close_on_play = on')
    & $exe --write-preset
    if ($LASTEXITCODE -ne 0) { throw 'Failed to save the 6 GB preset' }
    Assert-LaunchPlan @('--console series-s --stream-budget 2600 --execute', 'LARP_RESOLUTION=1920x1080',
        'LARP_REFLEX=on', 'LARP_PROMPTS=keys', 'LARP_KEYBOARD_DRIVING=1',
        'upscaler = dlss', 'upscaler_mode = balanced', 'frame_rate = 60', 'texture_detail = 1 level down',
        'upscaler_sharpening = 0.3', 'frame_generation = off', 'LARP_KEPT_MIPS_MB=160',
        'LARP_TEXHEAP_BLOCK_MB=16', 'LARP_AUDIO_LOCK=1', 'close_on_play = on',
        'rt_directional_shadows, rt_local_shadows, bvh_quality, rt_dynamic_shadows, rt_lod_light_shadows = default, low, low, default, default')
    'launcher --print-env: defaults and 6 GB preset passed'
} finally {
    $env:LARP_LAUNCHER_DIR = $previousStore
    foreach ($name in 'launcher.ini', 'vespera-launcher.exe') {
        $item = Join-Path $testRoot $name
        if (Test-Path -LiteralPath $item) { Remove-Item -LiteralPath $item }
    }
    if (Test-Path -LiteralPath $testRoot) { [IO.Directory]::Delete($testRoot) }
}
