# 앱이 DLL을 쓰는 중에 업데이트해도 재부팅 없이 새 DLL이 놓이는지 본다.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = "Stop"
$app = "$env:ProgramFiles\Orot"
function Install {
  $p = Start-Process $Setup -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -PassThru
  $null = $p.Handle
  if (-not $p.WaitForExit(90000)) { $p.Kill(); throw "setup timed out" }
  if ($p.ExitCode -ne 0) { throw "setup exited with $($p.ExitCode)" }
}
Install
Add-Type -Namespace Win -Name Api -MemberDefinition '[DllImport("kernel32", CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibrary(string p);'
if ([Win.Api]::LoadLibrary("$app\orot_tsf.dll") -eq [IntPtr]::Zero) { throw "cannot load the installed DLL" }
Install
if (-not (Get-ChildItem "$app\orot_tsf.dll.*.old")) { throw "the loaded DLL was not moved aside" }
# 우리가 물고 있는 옛 파일이 아니라 새 파일이면 쓰기로 열린다
[IO.File]::Open("$app\orot_tsf.dll", "Open", "ReadWrite").Close()
if (-not (Test-Path "$app\x86\orot_tsf.dll")) { throw "x86 DLL is missing" }
Write-Host "update while in use OK"
Get-Process orot-daemon -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Process "$app\unins000.exe" -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -Wait
