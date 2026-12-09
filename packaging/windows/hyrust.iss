; Hyrust for Windows: Inno Setup script, built by .github/workflows/release.yml
; (iscc /DAppVersion=<version> /DSourceDir=<staged files> hyrust.iss).
; Installs per user (no admin prompt): the app, the daemon, the CLI, the
; MCP server and the web app. The app (hyrust-app.exe, which replaced
; hyrust-app.exe) hosts the daemon from its Server page, which serves
; the management app and the booru, and connects to anybody's.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\windows"
#endif

[Setup]
AppId={{5E1B7C2A-7D0F-4E4B-9C61-2B8F3A9D7E41}
AppName=Hyrust
AppVersion={#AppVersion}
AppPublisher=Hyrust
AppPublisherURL=https://github.com/Temperdox/Hyrust
DefaultDirName={localappdata}\Programs\Hyrust
DefaultGroupName=Hyrust
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputBaseFilename=hyrust-{#AppVersion}-windows-x64-setup
OutputDir=..\..\dist
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; the installer's own icon: the app's logo, the one hyrust-app.exe carries
SetupIconFile=hyrust.ico
UninstallDisplayIcon={app}\hyrust-app.exe
CloseApplications=yes

[Tasks]
Name: "startup"; Description: "Start Hyrust when I sign in to Windows"; GroupDescription: "Start-up:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[InstallDelete]
; an update from the tray app: its program and the shortcuts that started
; it go (they are made again below, for the new app, when chosen). The
; app reads its settings from the same folder and carries them over.
Type: files; Name: "{app}\hyrust-desktop.exe"
Type: files; Name: "{userstartup}\Hyrust.lnk"
Type: files; Name: "{userdesktop}\Hyrust.lnk"

[Files]
Source: "{#SourceDir}\hyrust-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrustd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrust-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\web\*"; DestDir: "{app}\web"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion isreadme

[Icons]
Name: "{group}\Hyrust"; Filename: "{app}\hyrust-app.exe"
Name: "{group}\Uninstall Hyrust"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Hyrust"; Filename: "{app}\hyrust-app.exe"; Tasks: desktopicon
; at sign-in: straight to the tray when the server starts with the app
Name: "{userstartup}\Hyrust"; Filename: "{app}\hyrust-app.exe"; Parameters: "--tray"; Tasks: startup

[Run]
Filename: "{app}\hyrust-app.exe"; Description: "Start Hyrust now"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; stop the app and the server it hosts before removing files: only the
; copies in this folder (a hyrustd run from elsewhere is left alone)
Filename: "powershell.exe"; Parameters: "-NoProfile -Command ""Get-Process hyrust-app,hyrustd -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -like '{app}\*' }} | Stop-Process -Force"""; Flags: runhidden; RunOnceId: "StopHyrust"

; The library and settings in %APPDATA%\Hyrust are left in place.
