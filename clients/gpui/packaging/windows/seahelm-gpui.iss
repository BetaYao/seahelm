; Inno Setup script for the GPUI client on Windows: one setup.exe that puts
; seahelm-gpui.exe and the daemons it starts (seahelmd, seahelm-core,
; seahelm-gateway, seahelm, seahelm-hook) in one folder, where the client
; looks for them beside itself.
;
; Per user, no administrator rights: %LOCALAPPDATA%\Programs\Seahelm GPUI.
;
;   iscc /DSourceDir=<folder with the .exe files> /DAppVersion=2.0.81 ^
;        /DOutputDir=<dist> /DOutputBaseName=seahelm-gpui-windows-x86_64-setup ^
;        /DArchitectures=x64compatible seahelm-gpui.iss
; ARM64 builds pass /DArchitectures=arm64.

#ifndef SourceDir
  #error SourceDir is required
#endif
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputBaseName
  #define OutputBaseName "seahelm-gpui-setup"
#endif
#ifndef Architectures
  #define Architectures "x64compatible"
#endif

[Setup]
; Fixed for every version, so a new setup upgrades the installed copy.
AppId={{6B0E7C1A-3F4D-4E2B-9C51-5A2D8E7F4B10}
AppName=Seahelm GPUI
AppVersion={#AppVersion}
AppPublisher=Seahelm
AppPublisherURL=https://seahelm.dev
AppSupportURL=https://github.com/BetaYao/seahelm/issues
DefaultDirName={localappdata}\Programs\Seahelm GPUI
DefaultGroupName=Seahelm GPUI
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed={#Architectures}
ArchitecturesInstallIn64BitMode={#Architectures}
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
SetupIconFile=seahelm.ico
UninstallDisplayIcon={app}\seahelm.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Upgrading over a running copy: let Restart Manager close it, do not reopen.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\seahelm-gpui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\seahelmd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\seahelm-core.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\seahelm-gateway.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\seahelm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\seahelm-hook.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "seahelm.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Seahelm GPUI"; Filename: "{app}\seahelm-gpui.exe"; IconFilename: "{app}\seahelm.ico"
Name: "{group}\{cm:UninstallProgram,Seahelm GPUI}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Seahelm GPUI"; Filename: "{app}\seahelm-gpui.exe"; IconFilename: "{app}\seahelm.ico"; Tasks: desktopicon

[Registry]
; Register per-user seahelm:// URL handler and toast AppUserModelId so clicking
; a Windows notification focuses the running window and jumps to the pane.
Root: HKCU; Subkey: "Software\Classes\seahelm"; ValueType: string; ValueName: ""; ValueData: "URL:Seahelm Protocol"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\seahelm"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\seahelm\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\seahelm-gpui.exe"",0"
Root: HKCU; Subkey: "Software\Classes\seahelm\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\seahelm-gpui.exe"" --open-url ""%1"""
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Seahelm.GPUI"; ValueType: string; ValueName: "DisplayName"; ValueData: "Seahelm"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Seahelm.GPUI"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\seahelm.ico"

[Run]
Filename: "{app}\seahelm-gpui.exe"; Description: "{cm:LaunchProgram,Seahelm GPUI}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; The services keep running after the window closes; a running .exe cannot be
; removed. Stopping seahelmd ends its terminal sessions, which is what
; uninstalling means.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM seahelm-gateway.exe"; Flags: runhidden; RunOnceId: "StopGateway"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM seahelm-core.exe"; Flags: runhidden; RunOnceId: "StopCore"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM seahelmd.exe"; Flags: runhidden; RunOnceId: "StopDaemon"

[Code]
// Upgrading: seahelm-core and seahelm-gateway are background services the
// client restarts on its next launch, so stop them rather than fail on their
// files being in use. For seahelmd.exe, rename the running executable aside
// (legal on NTFS while running) so active terminal sessions survive silent
// in-app updates while the new seahelmd.exe lands cleanly.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  DaemonPath, OldDaemonPath: String;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM seahelm-gateway.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM seahelm-core.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  DaemonPath := ExpandConstant('{app}\seahelmd.exe');
  OldDaemonPath := ExpandConstant('{app}\seahelmd.exe.old');
  if FileExists(OldDaemonPath) then
    DeleteFile(OldDaemonPath);
  if FileExists(DaemonPath) then
    RenameFile(DaemonPath, OldDaemonPath);
  Result := '';
end;
