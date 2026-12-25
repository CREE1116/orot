@echo off
setlocal
echo [Orot v0.6.10] Installing Windows TSF IME...

if not exist "%~dp0orot_tsf.dll" (
    echo   [ERROR] orot_tsf.dll not found next to install.bat.
    echo           Please EXTRACT the ZIP archive first, then right-click install.bat and "Run as administrator".
    pause
    exit /b 1
)

set "DST=%ProgramFiles%\Orot"
if not exist "%DST%" mkdir "%DST%" >nul 2>&1
if errorlevel 1 (
    echo   [ERROR] Cannot create %DST%. Please right-click install.bat and "Run as administrator".
    pause
    exit /b 1
)

taskkill /F /IM orot-daemon.exe >nul 2>&1
if exist "%~dp0Orot.ico" copy /Y "%~dp0Orot.ico" "%DST%\Orot.ico" >nul

if exist "%~dp0model.orot" (
    copy /Y "%~dp0model.orot" "%DST%\model.orot" >nul
    if errorlevel 1 (
        echo   [ERROR] Failed to copy model.orot
        pause
        exit /b 1
    )
    echo   Copied model.orot to %DST%\model.orot
)
copy /Y "%~dp0orot_tsf.dll" "%DST%\orot_tsf.dll" >nul
if errorlevel 1 (
    echo   [ERROR] Failed to copy orot_tsf.dll (in use? Close apps and retry)
    pause
    exit /b 1
)
copy /Y "%~dp0orot-daemon.exe" "%DST%\orot-daemon.exe" >nul
if errorlevel 1 (
    echo   [ERROR] Failed to copy orot-daemon.exe
    pause
    exit /b 1
)

echo   Registering TSF COM DLL: %DST%\orot_tsf.dll
regsvr32 "%DST%\orot_tsf.dll"
if errorlevel 1 (
    echo   [ERROR] regsvr32 failed (code %errorlevel%).
    pause
    exit /b 1
)

if exist "%~dp0x86\orot_tsf.dll" (
    if not exist "%DST%\x86" mkdir "%DST%\x86" >nul 2>&1
    copy /Y "%~dp0x86\orot_tsf.dll" "%DST%\x86\orot_tsf.dll" >nul
    "%SystemRoot%\SysWOW64\regsvr32.exe" /s "%DST%\x86\orot_tsf.dll"
    if errorlevel 1 echo   [WARN] 32-bit DLL registration failed. 32-bit apps will not see Orot.
)

echo   Starting orot-daemon.exe...
start "" /B "%DST%\orot-daemon.exe" "%DST%\model.orot"

echo.
echo [DONE] Orot IME installed to %DST%
echo        Select "오롯 (Orot)" in the Windows taskbar language bar (Win+Space).
pause
