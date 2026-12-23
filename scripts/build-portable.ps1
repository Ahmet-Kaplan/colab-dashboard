param(
    [string]$RuntimeCab = "",
    [string]$ManifestPath = "",
    [string]$OutputPath = "",
    [switch]$SkipFrontendBuild
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$RootDir  = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$UiDir    = Join-Path $RootDir "ui"
$TauriDir = Join-Path $RootDir "src-tauri"
if (-not $ManifestPath) { $ManifestPath = Join-Path $RootDir "packaging\webview2-runtime.json" }
if (-not (Test-Path -LiteralPath $ManifestPath)) {
    Write-Host "[error] WebView2 manifest not found: $ManifestPath" -ForegroundColor Red
    exit 1
}

function Write-Info($msg) { Write-Host "[build-portable] $msg" -ForegroundColor Cyan }
function Write-Ok($msg)   { Write-Host "[ok]             $msg" -ForegroundColor Green }
function Fail($msg) {
    Write-Host "[error] $msg" -ForegroundColor Red
    exit 1
}

$manifest = Get-Content -Raw -LiteralPath $ManifestPath | ConvertFrom-Json
$version = [string]$manifest.version
$url = [string]$manifest.url
$expectedSha = ([string]$manifest.sha256).ToLowerInvariant()
if (-not $version) { Fail "Manifest is missing version." }
if (-not ([Uri]::TryCreate($url, [UriKind]::Absolute, [ref]$null))) { Fail "Manifest url is invalid." }
if ($expectedSha -notmatch '^[0-9a-f]{64}$') { Fail "Manifest sha256 must be a 64-character hex string." }

$cacheDir = Join-Path $TauriDir "target\portable"
New-Item -ItemType Directory -Path $cacheDir -Force | Out-Null
if (-not $OutputPath) {
    $OutputPath = Join-Path $cacheDir "Colab-Dashboard-Portable-$version-x64.exe"
}

# 1) Runtime CAB: download (or use -RuntimeCab) and verify SHA-256 before doing anything else.
$cabPath = if ($RuntimeCab) { $RuntimeCab } else { Join-Path $cacheDir "Microsoft.WebView2.FixedVersionRuntime.$version.x64.cab" }
if (-not (Test-Path -LiteralPath $cabPath)) {
    if ($RuntimeCab) { Fail "Runtime CAB not found: $cabPath" }
    Write-Info "Downloading WebView2 Fixed Version Runtime $version (x64)..."
    try {
        Invoke-WebRequest -Uri $url -OutFile $cabPath -UseBasicParsing
    } catch {
        Fail "Downloading WebView2 runtime failed: $($_.Exception.Message)"
    }
}
$actualSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $cabPath).Hash.ToLowerInvariant()
if ($actualSha -ne $expectedSha) {
    if (-not $RuntimeCab) { Remove-Item -LiteralPath $cabPath -Force -ErrorAction SilentlyContinue }
    Fail "WebView2 runtime SHA-256 mismatch: expected $expectedSha, got $actualSha"
}
Write-Ok "WebView2 runtime verified ($version, sha256 $($actualSha.Substring(0,12))...)"

# 2) Frontend + release binary (always with custom-protocol so the UI is embedded).
$useBun = [bool](Get-Command bun -ErrorAction SilentlyContinue)
$useNpx = [bool](Get-Command npx -ErrorAction SilentlyContinue)
if (-not $SkipFrontendBuild) {
    if (-not $useBun -and -not $useNpx) {
        Fail "Neither bun nor npm/npx was found. Run scripts\setup.ps1 first (or pass -SkipFrontendBuild after building ui/dist)."
    }
    Write-Info "Building frontend (ui/dist)..."
    Push-Location $UiDir
    try {
        if ($useBun) { bun install; bun run build } else { npm install; npm run build }
        if ($LASTEXITCODE -ne 0) { Fail "Frontend build failed." }
    } finally { Pop-Location }
} else {
    Write-Info "Skipping frontend build."
}
if (-not (Test-Path -LiteralPath (Join-Path $UiDir "dist"))) {
    Fail "ui/dist is missing. Run the frontend build first."
}

Write-Info "Compiling release binary with --features custom-protocol..."
Push-Location $TauriDir
try {
    & cargo build --release --features custom-protocol
    if ($LASTEXITCODE -ne 0) { Fail "cargo build --release --features custom-protocol failed." }
} finally { Pop-Location }
$appExe = Join-Path $TauriDir "target\release\colab-dashboard.exe"
if (-not (Test-Path -LiteralPath $appExe)) { Fail "Release binary not found: $appExe" }
$appSize = (Get-Item -LiteralPath $appExe).Length
$appSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $appExe).Hash.ToLowerInvariant()

# 3) Compile the small C# launcher stub with the .NET Framework csc.exe shipped with Windows.
$csc = Join-Path $env:WINDIR "Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path -LiteralPath $csc)) {
    $csc = Join-Path $env:WINDIR "Microsoft.NET\Framework\v4.0.30319\csc.exe"
}
if (-not (Test-Path -LiteralPath $csc)) { Fail "csc.exe (.NET Framework 4) was not found." }
$launcherSource = Join-Path $RootDir "packaging\windows\PortableLauncher.cs"
$launcherExe = Join-Path $cacheDir "portable-launcher.exe"
Write-Info "Compiling portable launcher..."
& $csc /nologo /optimize+ /target:exe "/out:$launcherExe" $launcherSource
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $launcherExe)) { Fail "Compiling PortableLauncher.cs failed." }

# 4) Assemble the single-file portable EXE: launcher + app exe + verified runtime CAB + trailer.
$outDir = Split-Path -Parent $OutputPath
if (-not $outDir) { $outDir = "." }
New-Item -ItemType Directory -Path $outDir -Force | Out-Null
Write-Info "Assembling portable EXE..."
$versionBytes = [Text.Encoding]::UTF8.GetBytes($version)
$appShaBytes = [Text.Encoding]::ASCII.GetBytes($appSha)
$runtimeShaBytes = [Text.Encoding]::ASCII.GetBytes($actualSha)
$magicBytes = [Text.Encoding]::ASCII.GetBytes("COLABPORTABLEV1!")
if ($magicBytes.Length -ne 16) { Fail "Internal error: trailer magic length." }

$outStream = [IO.File]::Open($OutputPath, [IO.FileMode]::Create, [IO.FileAccess]::Write)
try {
    foreach ($part in @($launcherExe, $appExe, $cabPath)) {
        $in = [IO.File]::OpenRead($part)
        try { $in.CopyTo($outStream) } finally { $in.Dispose() }
    }
    $outStream.Write([BitConverter]::GetBytes([int]$versionBytes.Length), 0, 4)
    $outStream.Write($versionBytes, 0, $versionBytes.Length)
    $outStream.Write($appShaBytes, 0, $appShaBytes.Length)
    $outStream.Write($runtimeShaBytes, 0, $runtimeShaBytes.Length)
    $outStream.Write([BitConverter]::GetBytes([long]$appSize), 0, 8)
    $outStream.Write([BitConverter]::GetBytes([long](Get-Item -LiteralPath $cabPath).Length), 0, 8)
    $outStream.Write($magicBytes, 0, $magicBytes.Length)
} finally {
    $outStream.Dispose()
}

$final = Get-Item -LiteralPath $OutputPath
$finalSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $OutputPath).Hash.ToLowerInvariant()
Write-Ok "Portable EXE created: $($final.FullName)"
Write-Host "  size:   $([math]::Round($final.Length / 1MB, 1)) MB"
Write-Host "  sha256: $finalSha"
Write-Host "  Verify extraction/cache with: powershell -ExecutionPolicy Bypass -File scripts\\verify-portable.ps1 -ExePath `"$OutputPath`""
