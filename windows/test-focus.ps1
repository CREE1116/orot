# 메뉴와 설정 창이 포커스를 제때 놓는지 실제 마우스와 키로 본다 (CI용).
param([string]$Daemon, [string]$Model, [string]$Shot)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class F {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
  [StructLayout(LayoutKind.Sequential)] public struct G { public int Size, Flags; public IntPtr Active, Focus, Capture, Menu, Move, Caret; public R Rc; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, IntPtr t);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int t, bool p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte v, byte s, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint t, ref G g);
  public static IntPtr Focus() { var g = new G(); g.Size = Marshal.SizeOf(g); GetGUIThreadInfo(0, ref g); return g.Focus; }
}
"@
$failed = @()
function Check($ok, $what) { Write-Host "$(if ($ok) { 'ok' } else { 'WRONG' }): $what"; if (-not $ok) { $script:failed += $what } }
function Find($class) { [F]::FindWindowW($class, [IntPtr]::Zero) }
function ClickAt($x, $y) {
  [void][F]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 100
  foreach ($f in 2, 4) { [F]::mouse_event($f, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 50 }
  Start-Sleep -Milliseconds 400
}
function ClickOn($h, $dx = 0, $dy = 0) {
  $r = New-Object F+R; [void][F]::GetWindowRect($h, [ref]$r)
  if ($dx) { ClickAt ($r.L + $dx) ($r.T + $dy) } else { ClickAt (($r.L + $r.Rt) / 2) (($r.T + $r.B) / 2) }
}
function Key($vk) { foreach ($f in 0, 2) { [F]::keybd_event($vk, 0, $f, [UIntPtr]::Zero); Start-Sleep -Milliseconds 50 }; Start-Sleep -Milliseconds 400 }
function Ask($line) {
  $p = New-Object System.IO.Pipes.NamedPipeClientStream(".", "orot-ime-7-$((Get-Process -Id $PID).SessionId)", [System.IO.Pipes.PipeDirection]::InOut)
  $p.Connect(3000)
  $m = [Text.Encoding]::UTF8.GetBytes("$line`n"); $p.Write($m, 0, $m.Length)
  [void](New-Object System.IO.StreamReader($p)).ReadLine(); $p.Dispose()
}
function Snap($path) {
  $s = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $b = New-Object System.Drawing.Bitmap $s.Width, $s.Height
  $g = [System.Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0, 0, 0, 0, $b.Size); $b.Save($path); $g.Dispose(); $b.Dispose()
}
function MenuOpen { [F]::IsWindowVisible((Find "#32768")) }

$old = $env:APPDATA
$env:APPDATA = Join-Path ([IO.Path]::GetTempPath()) "orot-focus-test"
Remove-Item $env:APPDATA -Recurse -Force -ErrorAction SilentlyContinue
[void](New-Item -ItemType Directory "$env:APPDATA\Orot")
[IO.File]::WriteAllText("$env:APPDATA\Orot\personal.tsv", "GUARD`tgit`t0`t2`n")
$proc = Start-Process $Daemon -ArgumentList "`"$Model`"" -PassThru
$pad = Start-Process notepad -PassThru
try {
  Start-Sleep 3
  $app = Find "Notepad"
  [void][F]::MoveWindow($app, 0, 0, 600, 500, $true) # 설정 창과 겹치지 않는 왼쪽 끝을 누를 수 있게 한다
  ClickOn $app
  Check ([F]::GetForegroundWindow() -eq $app) "치던 앱이 앞에 있다"

  # 입력기가 보내는 것과 같은 요청. 보내는 쪽도 데몬도 앞에 있는 앱이 아니다
  Ask "O"; Start-Sleep -Milliseconds 600
  Check (MenuOpen) "작업 표시줄 메뉴가 열린다"
  ClickOn $app 60 120
  Check (-not (MenuOpen)) "메뉴 밖을 누르면 닫힌다"
  if (MenuOpen) { ClickOn (Find "#32768") 30 5 ; Key 0x1B }
  ClickOn $app
  Ask "O"; Start-Sleep -Milliseconds 600
  Key 0x1B
  Check (-not (MenuOpen)) "ESC로 메뉴가 닫힌다"
  Check ([F]::GetForegroundWindow() -eq $app) "메뉴를 닫으면 치던 앱으로 돌아간다"

  ClickOn $app
  Ask "T"; Start-Sleep -Milliseconds 300
  $toast = Find "OrotToastClass"
  Check ([F]::IsWindowVisible($toast)) "수동으로 바꾸면 표시가 보인다"
  Check ([F]::GetForegroundWindow() -eq $app) "표시가 포커스를 가져가지 않는다"
  Snap ($Shot -replace "\.png$", "-toast.png")
  Start-Sleep 1
  Check (-not [F]::IsWindowVisible($toast)) "표시가 사라진다"

  Start-Process $Daemon -ArgumentList "--settings" -Wait
  Start-Sleep 1
  $win = Find "OrotSettingsClass"
  Check ([F]::GetForegroundWindow() -eq $win) "설정 창이 앞으로 온다"
  ClickOn ([F]::GetDlgItem($win, 133))
  $edit = [F]::GetDlgItem($win, 109)
  ClickOn $edit
  Check ([F]::Focus() -eq $edit) "글자 칸을 누르면 칠 수 있다"
  ClickOn $app 60 120
  Check ([F]::GetForegroundWindow() -eq $app) "다른 창으로 간다"
  Start-Process $Daemon -ArgumentList "--settings" -Wait
  Start-Sleep 1
  Check ([F]::Focus() -eq $edit) "다른 창에 갔다 오면 치던 칸으로 돌아온다"
  ClickOn $edit
  ClickOn $win 400 70
  Check ([F]::Focus() -ne $edit) "빈 곳을 누르면 글자 칸에서 나온다"

  ClickOn ([F]::GetDlgItem($win, 132))
  ClickOn ([F]::GetDlgItem($win, 113)) # 하나뿐인 단어를 지우면 삭제 버튼이 꺼진다
  Check ([F]::Focus() -ne [IntPtr]::Zero) "누른 버튼이 꺼져도 키가 갈 곳이 있다"
  Key 0x1B
  Check ((Find "OrotSettingsClass") -eq [IntPtr]::Zero) "ESC로 창이 닫힌다"
} finally {
  Snap ($Shot -replace "\.png$", "-end.png")
  Stop-Process -Id $proc.Id, $pad.Id -Force -ErrorAction SilentlyContinue
  $env:APPDATA = $old
}
if ($failed) { throw "focus failed: $($failed -join ', ')" }
