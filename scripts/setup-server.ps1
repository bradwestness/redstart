#Requires -Version 5.1
<#
.SYNOPSIS
  Interactive Redstart server bootstrap script for Windows (user-level, no Administrator required).
.DESCRIPTION
  Works both standalone AND inside a local git clone:
    irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex

  - By default on standalone installs, downloads the latest tagged prebuilt `redstart-server.exe`
    from GitHub Releases, verifies SHA-256 against `SHA256SUMS.txt`, and installs into
    %LOCALAPPDATA%\Redstart\bin (zero Rust toolchain required).
  - Inside a local git clone (or with -FromSource / -Branch / -RepoUrl), builds & installs
    into %USERPROFILE%\.cargo\bin via Cargo (offering user-level rustup-init.exe if cargo is missing).
  - Runs `redstart-server.exe setup` (agent discovery, 256-bit token, Tailscale HTTPS,
    least-privilege Windows logon task / Startup folder fallback, and QR pairing).
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$Version = "",
    [ValidateSet("stable", "beta")]
    [string]$Channel = "stable",
    [string]$InstallDir = "",
    [switch]$FromSource,
    [switch]$Rebuild,
    [switch]$NonInteractive,
    [switch]$Help,
    [string]$RepoUrl = "https://github.com/bradwestness/redstart.git",
    [string]$Branch = "main",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$SetupArgs
)

$ErrorActionPreference = "Stop"

$ExplicitGitSource = $PSBoundParameters.ContainsKey("RepoUrl") -or $PSBoundParameters.ContainsKey("Branch")
$ChannelExplicit = $PSBoundParameters.ContainsKey("Channel")
$ReleaseRepo = if ($env:REDSTART_RELEASE_REPO) { $env:REDSTART_RELEASE_REPO } else { "bradwestness/redstart" }

function Show-Usage {
    Write-Host @"
Usage:
  irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex
  .\scripts\setup-server.ps1 [OPTIONS] [SETUP_ARGS...]

Installs everything at the user level (%LOCALAPPDATA%\Redstart\bin or %USERPROFILE%\.cargo\bin,
%APPDATA%\redstart, LeastPrivilege Task Scheduler / Startup fallback) — no Administrator required.

By default when run standalone, downloads the latest tagged GitHub Release binary and verifies
its SHA-256 checksum (no Rust toolchain required). Inside a local git clone, or when
-FromSource / -Branch / -RepoUrl is passed, builds from source via Cargo.

Bootstrap options:
  -Version / --version <TAG>          Install a specific tagged release (e.g. v0.2.0)
  -Channel / --channel <stable|beta>  Release channel for prebuilt installs (default: stable)
  -InstallDir / --install-dir <DIR>   Install directory for prebuilt binary
  -FromSource / --from-source         Compile from source via Cargo instead of prebuilt binary
  -Rebuild / --rebuild                Force reinstalling/rebuilding redstart-server
  -RepoUrl / --repo <URL>             Git repository URL for source installs
  -Branch / --branch <NAME>           Git branch/ref for source installs (default: main)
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
            "--from-source"     { $FromSource = $true }
            "--rebuild"         { $Rebuild = $true }
            "--non-interactive" { $NonInteractive = $true }
            "--version" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--version requires a tag."; exit 1 }
                $i++
                $Version = $SetupArgs[$i]
            }
            "--channel" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--channel requires stable or beta."; exit 1 }
                $i++
                $val = $SetupArgs[$i].ToLowerInvariant()
                if ($val -ne "stable" -and $val -ne "beta") {
                    Write-Error "--channel must be 'stable' or 'beta'."
                    exit 1
                }
                $Channel = $val
                $ChannelExplicit = $true
            }
            "--install-dir" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--install-dir requires a directory."; exit 1 }
                $i++
                $InstallDir = $SetupArgs[$i]
            }
            "--repo" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--repo requires a URL."; exit 1 }
                $i++
                $RepoUrl = $SetupArgs[$i]
                $ExplicitGitSource = $true
            }
            "--branch" {
                if ($i + 1 -ge $SetupArgs.Count) { Write-Error "--branch requires a branch/ref."; exit 1 }
                $i++
                $Branch = $SetupArgs[$i]
                $ExplicitGitSource = $true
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

if (-not $InstallDir) {
    $baseLocal = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE "AppData\Local" }
    $InstallDir = if ($env:REDSTART_INSTALL_DIR) { $env:REDSTART_INSTALL_DIR } else { Join-Path $baseLocal "Redstart\bin" }
}

$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$RustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
$env:CARGO_HOME = $CargoHome
$env:RUSTUP_HOME = $RustupHome
$CargoBin = Join-Path $CargoHome "bin"

function Add-DirToProcessPath {
    param([string]$Dir)
    if ($Dir -and ($env:PATH -notlike "*$Dir*")) {
        $env:PATH = "$Dir;$env:PATH"
    }
}

function Ensure-UserPathContains {
    param([string]$Dir)
    Add-DirToProcessPath -Dir $Dir
    try {
        $currentUserPath = [Environment]::GetEnvironmentVariable("Path", "User")
        $parts = @()
        if ($currentUserPath) { $parts = $currentUserPath -split ';' | Where-Object { $_ } }
        if ($parts -notcontains $Dir) {
            $newPath = (@($Dir) + $parts) -join ';'
            [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        }
    } catch {
        Write-Warning "Could not persist $Dir to user PATH: $($_.Exception.Message)"
    }
}

function Refresh-ProcessPath {
    $machine = [Environment]::GetEnvironmentVariable("Path", "Machine")
    $user = [Environment]::GetEnvironmentVariable("Path", "User")
    $combined = @($InstallDir, $CargoBin, $user, $machine) | Where-Object { $_ }
    $env:PATH = ($combined -join ";")
}

Add-DirToProcessPath -Dir $CargoBin
Add-DirToProcessPath -Dir $InstallDir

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

function Stop-RunningRedstartServer {
    # On Windows, a running redstart-server.exe holds an exclusive lock blocking binary replacement.
    $runningProcs = Get-Process -Name "redstart-server" -ErrorAction SilentlyContinue
    if ($runningProcs) {
        Write-Host "Stopping running redstart-server.exe before upgrading..." -ForegroundColor Yellow
        $null = Invoke-NativeCommand -FilePath "schtasks.exe" -Arguments @("/End", "/TN", "RedstartServer")
        $runningProcs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
    }
}

function Test-ValidReleaseRepo {
    param([string]$Repo)
    if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$') { return $false }
    $parts = $Repo.Split('/')
    foreach ($p in $parts) {
        if ($p -eq '.' -or $p -eq '..' -or $p.Contains('..')) { return $false }
    }
    return $true
}

function Test-ValidReleaseTag {
    param([string]$Tag)
    if ([string]::IsNullOrEmpty($Tag) -or $Tag.Length -gt 128) { return $false }
    if ($Tag -notmatch '^[A-Za-z0-9._+-]+$') { return $false }
    if ($Tag -eq '.' -or $Tag -eq '..' -or $Tag.Contains('..')) { return $false }
    return $true
}

function Test-AllowedDownloadUrl {
    param([string]$Url)
    if ([string]::IsNullOrWhiteSpace($Url)) { return $false }
    if ($Url -match '[\s\x00-\x1f\x7f]' -or $Url -match '/\.\.(/|$)') { return $false }
    $escapedRepo = [regex]::Escape($ReleaseRepo)
    $pattern = "^https://(github\.com/$escapedRepo/releases/download/|objects\.githubusercontent\.com/|release-assets\.githubusercontent\.com/)"
    return ($Url -match $pattern)
}

function Invoke-PinnedHttpsDownload {
    param(
        [Parameter(Mandatory = $true)][string]$Url,
        [Parameter(Mandatory = $true)][string]$OutFile,
        [hashtable]$Headers = @{},
        [int64]$MaxBytes = 50331648,
        [int]$MaxRedirects = 5
    )
    $currentUrl = $Url
    for ($hop = 0; $hop -le $MaxRedirects; $hop++) {
        if (-not (Test-AllowedDownloadUrl $currentUrl)) {
            throw "Refusing untrusted or non-HTTPS download URL: $currentUrl"
        }
        $req = [System.Net.HttpWebRequest]::Create($currentUrl)
        $req.Method = "GET"
        $req.AllowAutoRedirect = $false
        $req.Timeout = 90000
        $req.ReadWriteTimeout = 90000
        $req.UserAgent = "redstart-setup-script"
        foreach ($k in $Headers.Keys) {
            if ($k -eq "Accept") { $req.Accept = [string]$Headers[$k] }
            elseif ($k -ne "User-Agent") { $req.Headers.Add($k, [string]$Headers[$k]) }
        }
        $resp = $null
        try {
            $resp = [System.Net.HttpWebResponse]$req.GetResponse()
        } catch [System.Net.WebException] {
            if ($_.Exception.Response) {
                $resp = [System.Net.HttpWebResponse]$_.Exception.Response
            } else {
                throw
            }
        }
        try {
            $code = [int]$resp.StatusCode
            if ($code -in @(301, 302, 303, 307, 308)) {
                $loc = $resp.Headers["Location"]
                if ([string]::IsNullOrWhiteSpace($loc)) {
                    throw "Redirect response ($code) missing Location header."
                }
                if ($hop -ge $MaxRedirects) {
                    throw "Too many redirects downloading $Url."
                }
                $currentUrl = (New-Object System.Uri ([Uri]$currentUrl), $loc).AbsoluteUri
                continue
            }
            if ($code -lt 200 -or $code -ge 300) {
                throw "HTTP $code downloading $currentUrl"
            }
            if ($resp.ContentLength -gt 0 -and $resp.ContentLength -gt $MaxBytes) {
                throw "Download from $currentUrl exceeds size limit ($($resp.ContentLength) > $MaxBytes bytes)."
            }
            $inStream = $resp.GetResponseStream()
            $outStream = [IO.File]::Create($OutFile)
            try {
                $buf = New-Object byte[] 65536
                [int64]$total = 0
                while (($read = $inStream.Read($buf, 0, $buf.Length)) -gt 0) {
                    $total += $read
                    if ($total -gt $MaxBytes) {
                        throw "Download from $currentUrl exceeded maximum allowed size ($MaxBytes bytes)."
                    }
                    $outStream.Write($buf, 0, $read)
                }
            } finally {
                $outStream.Dispose()
                $inStream.Dispose()
            }
            return
        } finally {
            if ($resp) { $resp.Dispose() }
        }
    }
    throw "Too many redirects downloading $Url."
}

function Parse-SemVerTag {
    param([string]$Tag)
    $s = $Tag.Trim()
    if ($s.StartsWith("v")) { $s = $s.Substring(1) }
    $plusIdx = $s.IndexOf('+')
    if ($plusIdx -ge 0) { $s = $s.Substring(0, $plusIdx) }
    $dashIdx = $s.IndexOf('-')
    $core = if ($dashIdx -ge 0) { $s.Substring(0, $dashIdx) } else { $s }
    $pre = if ($dashIdx -ge 0) { $s.Substring($dashIdx + 1) } else { "" }
    $parts = $core.Split('.')
    if ($parts.Length -ne 3) { return $null }
    [uint64]$maj = 0; [uint64]$min = 0; [uint64]$pat = 0
    if (-not [uint64]::TryParse($parts[0], [ref]$maj) -or
        -not [uint64]::TryParse($parts[1], [ref]$min) -or
        -not [uint64]::TryParse($parts[2], [ref]$pat)) {
        return $null
    }
    $preIds = @()
    if ($pre) { $preIds = @($pre.Split('.') | Where-Object { $_ -ne "" }) }
    return [PSCustomObject]@{ Major = $maj; Minor = $min; Patch = $pat; Pre = $preIds }
}

function Compare-SemVerTags {
    param([string]$A, [string]$B)
    $pa = Parse-SemVerTag $A
    $pb = Parse-SemVerTag $B
    if (-not $pa -and -not $pb) { return [string]::CompareOrdinal($A, $B) }
    if (-not $pa) { return -1 }
    if (-not $pb) { return 1 }
    if ($pa.Major -ne $pb.Major) { return $pa.Major.CompareTo($pb.Major) }
    if ($pa.Minor -ne $pb.Minor) { return $pa.Minor.CompareTo($pb.Minor) }
    if ($pa.Patch -ne $pb.Patch) { return $pa.Patch.CompareTo($pb.Patch) }
    if ($pa.Pre.Count -eq 0 -and $pb.Pre.Count -eq 0) { return 0 }
    if ($pa.Pre.Count -eq 0) { return 1 }
    if ($pb.Pre.Count -eq 0) { return -1 }
    $limit = [Math]::Min($pa.Pre.Count, $pb.Pre.Count)
    for ($i = 0; $i -lt $limit; $i++) {
        $ia = $pa.Pre[$i]; $ib = $pb.Pre[$i]
        [uint64]$na = 0; [uint64]$nb = 0
        $da = [uint64]::TryParse($ia, [ref]$na)
        $db = [uint64]::TryParse($ib, [ref]$nb)
        if ($da -and $db) {
            if ($na -ne $nb) { return $na.CompareTo($nb) }
        } elseif ($da -ne $db) {
            if ($da) { return -1 } else { return 1 }
        } else {
            $ord = [string]::CompareOrdinal($ia, $ib)
            if ($ord -ne 0) { return $ord }
        }
    }
    return $pa.Pre.Count.CompareTo($pb.Pre.Count)
}

function Find-MatchingReleaseAsset {
    param(
        $Releases,
        [string]$Target,
        [bool]$AllowPrerelease
    )
    $best = $null
    foreach ($rel in @($Releases)) {
        if (-not $rel -or $rel.draft) { continue }
        if (-not $AllowPrerelease -and $rel.prerelease) { continue }
        $tag = [string]$rel.tag_name
        if (-not (Test-ValidReleaseTag $tag)) { continue }
        $wantName = "redstart-server-$tag-$Target.zip"
        $archiveAsset = $rel.assets | Where-Object { $_.name -eq $wantName } | Select-Object -First 1
        $sumsAsset = $rel.assets | Where-Object { $_.name -eq "SHA256SUMS.txt" } | Select-Object -First 1
        if ($archiveAsset -and $sumsAsset) {
            $candidate = [PSCustomObject]@{
                Tag         = $tag
                ArchiveName = $wantName
                ArchiveUrl  = [string]$archiveAsset.browser_download_url
                SumsUrl     = [string]$sumsAsset.browser_download_url
            }
            if (-not $best -or (Compare-SemVerTags $candidate.Tag $best.Tag) -gt 0) {
                $best = $candidate
            }
        }
    }
    return $best
}

function Install-PrebuiltBinary {
    if (-not (Test-ValidReleaseRepo $ReleaseRepo)) {
        throw "Invalid REDSTART_RELEASE_REPO '$ReleaseRepo' (expected owner/repo)."
    }
    if ($Version -and -not (Test-ValidReleaseTag $Version)) {
        throw "Invalid release tag '$Version'."
    }
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $isArm64 = ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") -or ($env:PROCESSOR_ARCHITEW6432 -eq "ARM64")
    $target = if ($isArm64) { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
    $apiBase = "https://api.github.com/repos/$ReleaseRepo"
    $headers = @{
        "Accept"     = "application/vnd.github+json"
        "User-Agent" = "redstart-setup-script"
    }

    $match = $null
    if ($Version) {
        $normTag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
        if (-not (Test-ValidReleaseTag $normTag)) {
            throw "Invalid release tag '$normTag'."
        }
        Write-Host "Fetching GitHub Release $normTag for $target..."
        $rel = Invoke-RestMethod -Uri "$apiBase/releases/tags/$normTag" -Headers $headers -UseBasicParsing
        $match = Find-MatchingReleaseAsset -Releases @($rel) -Target $target -AllowPrerelease $true
        if (-not $match) {
            throw "Release '$normTag' does not contain a prebuilt asset for $target + SHA256SUMS.txt."
        }
    } else {
        if ($Channel -eq "stable") {
            $rels = $null
            try {
                $rels = Invoke-RestMethod -Uri "$apiBase/releases?per_page=20" -Headers $headers -UseBasicParsing
                $match = Find-MatchingReleaseAsset -Releases $rels -Target $target -AllowPrerelease $false
            } catch {}
            if (-not $match) {
                try {
                    $rel = Invoke-RestMethod -Uri "$apiBase/releases/latest" -Headers $headers -UseBasicParsing
                    $match = Find-MatchingReleaseAsset -Releases @($rel) -Target $target -AllowPrerelease $false
                } catch {}
            }
            if (-not $match -and -not $ChannelExplicit) {
                try {
                    if (-not $rels) {
                        $rels = Invoke-RestMethod -Uri "$apiBase/releases?per_page=20" -Headers $headers -UseBasicParsing
                    }
                    $match = Find-MatchingReleaseAsset -Releases $rels -Target $target -AllowPrerelease $true
                } catch {}
            }
        } else {
            try {
                $rels = Invoke-RestMethod -Uri "$apiBase/releases?per_page=20" -Headers $headers -UseBasicParsing
                $match = Find-MatchingReleaseAsset -Releases $rels -Target $target -AllowPrerelease $true
            } catch {}
        }
        if (-not $match) {
            Write-Warning "No tagged GitHub Release with prebuilt $target server binaries found for channel '$Channel'."
            return $false
        }
    }

    if (-not (Test-ValidReleaseTag $match.Tag) -or $match.ArchiveName -ne "redstart-server-$($match.Tag)-$target.zip") {
        throw "Refusing invalid release metadata from GitHub Releases."
    }
    if (-not (Test-AllowedDownloadUrl $match.ArchiveUrl) -or -not (Test-AllowedDownloadUrl $match.SumsUrl)) {
        throw "Refusing untrusted release asset download URL."
    }

    $tmpDir = Join-Path $env:TEMP ("redstart-install-" + [IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
    try {
        Write-Host "Downloading $($match.ArchiveName) ($($match.Tag)) and SHA256SUMS.txt..."
        $sumsPath = Join-Path $tmpDir "SHA256SUMS.txt"
        $archivePath = Join-Path $tmpDir "release-archive.zip"
        Invoke-PinnedHttpsDownload -Url $match.SumsUrl -OutFile $sumsPath -Headers $headers -MaxBytes 262144
        Invoke-PinnedHttpsDownload -Url $match.ArchiveUrl -OutFile $archivePath -Headers $headers -MaxBytes 50331648

        $expectedSha = $null
        foreach ($line in (Get-Content -Path $sumsPath)) {
            $trimmed = $line.Trim()
            if (-not $trimmed -or $trimmed.StartsWith("#")) { continue }
            $parts = $trimmed -split '\s+'
            if ($parts.Length -ne 2) { continue }
            $fname = $parts[1].TrimStart('*')
            if ($fname.StartsWith("./")) { $fname = $fname.Substring(2) }
            if ($fname -eq $match.ArchiveName -and $parts[0] -match '^[0-9a-fA-F]{64}$') {
                $expectedSha = $parts[0].ToLowerInvariant()
                break
            }
        }
        if (-not $expectedSha) {
            throw "$($match.ArchiveName) was not found in SHA256SUMS.txt."
        }
        $actualSha = (Get-FileHash -Path $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualSha -ne $expectedSha) {
            throw "SHA-256 mismatch for $($match.ArchiveName) (expected $expectedSha, got $actualSha)."
        }
        Write-Host "Verified SHA-256 checksum ($($actualSha.Substring(0, 12))...)."

        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $staged = Join-Path $tmpDir "redstart-server.exe"
        $zip = [IO.Compression.ZipFile]::OpenRead($archivePath)
        try {
            $entry = $zip.Entries | Where-Object {
                $_.FullName -notlike "*..*" -and
                $_.FullName -notmatch '^[\\/]|^[A-Za-z]:|[\\/]$' -and
                $_.Name -eq "redstart-server.exe" -and
                $_.Length -gt 0 -and
                $_.Length -le 67108864
            } | Select-Object -First 1
            if (-not $entry) {
                throw "Release archive did not contain a valid redstart-server.exe entry."
            }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $staged, $true)
        } finally {
            $zip.Dispose()
        }

        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        $global:LASTEXITCODE = -1
        try {
            $rawVer = & $staged --version 2>$null
            $verOk = $?
            $verCode = [int]$global:LASTEXITCODE
            $verOut = ($rawVer | Out-String).Trim()
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if (-not $verOk -or $verCode -ne 0 -or $verOut -notlike "redstart-server *") {
            throw "Downloaded binary failed --version smoke test: $verOut"
        }

        Stop-RunningRedstartServer
        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
        $dest = Join-Path $InstallDir "redstart-server.exe"
        Copy-Item -Path $staged -Destination $dest -Force
        Ensure-UserPathContains -Dir $InstallDir
        Write-Host "Installed $verOut into $dest."
        return $true
    } finally {
        Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
    }
}

function Install-RustUserLevel {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $isArm64 = ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") -or ($env:PROCESSOR_ARCHITEW6432 -eq "ARM64")
    $target = if ($isArm64) { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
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

$UseSource = $FromSource.IsPresent -or $ExplicitGitSource -or ($RootDir -and (-not $Version) -and (-not $ChannelExplicit))

function Resolve-ServerExe {
    if (-not $UseSource) {
        $prebuilt = Join-Path $InstallDir "redstart-server.exe"
        if (Test-Path $prebuilt) { return $prebuilt }
    }
    $cargoCandidate = Join-Path $CargoBin "redstart-server.exe"
    if (Test-Path $cargoCandidate) { return $cargoCandidate }
    $fallbackPrebuilt = Join-Path $InstallDir "redstart-server.exe"
    if (Test-Path $fallbackPrebuilt) { return $fallbackPrebuilt }
    $cmd = Get-Command redstart-server.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Test-NeedsInstall {
    if ($Rebuild -or $Version -or $ChannelExplicit) { return $true }
    $exe = Resolve-ServerExe
    if (-not $exe) { return $true }
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $exe setup --help *> $null
        $setupHelpExit = [int]$LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
    if ($setupHelpExit -ne 0) {
        Write-Host "Installed redstart-server.exe predates the setup wizard; upgrading..." -ForegroundColor Yellow
        return $true
    }
    if ($UseSource) {
        $repoVer = Get-WorkspaceVersion
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $installedOut = (& $exe --version 2>$null | Out-String).Trim()
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($repoVer -and $installedOut) {
            $parts = ($installedOut -split '\s+')
            if ($parts.Length -ge 2 -and $parts[1] -ne $repoVer) {
                Write-Host "Installed redstart-server.exe ($($parts[1])) differs from repo ($repoVer); rebuilding..." -ForegroundColor Yellow
                return $true
            }
        }
    }
    return $false
}

function Build-FromSource {
    Ensure-Rust
    Stop-RunningRedstartServer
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
    Add-DirToProcessPath -Dir $CargoBin
}

if (Test-NeedsInstall) {
    if (-not $UseSource) {
        $ok = Install-PrebuiltBinary
        if (-not $ok) {
            Write-Host "Falling back to building from source via Cargo..." -ForegroundColor Yellow
            $UseSource = $true
            Build-FromSource
        }
    } else {
        Build-FromSource
    }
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
