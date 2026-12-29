@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Build without PowerShell. Cargo itself prepares the pinned native runtimes.
pushd "%~dp0.." || exit /b 1
set "_profile=release"
set "_release=--release"
set "_packages=-p litshop -p litshop-gui"
set "_cli="
set "_checker="

:parse
if "%~1"=="" goto build
if /i "%~1"=="--debug" goto debug
if /i "%~1"=="--release" goto release
if /i "%~1"=="--cli-only" goto cli
if /i "%~1"=="-Debug" goto debug
if /i "%~1"=="-CliOnly" goto cli
if /i "%~1"=="--help" goto usage
echo Unknown option: "%~1" 1>&2
goto fail

:debug
set "_profile=debug"
set "_release="
shift
goto parse

:release
set "_profile=release"
set "_release=--release"
shift
goto parse

:cli
set "_packages=-p litshop"
set "_cli=--cli-only"
shift
goto parse

:build
where.exe cargo.exe >nul 2>&1
if errorlevel 1 goto missing_rust
where.exe rustc.exe >nul 2>&1
if errorlevel 1 goto missing_rust
rem Explicit host target prevents a global Cargo target override from causing
rem verification of an unrelated or older executable in target\release.
cargo build --locked --target x86_64-pc-windows-msvc --target-dir "%CD%\target" %_packages% %_release%
if errorlevel 1 goto fail

rem Verify actual post-link Windows x64 PE fields with rustc alone; never
rem silently accept a GUI console-subsystem executable or an old binary.
:checker_name
set "_checker=%CD%\target\.litshop-pe-check-%RANDOM%-%RANDOM%.exe"
if exist "%_checker%" goto checker_name
rustc --edition=2021 --target x86_64-pc-windows-msvc "%CD%\scripts\windows-pe-subsystem.rs" -o "%_checker%"
if errorlevel 1 goto fail
"%_checker%" "%CD%\target\x86_64-pc-windows-msvc\%_profile%" %_cli%
if errorlevel 1 goto fail
del /q "%_checker%" >nul 2>&1
echo Build output: "%CD%\target\x86_64-pc-windows-msvc\%_profile%\"
echo For actual Windows desktop acceptance and redistribution, see docs\WINDOWS_DELIVERY_GATE.md.
popd
exit /b 0

:missing_rust
echo Install stable Rust x64 MSVC and Visual Studio C++ Build Tools with Windows SDK. 1>&2
goto fail

:usage
echo Usage: scripts\build-windows.cmd [--debug ^| --release] [--cli-only]
echo Wrapper output: target\x86_64-pc-windows-msvc\release or debug
echo Native default build: cargo build --locked -p litshop -p litshop-gui --release
popd
exit /b 0

:fail
if defined _checker if exist "%_checker%" del /q "%_checker%" >nul 2>&1
popd
exit /b 1
