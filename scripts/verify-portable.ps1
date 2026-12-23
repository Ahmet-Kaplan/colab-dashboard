param(
    [string]$ExePath = "",
    [switch]$SkipHiddenLaunch,
    [switch]$KeepCache,
    [int]$TimeoutSeconds = 20
)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

function Write-Info($msg) { Write-Host "[verify-portable] $msg" -ForegroundColor Cyan }
function Fail($msg) {
    Write-Host "[error] $msg" -ForegroundColor Red
    exit 1
}

if (-not $ExePath) {
    $candidates = Get-ChildItem -Path (Join-Path $RootDir "src-tauri\target\portable") -Filter "Colab-Dashboard-Portable-*-x64.exe" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending
    if (-not $candidates) { Fail "No portable EXE found. Run scripts\build-portable.ps1 first or pass -ExePath." }
    $ExePath = $candidates[0].FullName
}
if (-not (Test-Path -LiteralPath $ExePath)) { Fail "Portable EXE not found: $ExePath" }
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path

$tempRoot = Join-Path $env:TEMP ("colab-portable-verify-" + [Guid]::NewGuid().ToString("N"))
$localAppData = Join-Path $tempRoot "localappdata"
$appData = Join-Path $tempRoot "appdata"
New-Item -ItemType Directory -Path $localAppData -Force | Out-Null
New-Item -ItemType Directory -Path $appData -Force | Out-Null

$oldLocal = $env:LOCALAPPDATA
$oldAppData = $env:APPDATA
$oldCacheOverride = $env:COLAB_PORTABLE_CACHE_DIR

function Invoke-Preflight {
    param([string]$Label)
    $lines = & $ExePath --portable-preflight 2>&1
    $code = $LASTEXITCODE
    $text = ($lines | Out-String)
    Write-Host "--- $Label (exit $code) ---"
    Write-Host $text.TrimEnd()
    if ($code -ne 0) { Fail "$Label failed with exit code $code" }
    $parsed = @{}
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^([A-Za-z0-9_]+)=(.*)$') { $parsed[$Matches[1]] = $Matches[2].Trim() }
    }
    if (-not $parsed.ContainsKey("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER")) {
        Fail "$Label did not report WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"
    }
    $runtime = $parsed["WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"]
    if (-not (Test-Path -LiteralPath (Join-Path $runtime "msedgewebview2.exe"))) {
        Fail "$Label reported a runtime folder without msedgewebview2.exe: $runtime"
    }
    return $parsed
}

function Get-DescendantPids {
    param([int]$ParentPid)
    $all = @()
    $queue = @($ParentPid)
    while ($queue.Count -gt 0) {
        $current = $queue[0]
        if ($queue.Count -gt 1) { $queue = $queue[1..($queue.Count - 1)] } else { $queue = @() }
        $children = Get-CimInstance Win32_Process -Filter "ParentProcessId=$current" -ErrorAction SilentlyContinue
        foreach ($child in $children) {
            $all += [int]$child.ProcessId
            $queue += [int]$child.ProcessId
        }
    }
    return $all
}

try {
    Write-Info "Portable EXE: $ExePath"
    Write-Info "Isolated LOCALAPPDATA/APPDATA under $tempRoot"
    $env:LOCALAPPDATA = $localAppData
    $env:APPDATA = $appData
    Remove-Item Env:\COLAB_PORTABLE_CACHE_DIR -ErrorAction SilentlyContinue

    Write-Info "First launch (extracts embedded WebView2 runtime)..."
    $first = Invoke-Preflight -Label "first preflight"
    if ($first["cache"] -ne "miss") { Fail "First run should extract the payload (cache=miss), got cache=$($first['cache'])" }
    $cacheDir = $first["cache_dir"]
    $lockPath = $first["lock"]
    $runtimeDir = $first["WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"]
    if (-not (Test-Path -LiteralPath (Join-Path $cacheDir "colab-dashboard.exe"))) { Fail "Extracted app exe missing in $cacheDir" }
    if (-not (Test-Path -LiteralPath $lockPath)) { Fail "Lock file missing: $lockPath" }
    $lockText = Get-Content -Raw -LiteralPath $lockPath
    if ($lockText -notmatch 'version=' -or $lockText -notmatch 'sha256=') { Fail "Lock file is missing version/sha256 metadata." }
    $firstLockTime = (Get-Item -LiteralPath $lockPath).LastWriteTimeUtc
    Write-Host "[ok] first preflight extracted runtime to $cacheDir"

    Write-Info "Second launch (must reuse the cache without re-extracting)..."
    $second = Invoke-Preflight -Label "second preflight"
    if ($second["cache"] -ne "hit") { Fail "Second run should reuse the cache (cache=hit), got cache=$($second['cache'])" }
    if ($second["cache_dir"] -ne $cacheDir) { Fail "Second run used a different cache directory." }
    if ($second["WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"] -ne $runtimeDir) { Fail "Second run reported a different runtime folder." }
    $secondLockTime = (Get-Item -LiteralPath $lockPath).LastWriteTimeUtc
    if ($secondLockTime -ne $firstLockTime) { Fail "Second run rewrote the lock file; cache was not reused." }
    Write-Host "[ok] second preflight reused cache and lock file"

    if (-not $SkipHiddenLaunch) {
        Write-Info "Hidden launch with separate app data directory..."
        $proc = Start-Process -FilePath $ExePath -PassThru -WindowStyle Hidden
        $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
        $appPid = $null
        while ((Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 500
            $children = @(Get-DescendantPids -ParentPid $proc.Id)
            foreach ($childPid in $children) {
                $child = Get-Process -Id $childPid -ErrorAction SilentlyContinue
                if ($child -and $child.ProcessName -like "colab-dashboard*") { $appPid = $childPid; break }
            }
            if ($appPid) { break }
            if ($proc.HasExited -and -not $appPid) {
                Fail "Portable EXE exited during hidden launch (exit $($proc.ExitCode)) before starting the app."
            }
        }
        if (-not $appPid) { Fail "Embedded app did not start within $TimeoutSeconds seconds." }
        Start-Sleep -Seconds 2
        $appProc = Get-Process -Id $appPid -ErrorAction SilentlyContinue
        if (-not $appProc) { Fail "Embedded app exited shortly after launch." }
        Write-Host "[ok] embedded app started (pid $appPid) from cache with bundled WebView2"
        $descendants = @(Get-DescendantPids -ParentPid $proc.Id) + @($appPid)
        foreach ($pidToStop in ($descendants | Sort-Object -Descending -Unique)) {
            Stop-Process -Id $pidToStop -Force -ErrorAction SilentlyContinue
        }
        if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 500
    } else {
        Write-Info "Skipping hidden app launch (-SkipHiddenLaunch)."
    }

    Write-Host "[ok] portable verification passed"
    exit 0
} finally {
    if ($null -eq $oldLocal) { Remove-Item Env:\LOCALAPPDATA -ErrorAction SilentlyContinue } else { $env:LOCALAPPDATA = $oldLocal }
    if ($null -eq $oldAppData) { Remove-Item Env:\APPDATA -ErrorAction SilentlyContinue } else { $env:APPDATA = $oldAppData }
    if ($oldCacheOverride) { $env:COLAB_PORTABLE_CACHE_DIR = $oldCacheOverride }
    if (-not $KeepCache -and (Test-Path -LiteralPath $tempRoot)) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
    } elseif ($KeepCache) {
        Write-Host "[verify-portable] kept temporary data: $tempRoot"
    }
}
