@echo off
rem 双击/命令行均可：把参数原样转给 run-visionprobe.ps1。
rem 例：run-visionprobe.bat -Frame D:\shot.png -Configuration Debug
setlocal
cd /d "%~dp0"
where pwsh >nul 2>&1
if errorlevel 1 (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-visionprobe.ps1" %*
) else (
    pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-visionprobe.ps1" %*
)
exit /b %errorlevel%
