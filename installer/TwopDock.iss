#ifndef MyAppVersion
  #define MyAppVersion "0.1.7"
#endif

[Setup]
AppId={{8E9A7F2C-5B4D-4E1A-9C3F-2D7A6B1E8C40}}
AppName=TwopDock
AppVersion={#MyAppVersion}
AppVerName=TwopDock {#MyAppVersion}
AppPublisher=TwopDock
AppPublisherURL=https://github.com/ruirui314/TwopDock
AppSupportURL=https://github.com/ruirui314/TwopDock/issues
AppUpdatesURL=https://github.com/ruirui314/TwopDock/releases
DefaultDirName={autopf}\TwopDock
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=TwopDock-Setup-x64
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\TwopDock.exe
UninstallDisplayName=TwopDock
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ShowLanguageDialog=auto
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Default.isl,ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
chinesesimplified.AdditionalIcons=附加快捷方式：
english.AdditionalIcons=Additional shortcuts:
chinesesimplified.CreateDesktopIcon=创建桌面快捷方式
english.CreateDesktopIcon=Create a desktop shortcut
chinesesimplified.AutoStart=开机自动启动 TwopDock
english.AutoStart=Launch TwopDock automatically at Windows startup
chinesesimplified.LaunchAfterInstall=安装完成后立即启动 TwopDock
english.LaunchAfterInstall=Launch TwopDock after installation

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "autostart"; Description: "{cm:AutoStart}"; Flags: checkedonce

[Files]
Source: "..\target\release\TwopDock.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\TwopDock"; Filename: "{app}\TwopDock.exe"; WorkingDir: "{app}"; Comment: "TwopDock"
Name: "{autodesktop}\TwopDock"; Filename: "{app}\TwopDock.exe"; WorkingDir: "{app}"; Comment: "TwopDock"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TwopDock"; ValueData: """{app}\TwopDock.exe"""; Flags: uninsdeletevalue; Tasks: autostart
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "TwopDock"; Flags: dontcreatekey uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "BatteryDock"; Flags: deletevalue

[Run]
Filename: "{app}\TwopDock.exe"; Description: "{cm:LaunchAfterInstall}"; Flags: nowait postinstall skipifsilent

[Code]
const
  WM_CLOSE = $0010;

procedure CloseRunningApp();
var
  Hwnd: HWND;
  Retries: Integer;
  ResultCode: Integer;
begin
  Hwnd := FindWindowByClassName('TwopDockMsgHost');
  if Hwnd <> 0 then
    PostMessage(Hwnd, WM_CLOSE, 0, 0);

  Hwnd := FindWindowByClassName('BatteryDockMsgHost');
  if Hwnd <> 0 then
    PostMessage(Hwnd, WM_CLOSE, 0, 0);

  for Retries := 1 to 15 do
  begin
    if (FindWindowByClassName('TwopDockMsgHost') = 0) and (FindWindowByClassName('BatteryDockMsgHost') = 0) then
      Break;
    Sleep(100);
  end;

  Exec('taskkill.exe', '/F /IM TwopDock.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM battery_dock.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseRunningApp();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  CloseRunningApp();
  Result := True;
end;
