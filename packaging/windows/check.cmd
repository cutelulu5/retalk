@echo off
setlocal
chcp 65001 >nul
"%~dp0ReTalk.exe" --check
echo.
pause
