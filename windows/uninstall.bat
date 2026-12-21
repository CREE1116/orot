@echo off
setlocal
echo [Orot] Uninstalling Windows TSF IME...
taskkill /F /IM orot-daemon.exe >nul 2>&1
if exist "%ProgramFiles%\Orot\orot_tsf.dll" regsvr32 /u /s "%ProgramFiles%\Orot\orot_tsf.dll"
if exist "%APPDATA%\orot\orot_tsf.dll" regsvr32 /u /s "%APPDATA%\orot\orot_tsf.dll"
echo [DONE] Unregistered.
pause
