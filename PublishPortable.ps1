# Builds a double-clickable folder at dist\Seiri (unpackaged, self-contained .NET + WASDK).
# Copy the whole folder — Seiri.exe alone will not start.
#
# Double-click PublishPortable.bat, or from a terminal:
#   .\PublishPortable.ps1
#   .\PublishPortable.ps1 -Arch ARM64

param(
    [ValidateSet("x64", "ARM64")]
    [string]$Arch = "x64",
    [string]$Output = (Join-Path $PSScriptRoot "dist\Seiri")
)

$ErrorActionPreference = "Stop"
$rid = if ($Arch -eq "ARM64") { "win-arm64" } else { "win-x64" }
$project = Join-Path $PSScriptRoot "Seiri.App\Seiri.App.csproj"
$Output = [System.IO.Path]::GetFullPath($Output)

Write-Host "Publishing Seiri ($rid) -> $Output"

Get-Process Seiri -ErrorAction SilentlyContinue | ForEach-Object {
    $path = $null
    try { $path = $_.Path } catch { }
    if ($path -and $path.StartsWith($Output, [StringComparison]::OrdinalIgnoreCase)) {
        Write-Host "Stopping running portable Seiri (PID $($_.Id))"
        Stop-Process -Id $_.Id -Force
    }
}

dotnet publish $project `
    -c Release `
    -r $rid `
    --self-contained true `
    -p:Platform=$Arch `
    -p:WindowsAppSDKSelfContained=true `
    -p:PublishTrimmed=false `
    -p:PublishReadyToRun=false `
    -o $Output
if ($LASTEXITCODE -ne 0) {
    throw "dotnet publish failed with exit $LASTEXITCODE"
}

$worker = Join-Path $PSScriptRoot "Seiri.TaggerWorker\Seiri.TaggerWorker.csproj"
Write-Host "Publishing Seiri.TaggerWorker ($rid) -> $Output"
dotnet publish $worker `
    -c Release `
    -r $rid `
    --self-contained true `
    -p:Platform=$Arch `
    -p:PublishTrimmed=false `
    -p:PublishReadyToRun=false `
    -o $Output
if ($LASTEXITCODE -ne 0) {
    throw "dotnet publish of Seiri.TaggerWorker failed with exit $LASTEXITCODE"
}

$bridge = Join-Path $PSScriptRoot "Seiri.Bridge\Seiri.Bridge.csproj"
Write-Host "Publishing Seiri.Bridge ($rid) -> $Output"
dotnet publish $bridge `
    -c Release `
    -r $rid `
    --self-contained true `
    -p:Platform=$Arch `
    -p:PublishTrimmed=false `
    -p:PublishReadyToRun=false `
    -o $Output
if ($LASTEXITCODE -ne 0) {
    throw "dotnet publish of Seiri.Bridge failed with exit $LASTEXITCODE"
}

$required = @(
    "Seiri.exe",
    "Seiri.Bridge.exe",
    "Seiri.TaggerWorker.exe",
    "Seiri.pri",
    "App.xbf",
    "MainWindow.xbf",
    "Views\GalleryPage.xbf",
    "Assets\model-catalog.json",
    "Assets\AppIcon.ico",
    "Microsoft.WindowsAppRuntime.Bootstrap.dll"
)
$missing = @($required | Where-Object { -not (Test-Path (Join-Path $Output $_)) })
if ($missing.Count -gt 0) {
    throw "Publish is incomplete (exe would do nothing): $($missing -join ', ')"
}

# Do not ship this machine's library paths.
Remove-Item (Join-Path $Output "libraries.json") -ErrorAction SilentlyContinue
Remove-Item (Join-Path $PSScriptRoot "dist\Seiri.zip") -ErrorAction SilentlyContinue

$settings = Join-Path $Output "settings.json"
if (-not (Test-Path $settings)) {
    Set-Content -Path $settings -Encoding utf8 -Value @'
{
  "theme": "System",
  "maxTags": 128,
  "enabledModelIds": [],
  "executionProvider": "Auto",
  "hardwareAcceleration": true,
  "sidecarFormat": "comma-space",
  "createSidecarIfMissing": true,
  "windowWidth": 1280,
  "windowHeight": 800
}
'@
}

$modelSources = @(
    (Join-Path $Output "models"),
    (Join-Path $PSScriptRoot "Seiri.App\bin\Debug\net10.0-windows10.0.26100.0\win-x64\models"),
    (Join-Path $PSScriptRoot "Seiri.App\bin\x64\Release\net10.0-windows10.0.26100.0\win-x64\models")
)
$destModels = Join-Path $Output "models"
$sourceModels = $modelSources | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($sourceModels -and $sourceModels -ne $destModels) {
    Write-Host "Copying models from $sourceModels"
    New-Item -ItemType Directory -Path $destModels -Force | Out-Null
    Copy-Item (Join-Path $sourceModels "*") $destModels -Recurse -Force
}

$readme = @"
Seiri v1 — portable folder
==========================

Requirements
- 64-bit Windows 10 version 1903 or later, or Windows 11
- No Store install, no extra .NET install, no Windows App SDK install
- Put this folder somewhere writable (Documents, Desktop, a USB drive). Do not put it in Program Files.

How to run
1. Copy the entire "Seiri" folder to the other PC. Not just Seiri.exe — the .pri, .xbf, DLL files, and Seiri.TaggerWorker.exe next to it are required.
2. Double-click Seiri.exe.
3. If SmartScreen appears: More info → Run anyway.
4. Add your photo folders with "Add folders".
5. Settings → Models → Download (or copy a "models" folder next to Seiri.exe if you already downloaded one).

If double-click does nothing
- You copied only Seiri.exe. Copy the whole folder.
- Open logs\crash.log next to Seiri.exe and send that file.

Notes
- Libraries, thumbs, and seiri.db stay inside each watched folder (thumbnail/).
- App settings and ONNX models live next to Seiri.exe (settings.json, models\, logs\).
- Videos can show a Windows poster thumbnail when the OS can decode them; tagging still skips videos.
- Hardware acceleration (GPU composition) is on by default in Settings.

Rebuild this folder
- Double-click PublishPortable.bat in the Seiri source repo.
"@
Set-Content -Path (Join-Path $Output "README.txt") -Value $readme.TrimEnd() -Encoding utf8

Write-Host ""
Write-Host "Portable build ready: $Output"
Write-Host "Copy the whole folder. Double-click Seiri.exe."
