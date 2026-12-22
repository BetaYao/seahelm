# Seahelm GPUI installer for Windows — downloads the latest (or given)
# release and installs it for this user, into the same folder the setup.exe
# uses: %LOCALAPPDATA%\Programs\Seahelm GPUI.
#
# Usage:
#   irm https://seahelm.dev/install.ps1 | iex
#   $env:SEAHELM_VERSION = 'v2.0.11'; irm https://seahelm.dev/install.ps1 | iex
#   $env:SEAHELM_INSTALL_DIR = 'D:\Seahelm GPUI'; irm https://seahelm.dev/install.ps1 | iex
#   .\install.ps1 v2.0.11
#
# x86_64 and ARM64 each get their native setup.exe. The installer is unsigned,
# so SmartScreen may ask once on a GUI run; this script unblocks the download
# and runs it silently.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = 'BetaYao/seahelm'

function Fail([string]$Message) {
    Write-Host "error: $Message" -ForegroundColor Red
    throw $Message
}

if ($env:OS -ne 'Windows_NT') {
    Fail 'seahelm GPUI for Windows is installed with this script; on macOS use install.sh'
}

$osArch = $null
try {
    $osArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
} catch {
    $osArch = $null
}
if (-not $osArch) {
    $osArch = $env:PROCESSOR_ARCHITEW6432
    if (-not $osArch) { $osArch = $env:PROCESSOR_ARCHITECTURE }
}

switch -Regex ($osArch) {
    '^(Arm64|ARM64)$' { $Arch = 'arm64' }
    '^(X64|AMD64)$'   { $Arch = 'x86_64' }
    default           { Fail "unsupported architecture: $osArch" }
}

$Version = $env:SEAHELM_VERSION
if (-not $Version -and $args.Count -ge 1 -and $args[0]) {
    $Version = [string]$args[0]
}

function Get-LatestTag {
    $headers = @{
        'User-Agent' = 'seahelm-install'
        'Accept'     = 'application/vnd.github+json'
    }
    try {
        $latest = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $headers
        if ($latest.tag_name) { return [string]$latest.tag_name }
    } catch {
        # Fall through to the releases/latest redirect, which needs no API.
    }

    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    try {
        $client.DefaultRequestHeaders.UserAgent.ParseAdd('seahelm-install')
        $resp = $client.GetAsync("https://github.com/$Repo/releases/latest").Result
        $location = $resp.Headers.Location
        if (-not $location) { Fail 'could not determine latest release' }
        $tag = ([string]$location).TrimEnd('/').Split('/')[-1]
        if (-not $tag) { Fail 'could not determine latest release' }
        return $tag
    } finally {
        $client.Dispose()
        $handler.Dispose()
    }
}

if (-not $Version) {
    $Version = Get-LatestTag
}
if ($Version -notmatch '^v') {
    $Version = "v$Version"
}

$Asset = "seahelm-gpui-windows-$Arch-setup.exe"
$Url = "https://github.com/$Repo/releases/download/$Version/$Asset"

$InstallDir = $env:SEAHELM_INSTALL_DIR
if (-not $InstallDir) {
    $InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\Seahelm GPUI'
}

$Tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("seahelm-install-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Tmp | Out-Null
$Setup = Join-Path $Tmp $Asset

try {
    Write-Host "==> Downloading Seahelm GPUI $Version ($Arch)"
    try {
        Invoke-WebRequest -Uri $Url -OutFile $Setup -UseBasicParsing
    } catch {
        Fail "download failed: $Url"
    }
    if (-not (Test-Path $Setup) -or ((Get-Item $Setup).Length -lt 1024)) {
        Fail "download failed: $Url"
    }

    Unblock-File -Path $Setup -ErrorAction SilentlyContinue

    Write-Host "==> Installing to $InstallDir"
    # One string: Start-Process joins an array with spaces and would split
    # the default path (`...\Seahelm GPUI`).
    $setupArgs = "/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /DIR=`"$InstallDir`""
    $proc = Start-Process -FilePath $Setup -ArgumentList $setupArgs -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        Fail "setup failed with exit code $($proc.ExitCode)"
    }
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}

$Exe = Join-Path $InstallDir 'seahelm-gpui.exe'
if (-not (Test-Path $Exe)) {
    Fail "install finished but $Exe is missing"
}

Write-Host "  Moored $Version in $InstallDir"
Write-Host "     Launch with: `"$Exe`""
Write-Host "     Or from the Start menu: Seahelm GPUI"
