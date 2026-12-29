# G0 + G1 gates for ChaoZhou. Exit 0 = pass. ASCII only (PowerShell 5.1 reads BOM-less files as ANSI).
#   tools/verify.ps1          syntax, format, clippy, unit tests, axis regression
#   tools/verify.ps1 -Smoke   also runs the real app over a fake game window (about 30 s, takes the screen)
[CmdletBinding()]
param([switch]$Smoke)

$root = Split-Path -Parent $PSScriptRoot
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) { $env:Path = "$cargoBin;$env:Path" }
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Push-Location $root
$script:failed = @()
function Invoke-Gate([string]$Name, [scriptblock]$Body) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $out = & $Body
    $code = $LASTEXITCODE
    Write-Host ('[verify] {0}  {1}  {2:N1}s' -f $(if ($code -eq 0) { 'PASS' } else { 'FAIL' }), $Name, $sw.Elapsed.TotalSeconds)
    if ($code -ne 0) { $script:failed += $Name; $out | Select-Object -Last 40 | Out-Host }
}

try {
    # The web side and the Rust side do not depend on each other: run them side by side.
    $web = Start-Job -ArgumentList $root -ScriptBlock {
        param($root)
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        Set-Location $root
        $bad = 0
        node tools/check-web.mjs
        if ($LASTEXITCODE) { $bad = 1 }
        node _collab/reference/card-code-check.mjs
        if ($LASTEXITCODE) { $bad = 1 }
        node _collab/reference/axis-check.mjs
        if ($LASTEXITCODE) { $bad = 1 }
        node _collab/reference/follow-sim.mjs
        if ($LASTEXITCODE) { $bad = 1 }
        "exit:$bad"
    }
    $m = 'src-tauri/Cargo.toml'
    Invoke-Gate 'add-on build' { powershell -NoProfile -ExecutionPolicy Bypass -File addon/build.ps1 }
    Invoke-Gate 'rustfmt' { cargo fmt --manifest-path $m --check }
    Invoke-Gate 'clippy' { cargo clippy -q --manifest-path $m --all-targets --message-format short -- -D warnings }
    Invoke-Gate 'cargo test' { cargo test -q --manifest-path $m }
    $out = @(Receive-Job $web -Wait -AutoRemoveJob)
    Invoke-Gate 'web check + axis regression' { $out | Where-Object { $_ -notlike 'exit:*' }; cmd /c "exit $(if ($out -contains 'exit:0') { 0 } else { 1 })" }
    if ($Smoke -and -not $script:failed) {
        Invoke-Gate 'debug build' { cargo build -q --manifest-path $m --message-format short }
        Invoke-Gate 'smoke' { node tools/smoke/smoke.mjs | Tee-Object -Variable log; $log | Out-Host }
    }
} finally { Pop-Location }

if ($script:failed) { Write-Host "[verify] FAILED: $($script:failed -join ', ')"; exit 1 }
Write-Host '[verify] OK'
exit 0
