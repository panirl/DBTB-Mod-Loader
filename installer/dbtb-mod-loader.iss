; Inno Setup script for DBTB Mod Loader.
; Built by .github/workflows/release.yml or scripts/build-release.ps1 with
;   ISCC /DMyAppVersion=1.2.3 installer\dbtb-mod-loader.iss

#ifndef MyAppVersion
#define MyAppVersion "1.8.1"
#endif

#define MyAppName "DBTB Mod Loader"
#define MyAppExe "dbtb-mod-loader.exe"

[Setup]
AppId={{7C1B43D2-4B9E-4F2A-9C55-1E8AD6B24D13}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=panirl
AppPublisherURL=https://github.com/panirl/DBTB-Mod-Loader
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExe}
OutputBaseFilename=DBTB-Mod-Loader-Setup-{#MyAppVersion}
OutputDir=..\dist
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"

[Files]
Source: "..\target\release\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExe}"; Description: "Launch {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; leave the game folder and downloads alone; only remove what we installed
Type: files; Name: "{app}\dbtb-mod-loader.settings.json"
