#Requires -Version 5.1
<#
.SYNOPSIS
  Interactive Redstart server bootstrap script for Windows.
.DESCRIPTION
  - Offers to install Rust (rustup) via winget or rustup-init.exe if `cargo` is missing
  - Builds & installs `redstart-server.exe` if missing (or with -Rebuild)
  - Runs `redstart-server.exe setup` (agent discovery, 256-bit token, Tailscale HTTPS,
    Windows logon Scheduled Task, and QR pairing)
#>
[CmdletBinding()]
param(
    [switch]$Rebuild,
    [switch]$NonInteractive,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$SetupArgs
)

$ErrorActionPreference = "Stop"
$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$CargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $CargoBin) {
    $env:PATH = "$CargoBin;$env:PATH"
}

function Ensure-Rust {
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        return
    }
    Write-Host "Rust toolchain (cargo) was not found on PATH." -ForegroundColor Yellow
    if (-not $NonInteractive) {
        $ans = Read-Host "Install Rust via rustup now? [Y/n]"
        if ($ans -match '^[Nn]') {
            Write-Host "Please install Rust from https://rustup.rs and re-run this script."
            exit 1
        }
    }
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        Write-Host "Installing Rustup via winget..."
        winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
    } else {
        $installer = Join-Path $env:TEMP "rustup-init.exe"
        Write-Host "Downloading rustup-init.exe from https://win.rustup.rs/x86_64..."
        Invoke-WebRequest -Uri "https://win.rustup.rs/x86_64" -OutFile $installer
        & $installer -y
        Remove-Item -Force $installer -ErrorAction SilentlyContinue
    }
    $env:PATH = "$CargoBin;$env:PATH"
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Host "Rust was installed, but cargo is not yet on this shell's PATH. Open a new PowerShell window and re-run this script." -ForegroundColor Yellow
        exit 1
    }
}

$serverExe = Get-Command redstart-server -ErrorAction SilentlyContinue
if ($Rebuild -or -not $serverExe) {
    Ensure-Rust
    $cratePath = Join-Path $RootDir "crates\redstart-server"
    Write-Host "Building and installing redstart-server from $cratePath..."
    cargo install --path $cratePath --force
}

$forward = @()
if ($NonInteractive) { $forward += "--non-interactive" }
if ($SetupArgs) { $forward += $SetupArgs }
& redstart-server setup @forward
