@echo off
setlocal
echo 正在卸载 Winplus ...
taskkill /im Winplus.exe /f >nul 2>&1
taskkill /im WinV-plus.exe /f >nul 2>&1
timeout /t 1 >nul
schtasks /Delete /F /TN "Winplus Watchdog" >nul 2>&1
schtasks /Delete /F /TN "WinV-plus Watchdog" >nul 2>&1
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v Winplus /f >nul 2>&1
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" /v Winplus /f >nul 2>&1
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v WinV-plus /f >nul 2>&1
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" /v WinV-plus /f >nul 2>&1
echo 已退出程序，并移除开机启动和守护任务。
echo.

rem ---- 安全检查：只允许删除真正的 Winplus 程序文件夹 ----
set "DIR=%~dp0"
set "TARGET=%DIR:~0,-1%"
rem 盘符根目录（如 C:\）不删
if "%DIR:~3%"=="" goto unsafe
rem 文件夹里必须有 Winplus.exe
if not exist "%DIR%Winplus.exe" goto unsafe
rem 常见的系统和个人文件夹不删
for %%P in ("%USERPROFILE%" "%USERPROFILE%\Desktop" "%USERPROFILE%\Downloads" "%USERPROFILE%\Documents" "%PUBLIC%" "%SystemRoot%" "%ProgramFiles%" "%ProgramFiles(x86)%" "%ProgramData%" "%TEMP%") do (
  if /i "%TARGET%"=="%%~P" goto unsafe
)

choice /c YN /m "是否同时删除整个文件夹 %TARGET% （包括全部剪贴板记录和截图）"
if errorlevel 2 goto keep
cd /d "%TEMP%"
start "" /b cmd /c "timeout /t 2 >nul & rmdir /s /q "%TARGET%""
echo 文件夹将在 2 秒后删除。卸载完成。
timeout /t 3 >nul
exit /b 0

:unsafe
echo 当前位置 %DIR% 看起来不是单独的 Winplus 程序文件夹，
echo 为安全起见不会自动删除任何文件，请手动删除 Winplus 相关文件。
pause
exit /b 0

:keep
echo 文件夹已保留，需要时可手动删除。
pause
