; Inno Setup script for DBTB Mod Loader.
; Built by .github/workflows/release.yml or scripts/build-release.ps1 with
;   ISCC /DMyAppVersion=1.2.3 installer\dbtb-mod-loader.iss

#ifndef MyAppVersion
#define MyAppVersion "1.8.4"
#endif

#define MyAppName "DBTB Mod Loader"
#define MyAppExe "dbtb-mod-loader.exe"

[Setup]
AppId={{7C1B43D2-4B9E-4F2A-9C55-1E8AD6B24D13}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=panirl
AppPublisherURL=https://github.com/panirl/DBTB-Mod-Loader
; install next to the user's own files (no admin needed, no Program Files
; locks) — the same fixed location the IExpress installer uses
DefaultDirName={localappdata}\{#MyAppName}
DefaultGroupName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExe}
OutputBaseFilename=DBTB-Mod-Loader-Setup-{#MyAppVersion}
OutputDir=..\dist
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
WizardStyle=modern
; a running app locks its own exe — force-close it before replacing so an
; update can never fail with "file in use" (updates from old versions)
CloseApplications=force
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"

[Files]
Source: "..\target\release\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Tasks: desktopicon

[Run]
; always start the new version after an install or update — silent installs
; included, so an in-app update lands as "app closes, new version opens"
Filename: "{app}\{#MyAppExe}"; Flags: nowait runasoriginaluser postinstall

[UninstallDelete]
; leave the game folder and downloads alone; only remove what we installed
Type: files; Name: "{app}\dbtb-mod-loader.settings.json"
