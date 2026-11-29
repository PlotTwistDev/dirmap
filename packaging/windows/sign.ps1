# Code-signs Windows files for Filescape: the program, its DLLs, the installer and the
# installer's uninstaller. package.ps1 calls it, and so does Inno Setup while it builds the setup.
#
#   sign.ps1 <file> [<file> ...]
#
# What signs is up to the certificate you have, so it's one setting: FILESCAPE_SIGN_COMMAND, a
# command line with {file} where the file's path goes (quoted for you). It runs once per file.
# With it unset nothing is signed and the build carries on, unless FILESCAPE_SIGN_REQUIRED=1
# (set that for releases once signing works, so an unsigned build can't slip out).
#
# Examples (see licensing/SETUP.md, "Code signing", for setting each one up):
#
#   Azure Artifact Signing (formerly Trusted Signing), with signtool and Microsoft's signing
#   client (the dlib) installed and `az login` done, or AZURE_CLIENT_ID/SECRET/TENANT_ID set:
#     signtool sign /v /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256
#       /dlib "C:\tools\signing\bin\x64\Azure.CodeSigning.Dlib.dll" /dmdf "C:\tools\signing\metadata.json" {file}
#
#   A certificate on a USB token or in the Windows certificate store:
#     signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /sha1 <thumbprint> {file}
#
#   SSL.com eSigner (cloud, no token):
#     CodeSignTool.bat sign -username=... -password=... -totp_secret=... -override=true -input_file_path={file}

param([Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)][string[]]$Files)
$ErrorActionPreference = "Stop"

$command = $env:FILESCAPE_SIGN_COMMAND
if (-not $command) {
    if ($env:FILESCAPE_SIGN_REQUIRED -eq "1") {
        throw "FILESCAPE_SIGN_REQUIRED is set but FILESCAPE_SIGN_COMMAND isn't: nothing to sign with"
    }
    Write-Host "Not signing (FILESCAPE_SIGN_COMMAND isn't set): $($Files -join ', ')"
    exit 0
}

foreach ($file in $Files) {
    # Inno Setup passes the path already quoted.
    $path = $file.Trim('"')
    if (-not (Test-Path -LiteralPath $path)) { throw "no such file to sign: $path" }
    $line = $command.Replace("{file}", "`"$path`"")
    Write-Host "Signing $path"
    # Through cmd, so the command line is used exactly as written in the setting.
    & cmd.exe /d /s /c "`"$line`""
    if ($LASTEXITCODE -ne 0) { throw "signing $path failed (exit code $LASTEXITCODE)" }
    $sig = Get-AuthenticodeSignature -LiteralPath $path
    if ($sig.Status -eq "NotSigned") { throw "the signing command ran but $path has no signature" }
    Write-Host "  $($sig.Status): $($sig.SignerCertificate.Subject)"
}
