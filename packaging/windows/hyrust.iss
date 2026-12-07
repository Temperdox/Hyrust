; Hyrust for Windows: Inno Setup script, built by .github/workflows/release.yml
; (iscc /DAppVersion=<version> /DSourceDir=<staged files> hyrust.iss).
; Installs per user (no admin prompt): the tray app, the daemon, the CLI,
; the MCP server and the web app. The tray app starts the daemon, which
; serves the management app and the booru.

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
; the installer's own icon: the app's logo, the one hyrust-desktop.exe carries
SetupIconFile=hyrust.ico
UninstallDisplayIcon={app}\hyrust-desktop.exe
CloseApplications=yes

[Tasks]
Name: "startup"; Description: "Start Hyrust when I sign in to Windows"; GroupDescription: "Start-up:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "{#SourceDir}\hyrust-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrustd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hyrust-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\web\*"; DestDir: "{app}\web"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion isreadme

[Icons]
Name: "{group}\Hyrust"; Filename: "{app}\hyrust-desktop.exe"
Name: "{group}\Uninstall Hyrust"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Hyrust"; Filename: "{app}\hyrust-desktop.exe"; Tasks: desktopicon
Name: "{userstartup}\Hyrust"; Filename: "{app}\hyrust-desktop.exe"; Tasks: startup

[Run]
Filename: "{app}\hyrust-desktop.exe"; Description: "Start Hyrust now"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; stop the tray app (and with it the daemon) before removing files
Filename: "{cmd}"; Parameters: "/C taskkill /IM hyrust-desktop.exe /F"; Flags: runhidden; RunOnceId: "StopHyrust"

; The library and settings in %APPDATA%\Hyrust are left in place.
