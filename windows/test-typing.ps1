# 실제 창과 터미널에 키를 쳐서 글자가 제대로 조합되는지 본다. 먼저 release로 두 DLL과 데몬, 예제를 빌드해 둔다.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
$x64 = "$root\target\release"; $x86 = "$root\target\i686-pc-windows-msvc\release"
$work = New-Item -ItemType Directory -Force "$env:TEMP\orot-typing"
$env:TYPED = "$work\typed.txt"
$failed = @()

function Reg($dir, $sys, $flag) {
  $p = Start-Process "$env:SystemRoot\$sys\regsvr32.exe" -ArgumentList "$flag/s `"$dir\orot_tsf.dll`"" -Wait -PassThru
  if ($p.ExitCode -ne 0) { throw "regsvr32 failed: $dir" }
}
function Run($exe, $arg) {
  $opt = @{ FilePath = $exe; PassThru = $true; NoNewWindow = $true; RedirectStandardOutput = "$work\out.txt"; RedirectStandardError = "$work\err.txt" }
  if ($arg) { $opt.ArgumentList = $arg }
  $p = Start-Process @opt
  $null = $p.Handle # 이래야 끝난 뒤 ExitCode를 읽을 수 있다
  $done = $p.WaitForExit(120000)
  if (-not $done) { $p.Kill() }
  Get-Content "$work\out.txt", "$work\err.txt" -Encoding utf8 | Out-Host
  return $done -and $p.ExitCode -eq 0
}

Reg $x64 "System32" ""; Reg $x86 "SysWOW64" ""
function Daemon($ini) {
  if ($script:daemon) { Stop-Process -Id $script:daemon.Id -Force; Start-Sleep 1 }
  [void](New-Item -ItemType Directory -Force "$env:APPDATA\Orot")
  [IO.File]::WriteAllText("$env:APPDATA\Orot\config.ini", $ini)
  $script:daemon = Start-Process "$x64\orot-daemon.exe" -ArgumentList "`"$root\models\model.orot`"" -WindowStyle Hidden -PassThru
  Start-Sleep 2
}
$realAppData = $env:APPDATA
$env:APPDATA = "$work\appdata" # 쓰던 설정을 건드리지 않는다
try {
  Daemon "dubeolsik=0`nsebeolsik=1`n"
  if (-not (Run "$x64\examples\win_typing.exe" "sebeolsik")) { $failed += "sebeolsik" }
  Daemon ""
  foreach ($dir in $x64, $x86) {
    Write-Host "=== $dir"
    if (-not (Run "$dir\examples\win_typing.exe")) { $failed += $dir }
  }

  # 터미널: 앞에 띄우고 친 글자가 프로그램까지 닿는지. raw는 TUI처럼 키를 바로 읽는다
  Set-Content "$work\raw.js" 'const fs=require("fs");process.stdin.setRawMode(true);if(process.argv[2])process.stdout.write("\x1b[?9001h");process.stdin.on("data",d=>fs.appendFileSync(process.env.TYPED,d));setTimeout(()=>process.exit(),14000)'
  Set-Content "$work\line.sh" 'read x; printf "%s\r" "$x" > "$TYPED"'
  $node = (Get-Command node).Source
  $cases = @(
    @("conhost raw", "conhost.exe", "`"$node`" `"$work\raw.js`""),
    @("Windows Terminal raw", "wt.exe", "-w new `"$node`" `"$work\raw.js`""),
    @("Windows Terminal win32-input", "wt.exe", "-w new `"$node`" `"$work\raw.js`" 1"),
    @("mintty (IMM32)", "C:\Program Files\Git\usr\bin\mintty.exe", "-e /usr/bin/bash `"$work\line.sh`""))
  foreach ($c in $cases) {
    Remove-Item $env:TYPED -ErrorAction SilentlyContinue
    Start-Process $c[1] -ArgumentList $c[2]
    Start-Sleep 5
    $null = Run "$x64\examples\win_typing.exe" "keys"
    Start-Sleep 7
    $got = if (Test-Path $env:TYPED) { [IO.File]::ReadAllText($env:TYPED) } else { "" }
    # win32-input 모드의 키 떼기는 빼고, 누르기는 그 글자로 바꾼다
    $got = $got -replace "\x1b\[\d+;\d+;\d+;0;\d+;\d+_", "" -replace "\x1b\[13;\d+;13;1;\d+;\d+_", "`r"
    $ok = $got -eq "카톡에서 안녕`r"
    Write-Host "$(if ($ok) { 'ok' } else { 'WRONG' }) $($c[0]) -> $($got | ConvertTo-Json)"
    if (-not $ok) { $failed += $c[0] }
  }
} finally {
  $env:APPDATA = $realAppData
  Stop-Process -Id $daemon.Id -Force -ErrorAction SilentlyContinue
  Reg $x64 "System32" "/u "; Reg $x86 "SysWOW64" "/u "
}
if ($failed) { throw "typing failed: $($failed -join ', ')" }
