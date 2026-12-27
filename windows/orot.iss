; 오롯(Orot) Windows TSF IME Inno Setup 설치 스크립트
#define AppName "오롯 (Orot)"
#define AppVersion "0.7.1"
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
; DLL 등록(regserver)이 아이콘 경로를 확인하므로 가장 먼저 복사한다
Source: "Orot.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\orot_tsf.dll"; DestDir: "{app}"; Flags: ignoreversion regserver 64bit restartreplace; Check: not IsArm64
; ARM 윈도우: ARM 앱과 x64 앱이 함께 읽는 orot_tsf.dll이 나머지 둘로 넘긴다
Source: "..\target\arm64\orot_arm64.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace; Check: IsArm64
Source: "..\target\arm64\orot_x64.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace; Check: IsArm64
Source: "..\target\arm64\orot_tsf.dll"; DestDir: "{app}"; Flags: ignoreversion regserver 64bit restartreplace; Check: IsArm64
; 32비트 앱(카카오톡, 한글 구버전 등)은 32비트 DLL만 로드할 수 있다
Source: "..\target\i686-pc-windows-msvc\release\orot_tsf.dll"; DestDir: "{app}\x86"; Flags: ignoreversion regserver 32bit restartreplace
; 설치 중에 열린 앱이 데몬을 다시 띄워 파일이 잠길 수 있다
Source: "..\target\release\orot-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion restartreplace; Check: not IsArm64
Source: "..\target\arm64\orot-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion restartreplace; Check: IsArm64
Source: "..\models\model.orot"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\models\packs\*.opack"; DestDir: "{app}\packs"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\오롯 설정"; Filename: "{app}\orot-daemon.exe"; Parameters: "--settings"; IconFilename: "{app}\Orot.ico"

[Registry]
; 모든 사용자 Windows 로그인 시 orot-daemon.exe 자동 시작
Root: HKLM; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "OrotDaemon"; ValueData: """{app}\orot-daemon.exe"" ""{app}\model.orot"""; Flags: uninsdeletevalue

[Run]
; 설치가 끝난 것이 보이게 설정 창을 연다. 앱 안에서 업데이트할 때(/SILENT)도 새 엔진을 띄워야 하므로 skipifsilent를 쓰지 않는다
Filename: "{app}\orot-daemon.exe"; Parameters: "--settings"; Flags: nowait postinstall; Description: "오롯 설정 열기"

[UninstallDelete]
Type: files; Name: "{app}\*.old"
Type: files; Name: "{app}\x86\*.old"

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM orot-daemon.exe"; Flags: runhidden; RunOnceId: "KillOrotDaemon"

[Code]
// 실행 중인 앱이 물고 있는 DLL은 덮어쓸 수 없지만 이름은 바꿀 수 있다. 옆으로 치워야 재부팅 없이 새 DLL이 놓인다.
procedure MoveAside(Path: String);
var
  N: Integer;
begin
  for N := 1 to 99 do begin
    if not FileExists(Path) then exit;
    DeleteFile(Path + '.' + IntToStr(N) + '.old');
    if RenameFile(Path, Path + '.' + IntToStr(N) + '.old') then begin
      if not DeleteFile(Path + '.' + IntToStr(N) + '.old') then
        RestartReplace(Path + '.' + IntToStr(N) + '.old', '');
      exit;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe', '/F /IM orot-daemon.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(200);
  MoveAside(ExpandConstant('{app}\orot_tsf.dll'));
  MoveAside(ExpandConstant('{app}\orot_arm64.dll'));
  MoveAside(ExpandConstant('{app}\orot_x64.dll'));
  MoveAside(ExpandConstant('{app}\x86\orot_tsf.dll'));
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  // 터미널의 입력을 맡는 윈도우 프로세스가 옛 DLL을 물고 있다. 끄면 윈도우가 바로 다시 띄운다.
  if CurStep = ssPostInstall then
    Exec('taskkill.exe', '/F /IM TextInputHost.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;
