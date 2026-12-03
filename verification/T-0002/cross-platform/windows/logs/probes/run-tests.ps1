# T-0002 Windows: run a copied test binary with scratch-only user folders, single-threaded.
# Usage: run-tests.ps1 -Exe <copied exe> -Repo <worktree> -Log <log> [-Extra <args...>]
param([string]$Exe, [string]$Repo, [string]$Log, [string[]]$Extra = @())
$scratch = $env:T0002_SCRATCH
if (-not $scratch -or $scratch -notmatch 'filescape-scratch') { throw "T0002_SCRATCH must be set to the scratch folder" }
$run = Join-Path $scratch ("run-" + [IO.Path]::GetFileNameWithoutExtension($Log))
foreach ($s in 'tmp','home','appdata','localappdata') { New-Item -ItemType Directory -Force (Join-Path $run $s) | Out-Null }
$env:TEMP = Join-Path $run 'tmp'; $env:TMP = $env:TEMP
$env:USERPROFILE = Join-Path $run 'home'; $env:HOME = $env:USERPROFILE
$env:APPDATA = Join-Path $run 'appdata'; $env:LOCALAPPDATA = Join-Path $run 'localappdata'
$commit = git -C $Repo rev-parse HEAD
$dirty = (git -C $Repo status --porcelain | Measure-Object).Count
$hash = (Get-FileHash $Exe -Algorithm SHA256).Hash.ToLower()
"# commit $commit dirty=$dirty exe_sha256=$hash exe=$Exe args=$($Extra -join ' ') TEMP=$env:TEMP started=$((Get-Date).ToUniversalTime().ToString('o'))" | Out-File -Encoding utf8 $Log
& $Exe --test-threads=1 @Extra 2>&1 | ForEach-Object { "$_" } | Out-File -Encoding utf8 -Append $Log
$code = $LASTEXITCODE
"# exit $code finished=$((Get-Date).ToUniversalTime().ToString('o'))" | Out-File -Encoding utf8 -Append $Log
exit $code
