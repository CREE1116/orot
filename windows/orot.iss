; 오롯(Orot) Windows TSF IME Inno Setup 설치 스크립트
#define AppName "오롯 (Orot)"
#define AppVersion "0.6.3"
#define AppPublisher "Orot"
#define AppURL "https://cree1116.github.io/orot/"

[Setup]
AppId={{6F8B3C12-9E4A-4B1D-8A2E-7C5F1D3E9A01}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
DefaultDirName={autopf}\Orot
DefaultGroupName=Orot
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
OutputDir=..\target\installer
OutputBaseFilename=OrotIM-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=Orot.ico
UninstallDisplayIcon={app}\Orot.ico
; TSF DLL은 explorer.exe에도 로드되므로 절대 자동 종료(CloseApplications)를 켜면 안 된다!
CloseApplications=no
RestartApplications=no

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\target\release\orot_tsf.dll"; DestDir: "{app}"; Flags: ignoreversion regserver 64bit restartreplace
Source: "..\target\release\orot-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\models\model.orot"; DestDir: "{app}"; Flags: ignoreversion
Source: "Orot.ico"; DestDir: "{app}"; Flags: ignoreversion

[Registry]
; 모든 사용자 Windows 로그인 시 orot-daemon.exe 자동 시작
Root: HKLM; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "OrotDaemon"; ValueData: """{app}\orot-daemon.exe"" ""{app}\model.orot"""; Flags: uninsdeletevalue

[Run]
; 설치 직후 데몬 백그라운드 실행
Filename: "{app}\orot-daemon.exe"; Parameters: """{app}\model.orot"""; Flags: nowait runhidden postinstall skipifsilent; Description: "오롯 백그라운드 엔진 시작"

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM orot-daemon.exe"; Flags: runhidden; RunOnceId: "KillOrotDaemon"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe', '/F /IM orot-daemon.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(200);
  Result := '';
end;
