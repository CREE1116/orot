@echo off
setlocal
echo [Orot v0.6.0] Installing Windows TSF IME...

set "DST=%APPDATA%\orot"
if not exist "%DST%" mkdir "%DST%"

if exist "%~dp0model.orot" (
    copy /Y "%~dp0model.orot" "%DST%\model.orot" >nul
    echo   Copied model.orot to %DST%\model.orot
)
copy /Y "%~dp0orot_tsf.dll" "%DST%\orot_tsf.dll" >nul
copy /Y "%~dp0orot-daemon.exe" "%DST%\orot-daemon.exe" >nul

echo   Registering TSF COM DLL (Admin required)...
regsvr32 /s "%DST%\orot_tsf.dll"
if errorlevel 1 (
    echo   [ERROR] regsvr32 failed. Please right-click install.bat and "Run as administrator".
    pause
    exit /b 1
)

echo   Starting orot-daemon.exe...
taskkill /F /IM orot-daemon.exe >nul 2>&1
start "" /B "%DST%\orot-daemon.exe" "%DST%\model.orot"

echo.
echo [DONE] Orot IME registered! Select "오롯 (Orot)" in the Windows taskbar language bar.
pause
