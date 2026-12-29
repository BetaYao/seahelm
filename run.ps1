<#
.SYNOPSIS
Build and launch the GPUI Seahelm client on Windows (counterpart to ./run.sh on macOS).

.EXAMPLE
.\run.ps1
.\run.ps1 -Release
.\run.ps1 -CleanRestart
.\run.ps1 -SkipDaemons -DebugKeys
.\run.ps1 -Wait
.\run.ps1 -Session test-pane
#>
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$CleanRestart,
    [switch]$SkipDaemons,
    [switch]$KillAll,
    [switch]$Wait,
    [switch]$DebugKeys,
    [switch]$Stats,
    [string]$Session
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = $PSScriptRoot
$GpuiDir = Join-Path $Root "clients\gpui"
$DaemonDir = Join-Path $Root "seahelmd"
$Profile = if ($Release) { "release" } else { "debug" }

# Make sure freshly installed toolchain directories are on PATH even in older shells.
$ExtraPaths = @(
    (Join-Path $env:USERPROFILE ".cargo\bin"),
    "C:\Program Files\LLVM\bin"
)
$ZigRoot = Join-Path $env:LOCALAPPDATA "Programs\zig"
if (Test-Path $ZigRoot) {
    $ZigBin = Get-ChildItem -Path $ZigRoot -Directory -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
    if ($ZigBin) {
        $ExtraPaths += $ZigBin
    }
}
foreach ($p in $ExtraPaths) {
    if ((Test-Path $p) -and ($env:PATH -notlike "*$p*")) {
        $env:PATH = "$p;$env:PATH"
    }
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found on PATH. Install the Rust toolchain first (https://rustup.rs)."
}

# Ensure vendored libghostty-vt exists for this Windows architecture, matching run.sh's GhosttyKit check.
$Arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "aarch64" } else { "x86_64" }
$VtSlice = "libghostty-vt-windows-$Arch"
$VtDir = if ($env:KEEP_GHOSTTY_VT_DIR) {
    $env:KEEP_GHOSTTY_VT_DIR
} else {
    Join-Path $DaemonDir "vendor\$VtSlice"
}
$VtLib = Join-Path $VtDir "ghostty-vt-static.lib"

if (-not (Test-Path $VtLib)) {
    Write-Host "==> libghostty-vt missing ($VtLib) — running seahelmd/vendor/build-vt.sh..."
    $GitBash = "C:\Program Files\Git\bin\bash.exe"
    if (-not (Test-Path $GitBash)) {
        throw "Git Bash not found at $GitBash (needed to run seahelmd/vendor/build-vt.sh)."
    }
    $PosixRoot = "/" + ($Root -replace "^([A-Za-z]):", { $_.Groups[1].Value.ToLower() } -replace "\\", "/")
    & $GitBash -lc "cd '$PosixRoot' && seahelmd/vendor/build-vt.sh $Arch-windows-msvc seahelmd/vendor/$VtSlice"
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to build libghostty-vt (exit code $LASTEXITCODE)."
    }
}

$Exe = Join-Path $GpuiDir "target\$Profile\seahelm-gpui.exe"
$ExeFull = [System.IO.Path]::GetFullPath($Exe)

# Stop previously launched dev seahelm-gpui before overwriting/deleting the .exe.
# Leave any separately installed Seahelm GPUI instance alone unless -KillAll is
# passed, and never kill seahelmd (killing seahelmd ends active terminal sessions).
function Stop-ExistingDevGpui {
    $Running = @(Get-Process -Name "seahelm-gpui" -ErrorAction SilentlyContinue)
    $ToStop = @()
    foreach ($proc in $Running) {
        $procPath = $null
        try { $procPath = $proc.Path } catch {}
        if ($KillAll -or ($procPath -and ([System.IO.Path]::GetFullPath($procPath) -ieq $ExeFull))) {
            $ToStop += $proc
        }
    }
    if ($ToStop.Count -gt 0) {
        Write-Host "==> Stopping existing dev seahelm-gpui..."
        foreach ($proc in $ToStop) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
        for ($i = 0; $i -lt 50; $i++) {
            $stillUp = $ToStop | Where-Object { Get-Process -Id $_.Id -ErrorAction SilentlyContinue }
            if (-not $stillUp) { break }
            Start-Sleep -Milliseconds 100
        }
    }
}

if ($CleanRestart) {
    Stop-ExistingDevGpui
    Write-Host "==> Performing clean restart (clearing clients\gpui\target)..."
    $GpuiTarget = Join-Path $GpuiDir "target"
    if (Test-Path $GpuiTarget) {
        Remove-Item -Recurse -Force $GpuiTarget
    }
}

$CargoArgs = @("build", "--locked")
if ($Release) {
    $CargoArgs += "--release"
}

# Stop existing dev seahelm-gpui before stopping seahelm-core so the running
# window's watchdog does not respawn seahelm-core mid-build.
Stop-ExistingDevGpui

if (-not $SkipDaemons) {
    # Restart seahelm-core so the rebuilt binary takes over the named pipe
    # (seahelm-gpui restarts it on launch). Never kill seahelmd — it owns
    # active terminal sessions.
    $RunningCore = @(Get-Process -Name "seahelm-core" -ErrorAction SilentlyContinue)
    if ($RunningCore.Count -gt 0) {
        Write-Host "==> Stopping existing seahelm-core so rebuilt binary takes over..."
        foreach ($proc in $RunningCore) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
        for ($i = 0; $i -lt 50; $i++) {
            $stillUp = $RunningCore | Where-Object { Get-Process -Id $_.Id -ErrorAction SilentlyContinue }
            if (-not $stillUp) { break }
            Start-Sleep -Milliseconds 100
        }
    }

    # Skip overwriting seahelmd if it is actively running from this checkout.
    $LocalSeahelmd = [System.IO.Path]::GetFullPath((Join-Path $DaemonDir "target\$Profile\seahelmd.exe"))
    $RunningSeahelmdPaths = @(
        Get-Process -Name "seahelmd" -ErrorAction SilentlyContinue |
            ForEach-Object { try { [System.IO.Path]::GetFullPath($_.Path) } catch {} }
    )
    $DaemonPkgs = @("-p", "seahelm-core")
    if ($RunningSeahelmdPaths -notcontains $LocalSeahelmd) {
        $DaemonPkgs += @("-p", "seahelmd")
    } else {
        Write-Host "==> Skipping seahelmd rebuild (running from $LocalSeahelmd)"
    }
    Write-Host "==> Building companion daemons ($Profile)..."
    Push-Location $DaemonDir
    try {
        & cargo @CargoArgs @DaemonPkgs
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to build daemons (exit code $LASTEXITCODE)."
        }
    } finally {
        Pop-Location
    }
}

Write-Host "==> Building Seahelm GPUI ($Profile)..."
Push-Location $GpuiDir
try {
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to build seahelm-gpui (exit code $LASTEXITCODE)."
    }
} finally {
    Pop-Location
}

if (-not (Test-Path $Exe)) {
    throw "Expected binary not found: $Exe"
}

if ($DebugKeys) { $env:SEAHELM_GPUI_KEYS = "1" }
if ($Stats) { $env:SEAHELM_GPUI_STATS = "1" }

$LogDir = Join-Path $env:LOCALAPPDATA "seahelm"
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$OutLog = Join-Path $LogDir "run.log"
$ErrLog = Join-Path $LogDir "run.err.log"
try {
    "" | Set-Content -Path $OutLog -NoNewline
    "" | Set-Content -Path $ErrLog -NoNewline
} catch {
    # A detached daemon started by a previous dev run may still hold the old log handle.
    $Stamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $OutLog = Join-Path $LogDir "run-$Stamp.log"
    $ErrLog = Join-Path $LogDir "run-$Stamp.err.log"
}

$OtherInstances = @(
    Get-Process -Name "seahelm-gpui" -ErrorAction SilentlyContinue |
        Where-Object {
            $p = $null
            try { $p = [System.IO.Path]::GetFullPath($_.Path) } catch {}
            $p -and ($p -ine $ExeFull)
        }
)
if ($OtherInstances.Count -gt 0) {
    Write-Host "    (note: another Seahelm GPUI instance is also running; test in the newly opened window or pass -KillAll)"
}

$LaunchArgs = @()
if ($Session) {
    $LaunchArgs += @("--session", $Session)
}

Write-Host "==> Launching Seahelm GPUI ($Exe)"
Write-Host "    Logs: $OutLog | $ErrLog"
if ($Wait) {
    $StartParams = @{
        FilePath               = $Exe
        WorkingDirectory       = $Root
        RedirectStandardOutput = $OutLog
        RedirectStandardError  = $ErrLog
    }
    if ($LaunchArgs.Count -gt 0) {
        $StartParams["ArgumentList"] = $LaunchArgs
    }
    Write-Host "    Waiting for Seahelm GPUI to exit (-Wait)..."
    $proc = Start-Process @StartParams -PassThru -Wait
    if ($null -ne $proc -and $null -ne $proc.ExitCode) {
        exit $proc.ExitCode
    }
} else {
    # Launch via WMI (Win32_Process.Create) so the new GUI process breaks completely
    # free of the caller's ConPTY console group and any Windows Job Object
    # (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) when run.ps1 is invoked inside a
    # Seahelm terminal pane or an AI agent session, while hiding the debug
    # build's auxiliary console window.
    $LauncherCmd = Join-Path $LogDir "launch-gpui.cmd"
    $QuotedArgs = ($LaunchArgs | ForEach-Object { "`"$($_ -replace '"', '\"')`"" }) -join " "
    $ExtraPathPrefix = ($ExtraPaths | Where-Object { Test-Path $_ }) -join ";"
    $CmdLines = @(
        "@echo off",
        "cd /d `"$Root`""
    )
    if ($ExtraPathPrefix) { $CmdLines += "set `"PATH=$ExtraPathPrefix;%PATH%`"" }
    if ($DebugKeys) { $CmdLines += "set `"SEAHELM_GPUI_KEYS=1`"" }
    if ($Stats)     { $CmdLines += "set `"SEAHELM_GPUI_STATS=1`"" }
    $ExecLine = "`"$Exe`""
    if ($QuotedArgs) { $ExecLine += " $QuotedArgs" }
    $ExecLine += " > `"$OutLog`" 2> `"$ErrLog`""
    $CmdLines += $ExecLine
    [System.IO.File]::WriteAllLines($LauncherCmd, $CmdLines, [System.Text.Encoding]::Default)

    $LaunchedDetached = $false
    try {
        $Startup = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{
            ShowWindow = [uint16]0
        }
        $Res = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
            CommandLine               = "cmd.exe /d /c `"$LauncherCmd`""
            CurrentDirectory          = $Root
            ProcessStartupInformation = $Startup
        }
        if ($Res.ReturnValue -eq 0) {
            $LaunchedDetached = $true
        }
    } catch {
        $LaunchedDetached = $false
    }

    if (-not $LaunchedDetached) {
        $StartParams = @{
            FilePath               = $Exe
            WorkingDirectory       = $Root
            WindowStyle            = "Hidden"
            RedirectStandardOutput = $OutLog
            RedirectStandardError  = $ErrLog
        }
        if ($LaunchArgs.Count -gt 0) {
            $StartParams["ArgumentList"] = $LaunchArgs
        }
        Start-Process @StartParams
    }
}
