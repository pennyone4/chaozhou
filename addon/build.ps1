# Builds addon\build\chaozhou.addon64 (or addon\build\bench\chaozhou.addon64 with -Bench). Warnings are errors. ASCII only.
[CmdletBinding()]
param([switch]$Bench)
$here = $PSScriptRoot
$vc = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if (-not (Test-Path $vc)) { Write-Host '[addon] FAIL  VS 2022 Build Tools not found'; exit 1 }
$outDir = if ($Bench) { "$here\build\bench" } else { "$here\build" }
$relDir = if ($Bench) { 'build\bench' } else { 'build' }
$extra = if ($Bench) { '/DCZ_BENCH ' } else { '' }
New-Item -ItemType Directory -Force "$here\build" | Out-Null
if ($Bench) { New-Item -ItemType Directory -Force $outDir | Out-Null }
[IO.File]::WriteAllText("$here\build\.gitignore", "*`r`n", [Text.Encoding]::ASCII)   # build output keeps itself out of git
$cmd = "@echo off`r`ncall `"$vc`" >nul || exit /b 1`r`n" +
    "fxc /nologo /WX /T vs_5_0 /E vs /O3 /Vn g_vs /Fh build\vs.h strip.hlsl >nul || exit /b 1`r`n" +
    "fxc /nologo /WX /T ps_5_0 /E ps /O3 /Vn g_ps /Fh build\ps.h strip.hlsl >nul || exit /b 1`r`n" +
    "fxc /nologo /WX /T ps_5_0 /E ps_anim /O3 /Vn g_ps_anim /Fh build\ps_anim.h strip.hlsl >nul || exit /b 1`r`n" +
    "cl /nologo /utf-8 /std:c++17 /O2 /W4 /WX /wd4100 /EHsc /MT /LD ${extra}chaozhou.cpp /Fo$relDir\ /Fe$relDir\chaozhou.addon64 /link /IMPLIB:$relDir\chaozhou.lib user32.lib || exit /b 1`r`n"
[IO.File]::WriteAllText("$outDir\make.cmd", $cmd, [Text.Encoding]::ASCII)
Push-Location $here   # the path may contain non-ASCII characters, keep it out of the .cmd
try { cmd /c "$relDir\make.cmd" } finally { Pop-Location }
if ($LASTEXITCODE) { Write-Host '[addon] FAIL'; exit 1 }
$tag = if ($Bench) { ' (bench)' } else { '' }
Write-Host ('[addon] OK{0}  {1:N0} KB' -f $tag, ((Get-Item "$outDir\chaozhou.addon64").Length / 1KB))
exit 0
