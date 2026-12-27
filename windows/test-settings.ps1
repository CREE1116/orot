# 설정 창을 실제로 띄워 눌러 보고, 저장 파일과 데몬 응답까지 바뀌는지 확인한다 (CI용).
param([string]$Daemon, [string]$Model, [string]$Shot)
$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, IntPtr t);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)] public static extern IntPtr SetText(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
}
"@
function Check($ok, $what) { if (-not $ok) { throw "FAIL: $what" }; Write-Host "ok: $what" }
function Msg($id, $m, $w = 0) { [int][W]::SendMessageW([W]::GetDlgItem($win, $id), $m, [IntPtr]$w, [IntPtr]::Zero) }
function Shoot($path) {
  $r = New-Object W+R; [void][W]::GetWindowRect($win, [ref]$r)
  $b = New-Object System.Drawing.Bitmap ($r.Rt - $r.L), ($r.B - $r.T)
  $g = [System.Drawing.Graphics]::FromImage($b)
  $dc = $g.GetHdc(); [void][W]::PrintWindow($win, $dc, 2); $g.ReleaseHdc($dc)
  $b.Save($path); $g.Dispose(); $b.Dispose()
}
function Click($id) { [void](Msg $id 0xF5) }
# 목록의 줄을 고르고, 사람이 골랐을 때처럼 창에 알린다 (LB_SETCURSEL, LBN_SELCHANGE)
function Pick($id, $row) { [void](Msg $id 0x186 $row); [void][W]::SendMessageW($win, 0x111, [IntPtr](0x10000 + $id), [W]::GetDlgItem($win, $id)); Start-Sleep -Milliseconds 200 }
function Ini { Get-Content "$env:APPDATA\Orot\config.ini" -Raw -Encoding utf8 }
function Bits($app) {
  $p = New-Object System.IO.Pipes.NamedPipeClientStream(".", "orot-ime-7-$((Get-Process -Id $PID).SessionId)", [System.IO.Pipes.PipeDirection]::InOut)
  $p.Connect(3000)
  $m = [Text.Encoding]::UTF8.GetBytes("H`t$app`n"); $p.Write($m, 0, $m.Length)
  $r = (New-Object System.IO.StreamReader($p)).ReadLine(); $p.Dispose()
  [int64]$r.Split("`t")[1]
}

Copy-Item "$PSScriptRoot\Orot.ico" (Split-Path $Daemon)
$old = $env:APPDATA
$env:APPDATA = Join-Path ([IO.Path]::GetTempPath()) "orot-settings-test"
Remove-Item $env:APPDATA -Recurse -Force -ErrorAction SilentlyContinue
[void](New-Item -ItemType Directory "$env:APPDATA\Orot")
[IO.File]::WriteAllText("$env:APPDATA\Orot\personal.tsv", "GUARD`tgit`t0`t2`nGUARD`trmfo`t1`t0`n")
$proc = Start-Process $Daemon -ArgumentList "`"$Model`"" -PassThru
try {
  Start-Sleep 2
  # 시작 메뉴의 "오롯 설정"과 같은 경로: 이미 떠 있는 데몬이 창을 연다
  Start-Process $Daemon -ArgumentList "--settings" -Wait
  $win = [IntPtr]::Zero
  for ($i = 0; $i -lt 50 -and $win -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $win = [W]::FindWindowW("OrotSettingsClass", [IntPtr]::Zero) }
  Check ($win -ne [IntPtr]::Zero) "설정 창이 열린다"
  Start-Sleep -Milliseconds 500
  Check ((Msg 101 0xF0) -eq 1) "기본값은 자동 모드"
  Check ((Msg 112 0x18B) -eq 2) "배운 단어 2개가 보인다"
  # 쪽마다 한 장씩 찍는다. 130부터 왼쪽 목록이다
  foreach ($page in 1, 2, 3, 4, 0) { Click (130 + $page); Shoot ($Shot -replace "\.png$", "-page$page.png") }

  Click 103
  Check ((Ini) -match "typo_fix=0") "오타 교정 끄기가 저장된다"
  Check (((Bits "x.exe") -band 4) -eq 0) "입력기가 받는 설정도 바뀐다"
  Click 119
  Check ((Ini) -match "learn_words=0") "자주 쓰는 말 배우기를 끌 수 있다"
  Click 119
  Check ((Ini) -match "learn_words=1") "다시 켤 수 있다"
  Click 131
  Check ((Msg 140 0x18B) -eq 2) "한국어와 영어가 있다"
  Check ((Msg 141 0x18B) -eq 3) "한국어의 자판 3종이 보인다"
  Pick 141 1
  Check ((Ini) -match "`nsebeolsik=1") "한국어 자판을 세벌식 최종으로 정한다"
  Check (((Bits "x.exe") -band 33554432) -ne 0) "입력기도 세벌식을 받는다"
  Pick 141 2
  Check ((Ini) -match "`nsebeolsik=2") "한국어 자판을 세벌식 390으로 정한다"
  Shoot ($Shot -replace "\.png$", "-layouts.png")
  Pick 141 0
  Pick 140 1
  Check ((Msg 141 0x18B) -eq 3) "영어를 누르면 영어 자판 3종(QWERTY/Colemak/Dvorak)이 보인다"
  Pick 141 1
  Check ((Ini) -match "`nen_layout=1") "영어 자판을 Colemak으로 정한다"
  Pick 141 0
  Click 143
  Check ((Ini) -match "languages=ko\r?\n") "영어를 뺀다"
  Check ((((Bits "x.exe") -shr 26) -band 3) -eq 1) "입력기도 한국어만 쓴다"
  Check (-not [W]::IsWindowEnabled([W]::GetDlgItem($win, 143))) "마지막 언어는 뺄 수 없다"

  Click 133
  [void][W]::SetText([W]::GetDlgItem($win, 109), 0xC, [IntPtr]::Zero, "C:\Apps\Code.exe")
  Click 110
  Check ((Ini) -match "excluded=code\.exe") "예외 앱이 추가된다"
  Check (((Bits "code.exe") -band 32) -ne 0) "예외 앱에는 예외로 답한다"
  Check (((Bits "x.exe") -band 32) -eq 0) "다른 앱은 그대로다"
  Shoot $Shot
  Start-Sleep -Milliseconds 300
  Check (-not $proc.HasExited) "창을 다 그린 뒤에도 데몬이 살아 있다"

  Click 111
  Check ((Ini) -match "excluded=\r?\n") "예외 앱이 지워진다"
  Click 132
  $edits = @{ 121 = "ㅈㅅ"; 122 = "죄송합니다" }
  foreach ($id in $edits.Keys) { [void][W]::SetText([W]::GetDlgItem($win, $id), 0xC, [IntPtr]::Zero, $edits[$id]) }
  Click 123
  Check ((Msg 112 0x18B) -eq 3) "상용구가 추가된다"
  Check ((Get-Content "$env:APPDATA\Orot\personal.tsv" -Raw -Encoding utf8) -match "SNIP\tㅈㅅ\t죄송합니다") "상용구가 파일에 저장된다"
  Shoot ($Shot -replace "\.png$", "-words.png")
  [void](Msg 112 0x186 2)
  Click 113
  Check ((Msg 112 0x18B) -eq 2) "상용구가 지워진다"
  [void](Msg 112 0x186 0)
  Click 113
  Check ((Msg 112 0x18B) -eq 1) "배운 단어 하나가 지워진다"
  Check ((Get-Content "$env:APPDATA\Orot\personal.tsv").Count -eq 1) "지운 단어가 파일에서도 빠진다"

  Click 130
  Click 101
  Check ((Bits "x.exe") -band 1) "수동 모드로 바뀐다"
  Check (-not [W]::IsWindowEnabled([W]::GetDlgItem($win, 102))) "수동 모드에서는 자동 전환이 비활성"

  [void][W]::SendMessageW($win, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
  Check ([W]::FindWindowW("OrotSettingsClass", [IntPtr]::Zero) -eq [IntPtr]::Zero) "창이 닫힌다"
  Check (-not $proc.HasExited) "창을 닫아도 데몬은 살아 있다"
  Check ((Bits "x.exe") -band 1) "창을 닫아도 계속 답한다"
} finally {
  Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
  $env:APPDATA = $old
}
