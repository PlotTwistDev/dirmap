; Filescape's Windows installer (Inno Setup 6). Built by packaging/windows/package.ps1, which
; passes the folder to install (SourceDir), the version (AppVersion) and, when signing is set up,
; SIGN plus the signing command; don't run it by hand unless you pass the same.
;
; It installs for the current user only, so there's no administrator prompt: the program goes to
; %LOCALAPPDATA%\Programs\Filescape, with a Start menu shortcut and an entry in Settings > Apps >
; Installed apps to uninstall it. An administrator can still install it for everyone with
; `Filescape-windows-setup.exe /ALLUSERS` (it then goes to Program Files), and `/VERYSILENT`
; installs without any windows.
;
; Settings and licence live in %APPDATA%\Filescape and caches in %LOCALAPPDATA%\Filescape, not in
; the program's folder, so upgrading or uninstalling leaves them alone.

#ifndef SourceDir
  #error Pass /DSourceDir=<folder with Filescape.exe and its DLLs>
#endif
#ifndef AppVersion
  #error Pass /DAppVersion=<version from Cargo.toml>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
; Never change AppId: Windows uses it to know a new version replaces the installed one.
AppId={{A4708CFD-4EC7-4288-A894-7615780A2D4A}
AppName=Filescape
AppVersion={#AppVersion}
AppVerName=Filescape {#AppVersion}
AppPublisher=Filescape
AppPublisherURL=https://filescape.app
AppSupportURL=https://filescape.app/contact
AppUpdatesURL=https://filescape.app/#download
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Filescape
VersionInfoDescription=Filescape installer

; Per user unless an administrator asks for /ALLUSERS. {autopf} is
; %LOCALAPPDATA%\Programs for one user and Program Files for everyone.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
DefaultDirName={autopf}\Filescape
DisableDirPage=auto
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

; 64-bit Windows 10 and 11 (the program and its AI engine are x64 builds).
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0

WizardStyle=modern
SetupIconFile=..\filescape.ico
UninstallDisplayIcon={app}\Filescape.exe
UninstallDisplayName=Filescape

; Upgrading over a running copy: ask Windows to close it first, and don't restart it behind
; the person's back (the last page offers to start the new version).
CloseApplications=yes
RestartApplications=no

Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
OutputDir={#OutputDir}
OutputBaseFilename=Filescape-windows-setup

#ifdef SIGN
; The signing command comes from package.ps1 (/Sfilescape=...), which calls sign.ps1. This
; signs the uninstaller inside the setup as well as the setup itself.
SignTool=filescape
SignedUninstaller=yes
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; The AI engine's libraries are replaced as a set: clear the old ones so a library a newer
; version no longer ships can't be loaded by mistake.
Type: files; Name: "{app}\ggml*.dll"
Type: files; Name: "{app}\llama*.dll"
Type: files; Name: "{app}\mtmd*.dll"

[Files]
Source: "{#SourceDir}\Filescape.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\*.dll"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Filescape"; Filename: "{app}\Filescape.exe"
Name: "{autodesktop}\Filescape"; Filename: "{app}\Filescape.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Filescape.exe"; Description: "{cm:LaunchProgram,Filescape}"; Flags: nowait postinstall skipifsilent
