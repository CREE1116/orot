@echo off
setlocal
echo [Orot v0.6.1] Installing Windows TSF IME...

set "DST=%ProgramFiles%\Orot"
if not exist "%DST%" mkdir "%DST%" >nul 2>&1
if errorlevel 1 (
    echo   [ERROR] Cannot create %DST%. Please right-click install.bat and "Run as administrator".
    pause
    exit /b 1
)

taskkill /F /IM orot-daemon.exe >nul 2>&1

if exist "%~dp0model.orot" (
    copy /Y "%~dp0model.orot" "%DST%\model.orot" >nul
    echo   Copied model.orot to %DST%\model.orot
)
copy /Y "%~dp0orot_tsf.dll" "%DST%\orot_tsf.dll" >nul
copy /Y "%~dp0orot-daemon.exe" "%DST%\orot-daemon.exe" >nul

echo   Registering TSF COM DLL...
regsvr32 "%DST%\orot_tsf.dll"
if errorlevel 1 (
    echo   [ERROR] regsvr32 failed (code %errorlevel%). Please run as Administrator.
    pause
    exit /b 1
)

echo   Starting orot-daemon.exe...
start "" /B "%DST%\orot-daemon.exe" "%DST%\model.orot"

echo.
echo [DONE] Orot IME installed to %DST%
echo        Select "오롯 (Orot)" in the Windows taskbar language bar (Win+Space).
pause
