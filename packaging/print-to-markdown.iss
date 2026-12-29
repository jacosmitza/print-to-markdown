; Author: Jaco Smit & Google Gemini
; Date: 2026-12-29
; Purpose: EDR-friendly Inno Setup installer (no self-extracting --onefile packer, no UPX).
;          Sign both target\release\print-to-markdown.exe and the generated installer EXE
;          with an RSA (<= 4096-bit) SHA-256 Authenticode cert and RFC 3161 timestamp
;          via http://timestamp.digicert.com (avoid https:// trap on Win 11 24H2 SDK 10.0.26100.0).

#define MyAppName "Print to Markdown"
#define MyAppVersion "0.3.1"
#define MyAppPublisher "Jaco Smit"
#define MyAppExeName "print-to-markdown.exe"

[Setup]
AppId={{7B2E8A91-6C4D-4F31-9A20-58D3C12E4B10}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
OutputDir=Output
OutputBaseFilename=PrintToMarkdown-Setup-{#MyAppVersion}
Compression=lzma2
SolidCompression=no
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
UninstallDisplayIcon={app}\{#MyAppExeName}
SetupIconFile=..\assets\icon.ico
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription=Print to Markdown
CloseApplications=force
CloseApplicationsFilter=print-to-markdown.exe
RestartApplications=no

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\scripts\Install-PrintToMarkdown.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "..\scripts\Uninstall-PrintToMarkdown.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "..\assets\icon.svg"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "tray"
Name: "{autostartup}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "tray"; Tasks: autostart

[Tasks]
Name: "autostart"; Description: "Start {#MyAppName} sleeping in the notification tray on sign-in"; GroupDescription: "Startup:"

[Run]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\Install-PrintToMarkdown.ps1"""; StatusMsg: "Registering Print to Markdown virtual printer queue..."; Flags: runhidden waituntilterminated
Filename: "https://github.com/levz0r/markdown-printer"; Description: "Open Level 2 Chromium extension page (markdown-printer)"; Flags: shellexec runasoriginaluser postinstall skipifsilent unchecked
Filename: "https://github.com/obsidianmd/obsidian-clipper"; Description: "Open Level 2 Chromium extension page (obsidian-clipper)"; Flags: shellexec runasoriginaluser postinstall skipifsilent unchecked
Filename: "{app}\{#MyAppExeName}"; Parameters: "tray"; Description: "Launch {#MyAppName} tray dock"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\Uninstall-PrintToMarkdown.ps1"""; Flags: runhidden waituntilterminated; RunOnceId: "RemovePrinterQueue"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  // Background tray apps have no visible window when sleeping, so ensure any
  // running instance is terminated cleanly before overwriting files.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM {#MyAppExeName} /F /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

function InitializeUninstall(): Boolean;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM {#MyAppExeName} /F /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := True;
end;
