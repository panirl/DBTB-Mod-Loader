@echo off
setlocal EnableExtensions
title DBTB Mod manager - build release

rem ================================================================
rem  DBTB Mod manager - release builder (maintainer tool)
rem
rem  Builds the app and packages BOTH release artifacts into the
rem  source folder's dist\ directory:
rem    - DBTB-Mod-manager-v<version>-portable.zip
rem    - DBTB-Mod-manager-Setup-<version>.exe   (IExpress installer)
rem
rem  Nothing here is part of the app or its source repository.
rem  Requirements: Rust (cargo), PowerShell, Windows.
rem ================================================================

rem -- locate the source folder: %1, else the sibling folder, else ask
set "SRC=%~1"
if "%SRC%"=="" set "SRC=%~dp0..\DBTB-Mod-Manager"
if exist "%SRC%\Cargo.toml" goto have_src
echo Where is the app source folder (the one that contains Cargo.toml)?
set /p "SRC=Source folder: "
:have_src
for %%I in ("%SRC%") do set "SRC=%%~fI"
pushd "%SRC%" || (echo source folder not found: %SRC% & goto fail)

rem -- read the version from Cargo.toml
for /f "tokens=2 delims==" %%v in ('findstr /r /c:"^[ ]*version[ ]*=" Cargo.toml') do set "VER=%%~v"
set "VER=%VER: =%"
set "VER=%VER:"=%"

if "%VER%"=="" (echo could not read the version from Cargo.toml & goto fail)

echo.
echo === Building DBTB Mod manager v%VER% ===
echo.
cargo build --release || goto fail
if not exist "target\release\dbtb-mod-manager.exe" (echo build produced no target\release\dbtb-mod-manager.exe & goto fail)

set "DIST=%SRC%\dist"
set "STAGE=%TEMP%\dbtb-portable-%VER%"
set "STAGE2=%TEMP%\dbtb-setup-%VER%"
rmdir /s /q "%STAGE%"  >nul 2>&1
rmdir /s /q "%STAGE2%" >nul 2>&1
if not exist "%DIST%" mkdir "%DIST%"
mkdir "%STAGE%"  || goto fail
mkdir "%STAGE2%" || goto fail

copy /y "target\release\dbtb-mod-manager.exe" "%STAGE%\dbtb-mod-manager.exe"  >nul || goto fail
copy /y "target\release\dbtb-mod-manager.exe" "%STAGE2%\dbtb-mod-manager.exe" >nul || goto fail

rem ==================== portable zip ====================
echo Packaging portable zip...
set "ZIP=%DIST%\DBTB-Mod-manager-v%VER%-portable.zip"
if exist "%ZIP%" del "%ZIP%"
powershell -NoProfile -Command "Compress-Archive -Force -Path '%STAGE%\*' -DestinationPath '%ZIP%'" || goto fail
if not exist "%ZIP%" (echo Compress-Archive did not produce %ZIP% & goto fail)

rem ==================== installer (IExpress) ====================
echo Building installer (IExpress)...

rem -- the install script the installer runs: copy the exe to
rem    %LOCALAPPDATA%\DBTB-Mod-manager and create a Desktop shortcut
> "%STAGE2%\install.ps1" (
    echo $ErrorActionPreference = 'Stop'
    echo $dest = Join-Path $env:LOCALAPPDATA 'DBTB-Mod-manager'
    echo New-Item -ItemType Directory -Force -Path $dest ^| Out-Null
    echo Copy-Item -Force ^(Join-Path $PSScriptRoot 'dbtb-mod-manager.exe'^) $dest
    echo $ws  = New-Object -ComObject WScript.Shell
    echo $lnk = $ws.CreateShortcut^(^(Join-Path ^([Environment]::GetFolderPath^('Desktop'^)^) 'DBTB Mod manager.lnk'^)^)
    echo $lnk.TargetPath      = ^(Join-Path $dest 'dbtb-mod-manager.exe'^)
    echo $lnk.WorkingDirectory = $dest
    echo $lnk.IconLocation     = ^(Join-Path $dest 'dbtb-mod-manager.exe'^) + ',0'
    echo $lnk.Save^(^)
    echo Write-Host 'Installed to' $dest
)

rem -- IExpress is picky about spaces; prefer the 8.3 short path when the
rem    volume offers one
for %%I in ("%STAGE2%") do set "STAGE2S=%%~sI"
if not exist "%STAGE2S%" set "STAGE2S=%STAGE2%"

set "SETUP=%DIST%\DBTB-Mod-manager-Setup-%VER%.exe"
if exist "%SETUP%" del "%SETUP%"
set "TEMP_SETUP=%TEMP%\DBTB-Mod-manager-Setup-%VER%.exe"
if exist "%TEMP_SETUP%" del "%TEMP_SETUP%"
for %%I in ("%TEMP%") do set "TEMPS=%%~sI"

set "SED=%TEMP%\dbtb-setup-%VER%.sed"
> "%SED%" (
    echo [Version]
    echo Class=IEXPRESS
    echo SEDVersion=3
    echo [Options]
    echo PackagePurpose=InstallApp
    echo ShowInstallProgramWindow=0
    echo HideExtractAnimation=1
    echo UseLongFileName=1
    echo InsideCompressed=0
    echo CAB_FixedSize=0
    echo CAB_ResvCodeSigning=0
    echo RebootMode=N
    echo InstallPrompt=%%InstallPrompt%%
    echo DisplayLicense=%%DisplayLicense%%
    echo FinishMessage=%%FinishMessage%%
    echo TargetName=%%TargetName%%
    echo FriendlyName=%%FriendlyName%%
    echo AppLaunched=%%AppLaunched%%
    echo PostInstallCmd=%%PostInstallCmd%%
    echo AdminQuietInstCmd=%%AdminQuietInstCmd%%
    echo UserQuietInstCmd=%%UserQuietInstCmd%%
    echo SourceFiles=SourceFiles
    echo [SourceFiles]
    echo SourceFiles0=%STAGE2S%\
    echo [SourceFiles0]
    echo %%FILE0%%=
    echo %%FILE1%%=
    echo [Strings]
    echo InstallPrompt=
    echo DisplayLicense=
    echo FinishMessage=DBTB Mod manager v%VER% has been installed.
    echo TargetName=%TEMPS%\DBTB-Mod-manager-Setup-%VER%.exe
    echo FriendlyName=DBTB Mod manager %VER% Setup
    echo AppLaunched=powershell.exe -NoProfile -ExecutionPolicy Bypass -File install.ps1
    echo PostInstallCmd=^<None^>
    echo AdminQuietInstCmd=
    echo UserQuietInstCmd=
    echo FILE0=dbtb-mod-manager.exe
    echo FILE1=install.ps1
)

for %%I in ("%SED%") do set "SEDS=%%~sI"
start /wait "" iexpress /N /Q %SEDS%
if not exist "%TEMP_SETUP%" (echo iexpress did not produce %TEMP_SETUP% & goto fail)
move /y "%TEMP_SETUP%" "%SETUP%" >nul || goto fail

echo.
echo === Release v%VER% built ===
echo   %ZIP%
echo   %SETUP%
popd
endlocal
exit /b 0

:fail
echo.
echo BUILD FAILED.
popd
endlocal
exit /b 1
