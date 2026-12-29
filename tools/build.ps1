# Builds what is handed to the boss for in-game testing: release\<name>.exe and release\chaozhou.addon64 (ReShade add-on).
# Refuses a dirty tree, so the revision shown in the app always matches a commit. ASCII only.
#   tools/build.ps1 -Sample   trial build that also saves party-bar samples and a recognition log
[CmdletBinding()]
param([switch]$SkipVerify, [switch]$Sample)

$root = Split-Path -Parent $PSScriptRoot
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) { $env:Path = "$cargoBin;$env:Path" }
Push-Location $root
try {
    if (@(git status --porcelain).Count) { Write-Host '[build] FAIL  uncommitted changes: commit first'; exit 1 }
    if (-not $SkipVerify) {
        & powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify.ps1
        if ($LASTEXITCODE) { exit 1 }
    } else {
        & powershell -NoProfile -ExecutionPolicy Bypass -File addon/build.ps1
        if ($LASTEXITCODE) { Write-Host '[build] FAIL  add-on'; exit 1 }
    }
    $features = @()
    if ($Sample) { $features = @('--features', 'sample') }
    cargo build -q --release --manifest-path src-tauri/Cargo.toml --message-format short @features
    if ($LASTEXITCODE) { Write-Host '[build] FAIL  cargo build'; exit 1 }
    $name = -join [char[]](0x6F6E, 0x8F74)
    New-Item -ItemType Directory -Force release | Out-Null
    $exe = Join-Path $root "release\$name.exe"
    try { Copy-Item src-tauri\target\release\chaozhou.exe $exe -Force -ErrorAction Stop }
    catch { Write-Host '[build] FAIL  cannot replace the exe: close the running app first'; exit 1 }
    # Without this manifest the hotkeys never reach the app: the game runs as administrator.
    # The resource compiler garbles non-ASCII text, and a garbled manifest means the exe cannot start at all.
    $bin = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
    $manifest = [regex]::Match($bin, '(?s)<assembly .*?</assembly>').Value
    if (-not $manifest.Contains('requireAdministrator') -or $manifest -match '[^\x00-\x7F]') {
        Write-Host '[build] FAIL  exe manifest lacks requireAdministrator or is not plain ASCII'; exit 1
    }
    # Sample saving is for the trial build only. Look for the file suffix that only that code writes: the plain
    # word "samples" is useless here, the brotli dictionary inside every build contains it.
    # The -Sample build must contain the suffix too, so this check cannot silently stop working.
    if ($bin.Contains('-strip.bmp') -ne [bool]$Sample) { Write-Host '[build] FAIL  sample code is in a normal build, or missing from a sample build'; exit 1 }
    Copy-Item addon\build\chaozhou.addon64 release\chaozhou.addon64 -Force
    Write-Host ('[build] OK  {0:N1} MB  {1}{2}' -f ((Get-Item $exe).Length / 1MB), (git rev-parse --short HEAD), $(if ($Sample) { '  sample' }))
} finally { Pop-Location }
exit 0
