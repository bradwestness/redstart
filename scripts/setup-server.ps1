#Requires -Version 5.1
<#
.SYNOPSIS
  Interactive Redstart server bootstrap script for Windows (user-level, no Administrator required).
.DESCRIPTION
  Works both inside a local git clone AND standalone via:
    irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex

  - Offers to install Rust into user space (%USERPROFILE%\.cargo) via rustup-init.exe (no UAC)
    with a fallback to `winget --scope user`
  - Builds & installs `redstart-server.exe` into user space (from this clone if present, or
    directly from GitHub via `cargo install --git ...` with zero leftover repo clone on disk)
  - Runs `redstart-server.exe setup` (agent discovery, 256-bit token, Tailscale HTTPS,
    least-privilege Windows logon task / Startup folder fallback, and QR pairing)
#>
[CmdletBinding()]
param(
    [switch]$Rebuild,
    [switch]$NonInteractive,
    [switch]$Help,
    [string]$RepoUrl = "https://github.com/bradwestness/redstart.git",
    [string]$Branch = "main",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$SetupArgs
)

$ErrorActionPreference = "Stop"

function Show-Usage {
    Write-Host @"
Usage:
  irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex
  .\scripts\setup-server.ps1 [OPTIONS] [SETUP_ARGS...]

Installs everything at the user level (%USERPROFILE%\.cargo, %APPDATA%\redstart,
LeastPrivilege Task Scheduler / Startup fallback) — no Administrator elevation required.
When run outside a Redstart git clone, installs directly from GitHub via `cargo install --git`
and leaves no temporary repository checkout behind.

Bootstrap options:
  -Rebuild / --rebuild                Force rebuilding and reinstalling redstart-server
  -RepoUrl <URL>                      Git repository URL for standalone installs
  -Branch <NAME>                      Git branch/ref for standalone installs (default: main)
  -NonInteractive / --non-interactive Accept recommended defaults without prompts
  -Help / -h / --help                 Show this help message

Any additional flags (e.g. --port, --https-port, --cwd, --no-tailscale, --no-service,
--tailscale-mode, --rotate-token, --no-auth, --print-token) are forwarded to
``redstart-server.exe setup``.
"@
}

$filteredArgs = @()
if ($SetupArgs) {
    for ($i = 0; $i -lt $SetupArgs.Count; $i++) {
        $arg = $SetupArgs[$i]
        switch ($arg) {
            "-h"                { $Help = $true }
            "--help"            { $Help = $true }
            "--rebuild"         { $Rebuild = $true }
            "--non-interactive" { $NonInteractive = $true }
            "--repo" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--repo requires a URL."; exit 1 }
                $i++
                $RepoUrl = $SetupArgs[$i]
            }
            "--branch" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--branch requires a branch/ref."; exit 1 }
                $i++
                $Branch = $SetupArgs[$i]
            }
            default             { $filteredArgs += $arg }
        }
    }
}

if ($Help) {
    Show-Usage
    exit 0
}

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host "Note: Administrator elevation is not required; Redstart installs strictly at the user level." -ForegroundColor Yellow
}

# Detect whether we are executing from inside a local Redstart repo checkout (handles empty $PSScriptRoot under `iex`).
$RootDir = $null
if ($PSScriptRoot) {
    $candidate = Resolve-Path (Join-Path $PSScriptRoot "..") -ErrorAction SilentlyContinue
    if ($candidate -and (Test-Path (Join-Path $candidate.Path "crates\redstart-server\Cargo.toml"))) {
        $RootDir = $candidate.Path
    }
}
if (-not $RootDir) {
    $cwdPath = (Get-Location).Path
    if (Test-Path (Join-Path $cwdPath "crates\redstart-server\Cargo.toml")) {
        $RootDir = $cwdPath
    }
}

$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$RustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
$env:CARGO_HOME = $CargoHome
$env:RUSTUP_HOME = $RustupHome
$CargoBin = Join-Path $CargoHome "bin"

function Add-CargoBinToPath {
    if ($env:PATH -notlike "*$CargoBin*") {
        $env:PATH = "$CargoBin;$env:PATH"
    }
}

function Refresh-ProcessPath {
    $machine = [Environment]::GetEnvironmentVariable("Path", "Machine")
    $user = [Environment]::GetEnvironmentVariable("Path", "User")
    $combined = @($CargoBin, $user, $machine) | Where-Object { $_ }
    $env:PATH = ($combined -join ";")
}

Add-CargoBinToPath

function Invoke-NativeCommand {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @()
    )
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $FilePath @Arguments 2>&1 | ForEach-Object { Write-Host "$_" }
        return [int]$LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Install-RustUserLevel {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $target = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
    $url = "https://static.rust-lang.org/rustup/dist/$target/rustup-init.exe"
    $shaUrl = "$url.sha256"
    $tmpDir = Join-Path $env:TEMP ("redstart-rustup-" + [IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
    $installer = Join-Path $tmpDir "rustup-init.exe"
    try {
        Write-Host "Downloading user-level rustup-init.exe from $url (no Administrator elevation required)..."
        Invoke-WebRequest -Uri $url -OutFile $installer -UseBasicParsing
        $shaText = (Invoke-WebRequest -Uri $shaUrl -UseBasicParsing).Content
        if ($shaText -is [byte[]]) {
            $shaText = [Text.Encoding]::ASCII.GetString($shaText)
        }
        $expectedSha = (($shaText.Trim()) -split '\s+')[0].ToLowerInvariant()
        if ($expectedSha -notmatch '^[0-9a-f]{64}$') {
            throw "Unexpected SHA-256 checksum payload from $shaUrl."
        }
        $actualSha = (Get-FileHash -Path $installer -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualSha -ne $expectedSha) {
            throw "SHA-256 mismatch for rustup-init.exe (expected $expectedSha, got $actualSha)."
        }
        # Rust's official rustup-init.exe is currently unsigned; reject tampered/untrusted signatures if one is present.
        $sig = Get-AuthenticodeSignature -FilePath $installer
        if ($sig.Status -ne "Valid" -and $sig.Status -ne "NotSigned") {
            throw "Refusing to run rustup-init.exe: Authenticode signature status is $($sig.Status)."
        }
        $rc = Invoke-NativeCommand -FilePath $installer -Arguments @("-y")
        if ($rc -ne 0) {
            Write-Warning "rustup-init.exe exited with code $rc."
            return $false
        }
        return $true
    } catch {
        Write-Warning "Direct rustup-init.exe install failed: $($_.Exception.Message)"
        return $false
    } finally {
        Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
    }
}

function Ensure-Rust {
    if (Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue) {
        return
    }
    Write-Host "Rust toolchain (cargo) was not found on PATH." -ForegroundColor Yellow
    if (-not $NonInteractive) {
        $ans = Read-Host "Install Rust (user-level into $CargoHome, no elevation) via rustup now? [Y/n]"
        if ($ans -match '^[Nn]') {
            Write-Host "Please install Rust from https://rustup.rs and re-run this script."
            exit 1
        }
    }
    # Prefer direct user-level rustup-init.exe first (zero UAC elevation); fall back to winget.
    $installed = Install-RustUserLevel
    if (-not $installed -and (Get-Command winget.exe -CommandType Application -ErrorAction SilentlyContinue)) {
        Write-Host "Falling back to winget install for Rustlang.Rustup..."
        $rc = Invoke-NativeCommand -FilePath "winget.exe" -Arguments @(
            "install", "--id", "Rustlang.Rustup", "-e", "--source", "winget",
            "--accept-source-agreements", "--accept-package-agreements"
        )
        if ($rc -ne 0) {
            Write-Error "winget failed installing Rustlang.Rustup (exit code $rc)."
            exit $rc
        }
    } elseif (-not $installed) {
        Write-Error "Failed installing Rust via rustup-init.exe. Please install Rust from https://rustup.rs and re-run."
        exit 1
    }
    Refresh-ProcessPath
    if (-not (Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue)) {
        Write-Host "Rust was installed, but cargo is not yet on this shell's PATH. Open a new PowerShell window and re-run this script." -ForegroundColor Yellow
        exit 1
    }
}

function Get-WorkspaceVersion {
    if (-not $RootDir) { return $null }
    $cargoToml = Join-Path $RootDir "Cargo.toml"
    if (Test-Path $cargoToml) {
        $match = Select-String -Path $cargoToml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
        if ($match) {
            return $match.Matches[0].Groups[1].Value
        }
    }
    return $null
}

function Resolve-ServerExe {
    $candidate = Join-Path $CargoBin "redstart-server.exe"
    if (Test-Path $candidate) {
        return $candidate
    }
    $cmd = Get-Command redstart-server.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    return $null
}

function Test-NeedsBuild {
    if ($Rebuild) { return $true }
    $exe = Resolve-ServerExe
    if (-not $exe) { return $true }
    & $exe setup --help *> $null
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Installed redstart-server.exe predates the setup wizard; rebuilding..." -ForegroundColor Yellow
        return $true
    }
    $repoVer = Get-WorkspaceVersion
    $installedOut = (& $exe --version 2>$null)
    if ($repoVer -and $installedOut) {
        $parts = ($installedOut -split '\s+')
        if ($parts.Length -ge 2 -and $parts[1] -ne $repoVer) {
            Write-Host "Installed redstart-server.exe ($($parts[1])) differs from repo ($repoVer); rebuilding..." -ForegroundColor Yellow
            return $true
        }
    }
    return $false
}

if (Test-NeedsBuild) {
    Ensure-Rust
    # On Windows, a running redstart-server.exe holds an exclusive file lock that blocks `cargo install --force`.
    # Stop the scheduled task / running process before replacing the binary (`setup` restarts it right after).
    $runningProcs = Get-Process -Name "redstart-server" -ErrorAction SilentlyContinue
    if ($runningProcs) {
        Write-Host "Stopping running redstart-server.exe before upgrading..." -ForegroundColor Yellow
        $null = Invoke-NativeCommand -FilePath "schtasks.exe" -Arguments @("/End", "/TN", "RedstartServer")
        $runningProcs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
    }
    if ($RootDir) {
        $cratePath = Join-Path $RootDir "crates\redstart-server"
        Write-Host "Building and installing redstart-server from local checkout ($RootDir) into $CargoBin..."
        $rc = Invoke-NativeCommand -FilePath "cargo.exe" -Arguments @("install", "--root", $CargoHome, "--path", $cratePath, "--locked", "--force")
    } else {
        Write-Host "Building and installing redstart-server from $RepoUrl ($Branch) into $CargoBin..."
        Write-Host "(Cargo manages a temporary build checkout automatically — no local repo clone will be left behind.)"
        $rc = Invoke-NativeCommand -FilePath "cargo.exe" -Arguments @("install", "--root", $CargoHome, "--git", $RepoUrl, "--branch", $Branch, "--locked", "--force", "redstart-server")
    }
    if ($rc -ne 0) {
        Write-Error "cargo install failed (exit code $rc)."
        exit $rc
    }
    Add-CargoBinToPath
}

$serverExe = Resolve-ServerExe
if (-not $serverExe) {
    Write-Error "redstart-server.exe was not found after installation."
    exit 1
}

$forward = @("setup")
if ($NonInteractive) { $forward += "--non-interactive" }
if ($filteredArgs.Count -gt 0) { $forward += $filteredArgs }
$rc = Invoke-NativeCommand -FilePath $serverExe -Arguments $forward
exit $rc
