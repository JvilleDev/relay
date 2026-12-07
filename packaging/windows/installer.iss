; Per-user Windows installer (Inno Setup 6.6+), built by the release workflow
; with /DVersion=X.Y.Z. Relay updates itself by running it with /VERYSILENT.

[Setup]
AppId=Relay
AppName=Relay
AppVersion={#Version}
AppVerName=Relay {#Version}
AppPublisher=JvilleDev
DefaultDirName={localappdata}\Programs\Relay
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern dark
WizardImageFile=wizard.png
WizardSmallImageFile=wizard-small.png
SetupIconFile=..\..\apps\desktop\assets\relay.ico
UninstallDisplayIcon={app}\relay-desktop.exe
DisableWelcomePage=no
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
CloseApplications=no
; Each run leaves "Setup Log <date>.txt" in %TEMP%.
SetupLogging=yes
OutputDir=..\..\dist
OutputBaseFilename=Relay-Setup-x64
Compression=lzma2
SolidCompression=yes

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "..\..\target\release\relay-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\relay.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Relay"; Filename: "{app}\relay-desktop.exe"
; An update must not bring back a shortcut the user deleted.
Name: "{userdesktop}\Relay"; Filename: "{app}\relay-desktop.exe"; Tasks: desktopicon; Check: not WizardSilent

; Leftovers of the installer used up to 0.2.1.
[InstallDelete]
Type: files; Name: "{app}\uninstall.exe"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\Relay"; ValueType: none; Flags: deletekey

[Run]
Filename: "{app}\relay-desktop.exe"; Description: "{cm:LaunchProgram,Relay}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\relay-desktop.exe"; Flags: nowait; Check: WizardSilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM relay-desktop.exe"; Flags: runhidden; RunOnceId: "StopRelay"

[Code]
// Relay up to 0.2.1 updates by running the setup with "/S /D=<folder>".
// Start over with the equivalent silent switches.
function InitializeSetup(): Boolean;
var
  I, Position, Code: Integer;
  Tail, Folder: String;
begin
  Result := True;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/S') = 0 then
      Result := False;
  if Result then
    exit;
  Tail := GetCmdTail;
  Position := Pos('/D=', Tail);
  Folder := ExpandConstant('{localappdata}\Programs\Relay');
  if Position > 0 then
    Folder := Trim(Copy(Tail, Position + 3, Length(Tail)));
  StringChangeEx(Folder, '"', '', True);
  Log('Old-style update. Command line: ' + Tail);
  if not Exec(ExpandConstant('{srcexe}'), '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="' + Folder + '"',
    '', SW_SHOW, ewNoWait, Code) then
    Log('Could not start over: ' + SysErrorMessage(Code));
end;

// Relay lives in the tray. An update gives it time to quit by itself; after
// that, or on a manual install, it is stopped.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  I, Code: Integer;
  Exe: String;
begin
  Result := '';
  Exe := ExpandConstant('{app}\relay-desktop.exe');
  if WizardSilent then
    for I := 1 to 20 do
    begin
      if not FileExists(Exe) or DeleteFile(Exe) then
        exit;
      Sleep(500);
    end;
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM relay-desktop.exe', '', SW_HIDE,
    ewWaitUntilTerminated, Code);
  Sleep(500);
end;
