# Installs Filescape-windows-setup.exe silently for the current user, checks the program, Start
# menu shortcut and uninstall entry are there, then uninstalls it and checks they're gone. CI runs
# it after package.ps1; you can run it on a spare Windows account too.
#
#   packaging/windows/test-install.ps1 [-Setup dist/Filescape-windows-setup.exe]

param([string]$Setup = "$PSScriptRoot/../../dist/Filescape-windows-setup.exe")
$ErrorActionPreference = "Stop"

$dir = Join-Path $env:LOCALAPPDATA "Programs\Filescape"
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Filescape.lnk"
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{A4708CFD-4EC7-4288-A894-7615780A2D4A}_is1"

function Wait-Until([scriptblock]$check, [string]$what) {
    for ($i = 0; $i -lt 60; $i++) { if (& $check) { return }; Start-Sleep -Milliseconds 500 }
    throw "timed out waiting for: $what"
}

Write-Host "Installing $Setup"
$p = Start-Process -FilePath (Resolve-Path $Setup) -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/LOG=$env:TEMP\filescape-setup.log" -Wait -PassThru
if ($p.ExitCode -ne 0) { Get-Content "$env:TEMP\filescape-setup.log" -Tail 40; throw "setup exited with $($p.ExitCode)" }

foreach ($f in "Filescape.exe", "ggml-vulkan.dll", "mtmd.dll", "llama.dll") {
    if (-not (Test-Path (Join-Path $dir $f))) { throw "$f wasn't installed in $dir" }
}
if (-not (Test-Path $shortcut)) { throw "no Start menu shortcut at $shortcut" }
$entry = Get-ItemProperty $uninstallKey
Write-Host "Installed $($entry.DisplayName) $($entry.DisplayVersion) in $($entry.InstallLocation)"
if (-not (Test-Path (Join-Path $dir "unins000.exe"))) { throw "no uninstaller" }

Write-Host "Uninstalling"
# The uninstaller copies itself elsewhere and returns at once, so wait for its results instead.
Start-Process -FilePath (Join-Path $dir "unins000.exe") -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait
Wait-Until { -not (Test-Path (Join-Path $dir "Filescape.exe")) } "the program to be removed"
Wait-Until { -not (Test-Path $uninstallKey) } "the uninstall entry to be removed"
if (Test-Path $shortcut) { throw "Start menu shortcut left behind" }
Write-Host "Install and uninstall OK"
