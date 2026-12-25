; Inno Setup script for FSC-rs.
; Built in CI with: ISCC.exe installer\fsc-rs.iss /DAppVersion=2026.1225.181601 /DWinVersion=2026.1225.1816.0
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
; PE version resource needs 4 numeric fields <= 65535 (timestamp version shortened to yyyy.MMdd.HHmm.0).
#ifndef WinVersion
  #define WinVersion "0.0.0.0"
#endif

#define AppName "FSC-rs"
#define AppPublisher "ID-VerNe"
#define AppExeName "fsc-rs.exe"
#define ProjectUrl "https://github.com/ID-VerNe/fsc-rs"

[Setup]
AppId={{3C1E8D4A-7B25-4F6C-9D18-52A0E7F14B63}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#ProjectUrl}
AppSupportURL={#ProjectUrl}/issues
AppUpdatesURL={#ProjectUrl}/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=fsc-rs-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
CloseApplications=force
RestartApplications=yes
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExeName}
VersionInfoVersion={#WinVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} installer

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall