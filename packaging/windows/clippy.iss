; Clippy for Windows – the installer (Clippy-Setup.exe).
; Built by .github/workflows/release.yml:  ISCC packaging\windows\clippy.iss
; Installs for the current user only (no admin prompt), into
; %LOCALAPPDATA%\Programs\Clippy, then runs `clippy install` (start at login,
; Start menu entry, hotkeys). Uninstall runs `clippy uninstall` (history kept).

#define AppVersion GetEnv("CLIPPY_VERSION")
#if AppVersion == ""
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F1C2B7E-3C4A-4E8B-9C11-B0C11B0C11B0}
AppName=Clippy
AppVersion={#AppVersion}
AppVerName=Clippy {#AppVersion}
AppPublisher=rohith-rajeev
AppPublisherURL=https://github.com/rohith-rajeev/clippy
AppSupportURL=https://github.com/rohith-rajeev/clippy/issues
DefaultDirName={localappdata}\Programs\Clippy
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
OutputDir=..\..\dist
OutputBaseFilename=Clippy-Setup
SetupIconFile=..\..\assets\clippy.ico
UninstallDisplayIcon={app}\clippy.exe
UninstallDisplayName=Clippy
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763

[Files]
Source: "..\..\target\release\clippy.exe"; DestDir: "{app}"; Flags: ignoreversion

[Run]
Filename: "{app}\clippy.exe"; Parameters: "install"; Flags: runhidden waituntilterminated; StatusMsg: "Setting up Clippy…"
Filename: "{app}\clippy.exe"; Parameters: "open"; Description: "Open Clippy now"; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "{app}\clippy.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "ClippyUninstall"

[UninstallDelete]
Type: files; Name: "{app}\clippy.old.exe"

[Code]
// An update over a running Clippy: stop its background service first so
// clippy.exe can be replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\clippy.exe')) then
  begin
    Exec(ExpandConstant('{app}\clippy.exe'), 'stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(400);
  end;
  Result := '';
end;
