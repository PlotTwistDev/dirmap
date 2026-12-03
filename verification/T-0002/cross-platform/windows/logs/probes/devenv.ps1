# T-0002 Windows verification: build environment (VS 18 Community dev shell, x64, Ninja)
$vs = "C:\Program Files\Microsoft Visual Studio\18\Community"
& "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation | Out-Null
$env:CMAKE_GENERATOR = "Ninja"
$env:CARGO_TARGET_DIR = "C:\Users\rsean\filescape-t0002-target"
