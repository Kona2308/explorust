@echo off
setlocal
cd /d "%~dp0"

rem Rust may be installed but not yet on the PATH of this window
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%PATH%;%USERPROFILE%\.cargo\bin"

where cargo >nul 2>nul
if errorlevel 1 goto nocargo

echo Building Explorust - the first build takes a few minutes...
cargo build --release
if errorlevel 1 goto failed

echo.
echo Fertig / Done: target\release\explorust.exe
pause
exit /b 0

:nocargo
echo.
echo Rust ist nicht installiert oder wurde nicht gefunden.
echo Rust was not found on this PC.
echo.
echo   1. Download and run rustup-init.exe from https://rustup.rs
echo      Press Enter to accept the defaults. If it offers to install the
echo      Visual Studio C++ Build Tools, say yes - they are required.
echo   2. Close this window completely, then double-click build.bat again.
echo.
echo Shortcut for Windows 11:  winget install Rustlang.Rustup
echo.
pause
exit /b 1

:failed
echo.
echo Der Build ist fehlgeschlagen / The build FAILED - see the messages above.
echo If it says that link.exe was not found, install the
echo "Visual Studio Build Tools" with the "Desktop development with C++" workload.
echo.
pause
exit /b 1
