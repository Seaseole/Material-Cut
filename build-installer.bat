@echo off
REM ===========================================================================
REM  Material Cut - one-click packaging
REM
REM    1. builds the release binary (icon + version resources embedded)
REM    2. compiles the Windows installer with Inno Setup 6
REM    3. packages a portable ZIP
REM
REM  Outputs land in dist\
REM ===========================================================================
setlocal

cd /d "%~dp0"

REM --- Toolchain on PATH (rustup + MinGW-w64 from winget) --------------------
set "PATH=%USERPROFILE%\.cargo\bin;%LOCALAPPDATA%\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin;%PATH%"

REM --- Icon assets (regenerate only when missing) ----------------------------
if not exist "assets\app.ico" (
  echo [0/3] Generating icon assets...
  cargo run --release --example make_icon || (echo Icon generation failed. & exit /b 1)
)

REM --- Release build ---------------------------------------------------------
echo.
echo [1/3] Building release binary...
cargo build --release
if errorlevel 1 (
  echo.
  echo Build failed.
  exit /b 1
)

REM --- Version from Cargo.toml (single source of truth) ----------------------
REM Inno Setup's VersionInfoVersion only accepts numeric x.y.z.w, so a Cargo
REM pre-release suffix (e.g. 0.1.4-beta) is stripped and padded here.
powershell -NoProfile -Command "$v=((Select-String -Path Cargo.toml -Pattern '^version').Line.Split('=')[1].Trim().Trim([char]34)); $v | Out-File -Encoding ASCII '%TEMP%\mc-version.txt'; $n=($v -split '-')[0].Split('.'); $four=@(); for($i=0;$i -lt 4;$i++){ $c=0; if($i -lt $n.Length -and $n[$i] -match '^\d+$'){ $c=[int]$n[$i]; if($c -gt 65535){ $c=65535 } }; $four += $c }; ($four -join '.') | Out-File -Encoding ASCII '%TEMP%\mc-infover.txt'"
set /p APPVER=<"%TEMP%\mc-version.txt"
set /p INFOVER=<"%TEMP%\mc-infover.txt"
del "%TEMP%\mc-version.txt" "%TEMP%\mc-infover.txt" >nul 2>&1
if "%APPVER%"=="" set "APPVER=0.1.0"
if "%INFOVER%"=="" set "INFOVER=0.1.0.0"

REM --- Installer -------------------------------------------------------------
echo.
echo [2/3] Compiling installer (version %APPVER%, resources %INFOVER%)...
set "ISCC=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%ProgramFiles%\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" (
  echo.
  echo Inno Setup 6 was not found. Install it with:
  echo     winget install JRSoftware.InnoSetup
  exit /b 1
)
"%ISCC%" /DMyAppVersion=%APPVER% /DMyVersionInfoVersion=%INFOVER% "installer\material-cut.iss"
if errorlevel 1 (
  echo.
  echo Installer compilation failed.
  exit /b 1
)

REM --- Portable ZIP ----------------------------------------------------------
echo.
echo [3/3] Packaging portable ZIP...
if not exist "dist" mkdir "dist"
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference='Stop'; $v='%APPVER%'; $stage=Join-Path $env:TEMP ('mc-portable-'+$v); if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }; New-Item -ItemType Directory -Path $stage | Out-Null; Copy-Item 'target\release\material-cut.exe' $stage; Copy-Item 'assets\app.ico' $stage; Copy-Item 'README.md' $stage; $zip=Join-Path (Resolve-Path 'dist') ('MaterialCut-'+$v+'-Portable.zip'); if (Test-Path $zip) { Remove-Item $zip -Force }; Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip; Remove-Item $stage -Recurse -Force; Write-Host ('  -> '+$zip)"
if errorlevel 1 (
  echo Portable ZIP failed.
  exit /b 1
)

echo.
echo ===========================================================================
echo  Done. Artifacts in dist\ :
dir /b "dist"
echo ===========================================================================

endlocal
