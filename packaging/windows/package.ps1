# Makes Filescape's two Windows downloads from a release build:
#
#   Filescape-windows-setup.exe  the installer (per user, no administrator prompt; the main download)
#   Filescape-windows.zip        the portable copy: unzip and run
#
#   packaging/windows/package.ps1 [-Exe target/release/filescape.exe] [-EngineDir target/release] [-OutDir dist]
#
# Run it from anywhere after `cargo build --release`. It needs Inno Setup 6
# (`winget install JRSoftware.InnoSetup`). When FILESCAPE_SIGN_COMMAND is set, the program, its
# DLLs, the installer and its uninstaller are code-signed (see sign.ps1). CI runs this too.

param(
    [string]$Exe = "",
    [string]$EngineDir = "",
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path "$PSScriptRoot/../..").Path
if (-not $Exe) { $Exe = "$repo/target/release/filescape.exe" }
if (-not $EngineDir) { $EngineDir = Split-Path -Parent $Exe }
if (-not $OutDir) { $OutDir = "$repo/dist" }
$sign = "$PSScriptRoot/sign.ps1"

$version = (Select-String -Path "$repo/Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "Filescape $version"

# The folder both downloads are made from: the program and the AI engine beside it (llama.cpp,
# its picture part mtmd, a processor build for each kind of processor, and Vulkan), which
# Filescape loads when it starts.
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$stage = Join-Path $OutDir "Filescape"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item $Exe "$stage/Filescape.exe"
Copy-Item "$EngineDir/*.dll" $stage
foreach ($need in "ggml-vulkan.dll", "mtmd.dll", "llama.dll", "ggml-base.dll") {
    if (-not (Test-Path "$stage/$need")) { throw "missing $need from the AI engine (looked in $EngineDir)" }
}
Get-ChildItem $stage | Format-Table Name, Length

# Sign what's inside first, so both the zip and the installer carry signed files.
& $sign (Get-ChildItem $stage -File | ForEach-Object FullName)

$zip = Join-Path $OutDir "Filescape-windows.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path $stage -DestinationPath $zip

# The installer.
$iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $iscc = @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) { throw "Inno Setup 6 isn't installed: winget install JRSoftware.InnoSetup" }

$isccArgs = @("/DSourceDir=$stage", "/DAppVersion=$version", "/DOutputDir=$OutDir")
if ($env:FILESCAPE_SIGN_COMMAND) {
    # Inno Setup replaces $f with the quoted path of each file it signs.
    # (Quoted only when needed: Windows PowerShell 5.1 garbles quotes inside an argument.)
    $signPath = if ($sign -match ' ') { "`"$sign`"" } else { $sign }
    $isccArgs += "/DSIGN", "/Sfilescape=powershell.exe -NoProfile -ExecutionPolicy Bypass -File $signPath `$f"
}
& $iscc @isccArgs "$PSScriptRoot/filescape.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed (exit code $LASTEXITCODE)" }
$setup = Join-Path $OutDir "Filescape-windows-setup.exe"
if (-not $env:FILESCAPE_SIGN_COMMAND) { & $sign $setup }  # only reports that it's unsigned

Remove-Item -Recurse -Force $stage
Get-ChildItem $zip, $setup | Format-Table Name, Length
