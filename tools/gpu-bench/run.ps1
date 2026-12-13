param([int]$Runs = 3, [string]$Dxc = $env:DXC)
$ErrorActionPreference = 'Stop'
if (!$Dxc) { $Dxc = 'dxc.exe' }
$dir = Join-Path ([IO.Path]::GetTempPath()) ("vespera-gpu-" + [guid]::NewGuid())
New-Item -ItemType Directory $dir | Out-Null
Write-Host "Temporary binaries: $dir"
$cl = Get-Command cl.exe -ErrorAction SilentlyContinue
Push-Location $dir
try {
    $source = Join-Path $PSScriptRoot 'bench.cpp'
    if (!$cl) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        $vc = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Auxiliary\Build\vcvars64.bat' | Select-Object -First 1
        if (!$vc) { throw 'Missing MSVC x64' }
        & cmd.exe /d /c "call ""$vc"" >nul && cl.exe /nologo /EHsc /std:c++17 /O2 ""$source"" /Fe:bench.exe d3d12.lib dxgi.lib"
    } else {
        & cl.exe /nologo /EHsc /std:c++17 /O2 $source /Fe:bench.exe d3d12.lib dxgi.lib
    }
    if ($LASTEXITCODE) { throw 'Benchmark build failed' }
    $cases = 'round', 'slot', 'bound', 'dense-table', 'sparse-table', 'linear-pair', 'random-pair', 'rare-group', 'matrix-round'
    for ($i=0; $i -lt $cases.Count; $i++) {
        foreach ($mode in 0,1) {
            & $Dxc -T cs_6_6 -E main -O3 -D "CASE=$i" -D "FAST=$mode" -Fo "$i-$mode.dxil" (Join-Path $PSScriptRoot 'compare.hlsl')
            if ($LASTEXITCODE) { throw 'Shader build failed' }
        }
    }
    for ($n=0; $n -lt $Runs; $n++) {
        for ($i=0; $i -lt $cases.Count; $i++) {
            Write-Host "Run $n $($cases[$i])"
            & .\bench.exe "$i-0.dxil" "$i-1.dxil"
            if ($LASTEXITCODE) { throw 'Benchmark failed' }
        }
    }
} finally {
    Pop-Location
}
