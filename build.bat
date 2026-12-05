@echo off
setlocal
cd /d "%~dp0"

echo === lol-coach: build overlay ===
powershell -NoProfile -ExecutionPolicy Bypass -File "coach-rs\overlay-tauri\tools\build.ps1"
set "RC=%ERRORLEVEL%"

if not "%RC%"=="0" (
  echo.
  echo Build THAT BAI, ma loi %RC%. Khong mo thu muc.
  pause
  exit /b %RC%
)

set "REL=%~dp0coach-rs\overlay-tauri\src-tauri\target\release"
if not exist "%REL%\lol-coach-overlay-tauri.exe" (
  echo.
  echo Build bao thanh cong nhung khong thay exe trong "%REL%".
  pause
  exit /b 1
)

echo.
echo Build XONG: "%REL%\lol-coach-overlay-tauri.exe"
echo Dang mo thu muc release...
start "" explorer "%REL%"
pause
exit /b 0
