@echo off
setlocal
cd /d "%~dp0"

echo Publishing portable Seiri to dist\Seiri ...
echo.

powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0PublishPortable.ps1" %*
set "ERR=%ERRORLEVEL%"

echo.
if not "%ERR%"=="0" (
  echo Publish failed with exit code %ERR%.
  pause
  exit /b %ERR%
)

echo Done. Folder: %~dp0dist\Seiri
echo Copy the whole folder, then double-click Seiri.exe.
pause
exit /b 0
