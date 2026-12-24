# ARM 윈도우에서는 ARM 앱과 x64 앱이 같은 레지스트리의 DLL 하나를 읽는다. 두 구조를 다 받아
# orot_arm64.dll이나 orot_x64.dll로 넘기는 ARM64X DLL을 만들어 target\arm64에 모은다.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
$out = New-Item -ItemType Directory -Force "$root\target\arm64"
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
$bin = Get-Item "$vs\VC\Tools\MSVC\*\bin\Hostx64\arm64" | Sort-Object FullName | Select-Object -Last 1
if (-not $bin) { throw "ARM64 build tools are missing" }
$env:PATH = "$($bin.Parent.FullName)\x64;$env:PATH"
function Tool($name) {
  & "$($bin.FullName)\$name" /nologo @args
  if ($LASTEXITCODE -ne 0) { throw "$name failed with $LASTEXITCODE" }
}
$work = New-Item -ItemType Directory -Force "$root\target\arm64x"
Push-Location $work
try {
  Set-Content empty.c ""
  Tool cl.exe /c /Zl /Foempty_arm64.obj empty.c
  Tool cl.exe /c /Zl /arm64EC /Foempty_ec.obj empty.c
  # 링커는 넘길 이름도 실제 DLL의 것으로 확인하므로 가져오기 라이브러리를 함께 준다
  $names = "DllGetClassObject", "DllCanUnloadNow", "DllRegisterServer", "DllUnregisterServer"
  foreach ($arch in "arm64", "x64") {
    Set-Content "orot_$arch.def" (@("LIBRARY orot_$arch", "EXPORTS") + ($names | ForEach-Object { "  $_" }))
    Tool lib.exe "/machine:$arch" "/def:orot_$arch.def" "/out:orot_$arch.lib" /ignore:4104
    Set-Content "$arch.def" (@("EXPORTS") + ($names | ForEach-Object { "  $_ = orot_$arch.$_" }))
  }
  Tool link.exe /dll /noentry /nodefaultlib /machine:arm64x /defArm64Native:arm64.def /def:x64.def /ignore:4104 empty_arm64.obj empty_ec.obj orot_arm64.lib orot_x64.lib "/out:$out\orot_tsf.dll"
} finally { Pop-Location }
$arm = "$root\target\aarch64-pc-windows-msvc\release"
Copy-Item "$arm\orot_tsf.dll" "$out\orot_arm64.dll"
Copy-Item "$arm\orot-daemon.exe" $out
Copy-Item "$root\target\release\orot_tsf.dll" "$out\orot_x64.dll"
