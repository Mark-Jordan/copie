#Requires -Version 5.1
<#
.SYNOPSIS
    One-command bootstrap for building copie from a fresh clone on Windows.

.DESCRIPTION
    Checks prerequisites, installs the pinned Rust toolchain if needed, verifies
    MSVC Build Tools + Windows SDK, and downloads all compile-time dependencies
    declared in Cargo.lock. Idempotent; safe to re-run.

.PARAMETER Proxy
    Optional HTTP(S) proxy URL used for this script invocation only, e.g.
    http://127.0.0.1:7897. Nothing is written to system settings.
#>
param(
    [string]$Proxy
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

function Fail($Message) {
    Write-Host ""
    Write-Host "ERROR: $Message" -ForegroundColor Red
    exit 1
}

if ($Proxy) {
    $env:HTTP_PROXY = $Proxy
    $env:HTTPS_PROXY = $Proxy
    $env:http_proxy = $Proxy
    $env:https_proxy = $Proxy
    # Cargo does not always pick up proxy environment variables on Windows,
    # and git subprocesses need to override any stale global http.proxy.
    $env:GIT_CONFIG_COUNT = '2'
    $env:GIT_CONFIG_KEY_0 = 'http.proxy'
    $env:GIT_CONFIG_VALUE_0 = $Proxy
    $env:GIT_CONFIG_KEY_1 = 'https.proxy'
    $env:GIT_CONFIG_VALUE_1 = $Proxy
    Write-Host "Using proxy for this run: $Proxy"
}

# 1. Rust toolchain -----------------------------------------------------------
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail "Rust is not installed. Install it from https://rustup.rs (or run: winget install Rustlang.Rustup), then re-run this script."
}

# `rust-toolchain.toml` pins the exact channel; rustup installs it on demand
# when cargo/rustc is first invoked in this directory.
Write-Host "Checking Rust toolchain (see rust-toolchain.toml) ..."
& rustc --version
if ($LASTEXITCODE -ne 0) { Fail "Rust toolchain is not usable. Install rustup from https://rustup.rs and re-run." }

# 2. MSVC Build Tools + Windows SDK ------------------------------------------
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$msvcFound = $false
$sdkFound = $false

if (Test-Path $vswhere) {
    $installPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
    if ($installPath) {
        $msvcDir = Join-Path $installPath 'VC\Tools\MSVC'
        if ((Test-Path $msvcDir) -and (Get-ChildItem $msvcDir -Directory -ErrorAction SilentlyContinue)) {
            $msvcFound = $true
        }
    }
}

$kitsInclude = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\Include'
if ((Test-Path $kitsInclude) -and (Get-ChildItem $kitsInclude -Directory -ErrorAction SilentlyContinue)) {
    $sdkFound = $true
}

if (-not $msvcFound -or -not $sdkFound) {
    $missing = @()
    if (-not $msvcFound) { $missing += 'MSVC C++ build tools' }
    if (-not $sdkFound)     { $missing += 'Windows SDK' }
    Write-Host ""
    Write-Host "Missing Windows build prerequisites: $($missing -join ', ')" -ForegroundColor Yellow
    Write-Host "Install them with one of:"
    Write-Host "  winget install Microsoft.VisualStudio.2022.BuildTools --override `"--wait --quiet --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended`""
    Write-Host "  or download https://aka.ms/vs/17/release/vs_BuildTools.exe and run it with the same arguments."
    Write-Host "Then re-run this script."
    exit 2
}
Write-Host "MSVC build tools and Windows SDK are available."

# 3. Fetch compile-time dependencies -----------------------------------------
Write-Host "Fetching dependencies declared in Cargo.lock ..."
if ($Proxy) {
    & cargo --config "http.proxy=`"$Proxy`"" fetch --locked
} else {
    & cargo fetch --locked
}
if ($LASTEXITCODE -ne 0) { Fail "cargo fetch --locked failed (check the proxy/network if downloads fail)." }

Write-Host ""
Write-Host "Bootstrap complete. Next steps:" -ForegroundColor Green
Write-Host "  cargo run --bin copie"
Write-Host "  cargo build -p copie -p copie-desktop-ui"
