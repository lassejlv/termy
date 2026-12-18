; Inno Setup script for Termy (untested skeleton; scripts/package-windows.ps1 compiles it when
; Inno Setup 6's iscc.exe is on PATH). Per-user install without UAC by default; the AppId is
; the previous Termy's, so this upgrades an existing install in place.
;
;   iscc /DMyAppVersion=0.1.0 /DMySource=C:\path\to\stage packaging\windows\termy.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef MyArch
  #define MyArch "x64"
#endif
; The staged files: termy.exe, LICENSE, README.md and the third-party licenses.
#ifndef MySource
  #define MySource "..\..\target\package\stage-windows"
#endif
#ifndef MyOutputDir
  #define MyOutputDir "..\..\target\package"
#endif

#if MyArch == "x64"
  #define MyArchAllowed "x64compatible"
#elif MyArch == "arm64"
  #define MyArchAllowed "arm64"
#else
  #error Unsupported MyArch value. Use x64 or arm64.
#endif

[Setup]
AppId={{7D3DD34B-5F8F-4D7B-BBC9-0F54B4C89142}
AppName=Termy
AppVersion={#MyAppVersion}
AppPublisher=Termy
AppPublisherURL=https://github.com/lassejlv/termy
AppSupportURL=https://github.com/lassejlv/termy/issues
AppUpdatesURL=https://github.com/lassejlv/termy/releases
DefaultDirName={autopf}\Termy
DefaultGroupName=Termy
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
OutputDir={#MyOutputDir}
OutputBaseFilename=Termy-{#MyAppVersion}-windows-{#MyArch}-setup
SetupIconFile=termy.ico
UninstallDisplayIcon={app}\termy.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed={#MyArchAllowed}
ArchitecturesInstallIn64BitMode={#MyArchAllowed}
CloseApplications=yes
LicenseFile={#MySource}\LICENSE

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MySource}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\Termy"; Filename: "{app}\termy.exe"
Name: "{autodesktop}\Termy"; Filename: "{app}\termy.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\termy.exe"; Description: "{cm:LaunchProgram,Termy}"; Flags: nowait postinstall skipifsilent
