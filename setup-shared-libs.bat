@echo off
setlocal EnableExtensions EnableDelayedExpansion
chcp 65001 >nul 2>&1

title SCFT - Cai dat va Dong bo Thu vien Dung chung (C:\DevLibs)

rem ============================================================================
rem SCFT Shared Libraries Setup & Downloader (Windows)
rem - Moves/unifies build caches & libraries onto Drive C: (C:\DevLibs)
rem - Reusable across SCFT (JavaFX, Rust Mirror, Android Agent) and other projects
rem - Usage:
rem     setup-shared-libs.bat            (interactive menu)
rem     setup-shared-libs.bat --all      (Rust + Java/Maven + Android/Gradle)
rem     setup-shared-libs.bat --rust     (Cargo shared target + sccache + cargo fetch)
rem     setup-shared-libs.bat --java     (JDK 21 JAVA_HOME + Maven + JavaFX deps)
rem     setup-shared-libs.bat --android  (Gradle + Android SDK 35 + platform-tools)
rem     setup-shared-libs.bat --verify   (check environment & disk space only)
rem ============================================================================

set "SCRIPT_DIR=%~dp0"
if "%SCRIPT_DIR:~-1%"=="\" set "SCRIPT_DIR=%SCRIPT_DIR:~0,-1%"

if not defined SHARED_ROOT set "SHARED_ROOT=C:\DevLibs"
set "CARGO_TARGET_SHARED=%SHARED_ROOT%\cargo-target"
set "SCCACHE_DIR_SHARED=%SHARED_ROOT%\sccache"
set "M2_REPO_SHARED=%SHARED_ROOT%\m2\repository"
set "GRADLE_HOME_SHARED=%SHARED_ROOT%\gradle"
set "ANDROID_SDK_SHARED=%SHARED_ROOT%\android-sdk"
set "TOOLS_DIR=%SHARED_ROOT%\tools"
set "DL_DIR=%SHARED_ROOT%\_downloads"

set "MAVEN_VER=3.9.9"
set "MAVEN_URL=https://archive.apache.org/dist/maven/maven-3/%MAVEN_VER%/binaries/apache-maven-%MAVEN_VER%-bin.zip"
set "MAVEN_HOME=%TOOLS_DIR%\apache-maven-%MAVEN_VER%"

set "GRADLE_VER=8.10.2"
set "GRADLE_URL=https://services.gradle.org/distributions/gradle-%GRADLE_VER%-bin.zip"
set "GRADLE_TOOL_HOME=%TOOLS_DIR%\gradle-%GRADLE_VER%"

set "SCCACHE_VER=v0.19.0"
set "SCCACHE_URL=https://github.com/mozilla/sccache/releases/download/%SCCACHE_VER%/sccache-%SCCACHE_VER%-x86_64-pc-windows-msvc.zip"
set "SCCACHE_TOOL_DIR=%TOOLS_DIR%\sccache"

set "ANDROID_CMDLINE_URL=https://dl.google.com/android/repository/commandlinetools-win-15859902_latest.zip"

set "NON_INTERACTIVE=0"
if /i "%~1"=="--all"     set "NON_INTERACTIVE=1" & call :do_all & goto :done
if /i "%~1"=="--rust"    set "NON_INTERACTIVE=1" & call :do_rust & goto :done
if /i "%~1"=="--java"    set "NON_INTERACTIVE=1" & call :do_java & goto :done
if /i "%~1"=="--android" set "NON_INTERACTIVE=1" & call :do_android & goto :done
if /i "%~1"=="--verify"  set "NON_INTERACTIVE=1" & call :do_verify & goto :done
if not "%~1"=="" (
    echo [LOI] Tham so khong hop le: %~1
    echo Dung: setup-shared-libs.bat [--all ^| --rust ^| --java ^| --android ^| --verify]
    exit /b 1
)

:menu
cls
echo ============================================================================
echo   SCFT - THU VIEN DUNG CHUNG TREN O C (%SHARED_ROOT%)
echo ============================================================================
echo   Thu muc du an : %SCRIPT_DIR%
echo   Thu muc chung : %SHARED_ROOT%
echo.
echo   [1] Cai dat TOAN BO (Rust + Java/Maven + Android SDK/Gradle)
echo   [2] Rust Stack      (CARGO_TARGET_DIR chung + sccache + cargo fetch)
echo   [3] Java/Maven      (JAVA_HOME JDK 21 + Maven %MAVEN_VER% + tai thu vien JavaFX)
echo   [4] Android/Gradle  (Gradle %GRADLE_VER% + Android SDK 35 + platform-tools)
echo   [5] Kiem tra trang thai moi truong va dung luong o dia
echo   [0] Thoat
echo ============================================================================
set /p "CHOICE=Chon chuc nang [0-5]: "
if "%CHOICE%"=="1" (call :do_all & pause & goto :menu)
if "%CHOICE%"=="2" (call :do_rust & pause & goto :menu)
if "%CHOICE%"=="3" (call :do_java & pause & goto :menu)
if "%CHOICE%"=="4" (call :do_android & pause & goto :menu)
if "%CHOICE%"=="5" (call :do_verify & pause & goto :menu)
if "%CHOICE%"=="0" goto :eof
echo Lua chon khong hop le.
timeout /t 2 >nul
goto :menu

:ensure_dirs
for %%D in ("%SHARED_ROOT%" "%CARGO_TARGET_SHARED%" "%SCCACHE_DIR_SHARED%" "%M2_REPO_SHARED%" "%GRADLE_HOME_SHARED%" "%ANDROID_SDK_SHARED%" "%TOOLS_DIR%" "%DL_DIR%") do (
    if not exist "%%~D" mkdir "%%~D" >nul 2>&1
)
exit /b 0

:add_user_path
rem Safely appends %~1 to User PATH via PowerShell (never truncates at 1024 chars like setx).
set "TARGET_PATH_ENTRY=%~1"
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$entry = $env:TARGET_PATH_ENTRY; " ^
  "$cur = [Environment]::GetEnvironmentVariable('Path', 'User'); " ^
  "$parts = @(); if ($cur) { $parts = $cur -split ';' | Where-Object { $_.Trim() -ne '' } }; " ^
  "$exists = $parts | Where-Object { $_.TrimEnd('\') -ieq $entry.TrimEnd('\') }; " ^
  "if (-not $exists) { $newPath = (($parts + $entry) -join ';'); [Environment]::SetEnvironmentVariable('Path', $newPath, 'User'); Write-Host ('[PATH] Da them: ' + $entry) } else { Write-Host ('[PATH] Da co san: ' + $entry) }"
set "PATH=%~1;%PATH%"
exit /b 0

:set_user_env
rem Safely sets a persistent User environment variable and mirrors it into the current session.
set "ENV_K=%~1"
set "ENV_V=%~2"
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "[Environment]::SetEnvironmentVariable($env:ENV_K, $env:ENV_V, 'User')"
set "%~1=%~2"
echo [ENV] %~1=%~2
exit /b 0

:download_file
rem Downloads %~1 to %~2 using built-in curl.exe with resume & retry support.
echo [TAI] %~1
curl.exe -fL --retry 3 --retry-delay 2 --progress-bar -o "%~2" "%~1"
if errorlevel 1 (
    echo [LOI] Khong tai duoc tep tu: %~1
    if exist "%~2" del /f /q "%~2" >nul 2>&1
    exit /b 1
)
exit /b 0

:do_all
call :do_rust
if errorlevel 1 echo [CANH BAO] Buoc Rust co loi, tiep tuc cac buoc tiep theo...
call :do_java
if errorlevel 1 echo [CANH BAO] Buoc Java/Maven co loi, tiep tuc cac buoc tiep theo...
call :do_android
if errorlevel 1 echo [CANH BAO] Buoc Android/Gradle co loi.
call :do_verify
exit /b 0

rem ============================================================================
rem [2] RUST STACK: Shared CARGO_TARGET_DIR + sccache + cargo fetch
rem ============================================================================
:do_rust
echo.
echo --- [RUST] Cau hinh target chung, sccache va tai crates ---
call :ensure_dirs

call :set_user_env "CARGO_TARGET_DIR" "%CARGO_TARGET_SHARED%"
call :set_user_env "SCCACHE_DIR" "%SCCACHE_DIR_SHARED%"

set "SCCACHE_EXE=%SCCACHE_TOOL_DIR%\sccache.exe"
if not exist "%SCCACHE_EXE%" (
    echo [RUST] Dang tai sccache %SCCACHE_VER%...
    set "SCCACHE_ZIP=%DL_DIR%\sccache-%SCCACHE_VER%.zip"
    call :download_file "%SCCACHE_URL%" "!SCCACHE_ZIP!"
    if not errorlevel 1 (
        if not exist "%SCCACHE_TOOL_DIR%" mkdir "%SCCACHE_TOOL_DIR%"
        tar.exe -xf "!SCCACHE_ZIP!" -C "%DL_DIR%"
        for /r "%DL_DIR%\sccache-%SCCACHE_VER%-x86_64-pc-windows-msvc" %%F in (sccache.exe) do (
            copy /y "%%~F" "%SCCACHE_EXE%" >nul
        )
        del /f /q "!SCCACHE_ZIP!" >nul 2>&1
        rmdir /s /q "%DL_DIR%\sccache-%SCCACHE_VER%-x86_64-pc-windows-msvc" >nul 2>&1
    )
) else (
    echo [OK] sccache da co san tai %SCCACHE_EXE%
)

if exist "%SCCACHE_EXE%" (
    call :add_user_path "%SCCACHE_TOOL_DIR%"
    call :set_user_env "RUSTC_WRAPPER" "%SCCACHE_EXE%"
)

rem Write clean UTF-8 (no BOM) %USERPROFILE%\.cargo\config.toml
if not exist "%USERPROFILE%\.cargo" mkdir "%USERPROFILE%\.cargo"
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$targetDir = ($env:CARGO_TARGET_SHARED -replace '\\', '/'); " ^
  "$sccache = $env:SCCACHE_EXE; " ^
  "$lines = @('# Shared Cargo configuration across all Rust projects', '[build]', ('target-dir = \"' + $targetDir + '\"')); " ^
  "if ($sccache -and (Test-Path $sccache)) { $lines += ('rustc-wrapper = \"' + ($sccache -replace '\\', '/') + '\"') }; " ^
  "$utf8NoBom = New-Object System.Text.UTF8Encoding $false; " ^
  "[System.IO.File]::WriteAllText((Join-Path $env:USERPROFILE '.cargo\config.toml'), (($lines -join \"`n\") + \"`n\"), $utf8NoBom); " ^
  "Write-Host '[OK] Da cap nhat ~/.cargo/config.toml'"

where cargo.exe >nul 2>&1
if errorlevel 1 (
    echo [CANH BAO] Chua tim thay cargo.exe trong PATH. Hay cai Rustup truoc: https://rustup.rs/
    exit /b 1
)

if exist "%SCRIPT_DIR%\rust-mirror\Cargo.toml" (
    echo [RUST] Dang tai truoc toan bo crate trong rust-mirror/Cargo.lock...
    pushd "%SCRIPT_DIR%\rust-mirror"
    cargo fetch --locked
    if errorlevel 1 (
        echo [CANH BAO] cargo fetch --locked that bai, thu lai khong khoa...
        cargo fetch
    )
    popd
)
echo [OK] Hoan tat phan Rust.
exit /b 0

rem ============================================================================
rem [3] JAVA / MAVEN STACK: JDK 21 + Maven 3.9.9 + Shared .m2 + JavaFX deps
rem ============================================================================
:do_java
echo.
echo --- [JAVA/MAVEN] Cau hinh JDK 21, Maven %MAVEN_VER% va thu vien JavaFX ---
call :ensure_dirs

rem Auto-detect JDK 21 on C:\Program Files\Java (prefer JDK 21 LTS for SCFT & AGP 8.5)
set "DETECTED_JDK="
if defined JAVA_HOME if exist "%JAVA_HOME%\bin\javac.exe" set "DETECTED_JDK=%JAVA_HOME%"
if not defined DETECTED_JDK (
    for /d %%J in ("C:\Program Files\Java\jdk-21*") do (
        if exist "%%~J\bin\javac.exe" set "DETECTED_JDK=%%~J"
    )
)
if not defined DETECTED_JDK (
    for /d %%J in ("C:\Program Files\Eclipse Adoptium\jdk-21*") do (
        if exist "%%~J\bin\javac.exe" set "DETECTED_JDK=%%~J"
    )
)
if not defined DETECTED_JDK (
    for /d %%J in ("C:\Program Files\Java\jdk-*") do (
        if exist "%%~J\bin\javac.exe" set "DETECTED_JDK=%%~J"
    )
)

if defined DETECTED_JDK (
    call :set_user_env "JAVA_HOME" "%DETECTED_JDK%"
    call :add_user_path "%DETECTED_JDK%\bin"
) else (
    echo [CANH BAO] Chua tim thay JDK 21 trong C:\Program Files\Java.
    echo            Ban co the cai bang lenh: winget install EclipseAdoptium.Temurin.21.JDK
)

if not exist "%MAVEN_HOME%\bin\mvn.cmd" (
    echo [MAVEN] Dang tai Apache Maven %MAVEN_VER%...
    set "MAVEN_ZIP=%DL_DIR%\apache-maven-%MAVEN_VER%-bin.zip"
    call :download_file "%MAVEN_URL%" "!MAVEN_ZIP!"
    if errorlevel 1 exit /b 1
    tar.exe -xf "!MAVEN_ZIP!" -C "%TOOLS_DIR%"
    del /f /q "!MAVEN_ZIP!" >nul 2>&1
) else (
    echo [OK] Maven %MAVEN_VER% da co san tai %MAVEN_HOME%
)

if exist "%MAVEN_HOME%\bin\mvn.cmd" (
    call :set_user_env "MAVEN_HOME" "%MAVEN_HOME%"
    call :add_user_path "%MAVEN_HOME%\bin"
) else (
    echo [LOI] Khong tim thay %MAVEN_HOME%\bin\mvn.cmd sau khi giai nen.
    exit /b 1
)

rem Copy existing %USERPROFILE%\.m2\repository jars into shared repo to avoid re-downloading
if exist "%USERPROFILE%\.m2\repository" (
    echo [MAVEN] Dong bo thu vien .m2 cu sang %M2_REPO_SHARED%...
    robocopy "%USERPROFILE%\.m2\repository" "%M2_REPO_SHARED%" /E /XO /NFL /NDL /NJH /NJS /NC /NS >nul
)

rem Write %USERPROFILE%\.m2\settings.xml pointing to C:/DevLibs/m2/repository
if not exist "%USERPROFILE%\.m2" mkdir "%USERPROFILE%\.m2"
if exist "%USERPROFILE%\.m2\settings.xml" (
    if not exist "%USERPROFILE%\.m2\settings.xml.bak" copy /y "%USERPROFILE%\.m2\settings.xml" "%USERPROFILE%\.m2\settings.xml.bak" >nul
)
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$repo = ($env:M2_REPO_SHARED -replace '\\', '/'); " ^
  "$xml = @('<?xml version=\"1.0\" encoding=\"UTF-8\"?>', '<settings xmlns=\"http://maven.apache.org/SETTINGS/1.2.0\">', ('  <localRepository>' + $repo + '</localRepository>'), '</settings>'); " ^
  "$utf8NoBom = New-Object System.Text.UTF8Encoding $false; " ^
  "[System.IO.File]::WriteAllText((Join-Path $env:USERPROFILE '.m2\settings.xml'), (($xml -join \"`n\") + \"`n\"), $utf8NoBom); " ^
  "Write-Host ('[OK] Da cau hinh ~/.m2/settings.xml -> ' + $repo)"

if exist "%SCRIPT_DIR%\pom.xml" if defined DETECTED_JDK (
    echo [MAVEN] Dang tai truoc thu vien JavaFX 21, AtlantaFX, Ikonli trong pom.xml...
    pushd "%SCRIPT_DIR%"
    call "%MAVEN_HOME%\bin\mvn.cmd" -B dependency:go-offline
    if errorlevel 1 echo [CANH BAO] mvn dependency:go-offline bao loi - hay kiem tra mang hoac JDK.
    popd
)
echo [OK] Hoan tat phan Java/Maven.
exit /b 0

rem ============================================================================
rem [4] ANDROID / GRADLE STACK: Gradle 8.10.2 + Android SDK 35 + platform-tools
rem ============================================================================
:do_android
echo.
echo --- [ANDROID/GRADLE] Cai dat Gradle %GRADLE_VER% va Android SDK (API 35) ---
call :ensure_dirs

rem Ensure JAVA_HOME is set for sdkmanager & gradle
if not defined JAVA_HOME (
    for /d %%J in ("C:\Program Files\Java\jdk-21*") do (
        if exist "%%~J\bin\javac.exe" set "JAVA_HOME=%%~J"
    )
)
if not defined JAVA_HOME (
    echo [LOI] Can JAVA_HOME - JDK 17/21 - de chay Android sdkmanager va Gradle. Hay chay buoc [3] truoc.
    exit /b 1
)

if not exist "%GRADLE_TOOL_HOME%\bin\gradle.bat" (
    echo [GRADLE] Dang tai Gradle %GRADLE_VER%...
    set "GRADLE_ZIP=%DL_DIR%\gradle-%GRADLE_VER%-bin.zip"
    call :download_file "%GRADLE_URL%" "!GRADLE_ZIP!"
    if errorlevel 1 exit /b 1
    tar.exe -xf "!GRADLE_ZIP!" -C "%TOOLS_DIR%"
    del /f /q "!GRADLE_ZIP!" >nul 2>&1
) else (
    echo [OK] Gradle %GRADLE_VER% da co san tai %GRADLE_TOOL_HOME%
)

if exist "%GRADLE_TOOL_HOME%\bin\gradle.bat" (
    call :set_user_env "GRADLE_HOME" "%GRADLE_TOOL_HOME%"
    call :add_user_path "%GRADLE_TOOL_HOME%\bin"
)

rem Migrate existing %USERPROFILE%\.gradle cache if present and C:\DevLibs\gradle is empty
if exist "%USERPROFILE%\.gradle\caches" (
    if not exist "%GRADLE_HOME_SHARED%\caches" (
        echo [GRADLE] Phat hien cache cu tai %USERPROFILE%\.gradle.
        echo          Dang sao chep sang %GRADLE_HOME_SHARED% de khong phai tai lai - khoang 2.7 GB...
        robocopy "%USERPROFILE%\.gradle" "%GRADLE_HOME_SHARED%" /E /XO /NFL /NDL /NJH /NJS /NC /NS >nul
    )
)
call :set_user_env "GRADLE_USER_HOME" "%GRADLE_HOME_SHARED%"

set "SDKMANAGER=%ANDROID_SDK_SHARED%\cmdline-tools\latest\bin\sdkmanager.bat"
if not exist "%SDKMANAGER%" (
    echo [ANDROID] Dang tai Android Command-Line Tools...
    set "CMDLINE_ZIP=%DL_DIR%\android-cmdline-tools.zip"
    call :download_file "%ANDROID_CMDLINE_URL%" "!CMDLINE_ZIP!"
    if errorlevel 1 exit /b 1
    if not exist "%ANDROID_SDK_SHARED%\cmdline-tools" mkdir "%ANDROID_SDK_SHARED%\cmdline-tools"
    set "TMP_EXTRACT=%DL_DIR%\cmdline_extract"
    if exist "!TMP_EXTRACT!" rmdir /s /q "!TMP_EXTRACT!"
    mkdir "!TMP_EXTRACT!"
    tar.exe -xf "!CMDLINE_ZIP!" -C "!TMP_EXTRACT!"
    if exist "!TMP_EXTRACT!\cmdline-tools" (
        move /y "!TMP_EXTRACT!\cmdline-tools" "%ANDROID_SDK_SHARED%\cmdline-tools\latest" >nul
    )
    rmdir /s /q "!TMP_EXTRACT!" >nul 2>&1
    del /f /q "!CMDLINE_ZIP!" >nul 2>&1
) else (
    echo [OK] Android cmdline-tools da co san tai %ANDROID_SDK_SHARED%\cmdline-tools\latest
)

call :set_user_env "ANDROID_HOME" "%ANDROID_SDK_SHARED%"
call :set_user_env "ANDROID_SDK_ROOT" "%ANDROID_SDK_SHARED%"
call :add_user_path "%ANDROID_SDK_SHARED%\platform-tools"
call :add_user_path "%ANDROID_SDK_SHARED%\cmdline-tools\latest\bin"

if not exist "%SDKMANAGER%" (
    echo [LOI] Khong tim thay sdkmanager.bat sau khi giai nen.
    exit /b 1
)

echo.
echo [ANDROID] Chuan bi cai dat goi SDK: platform-tools, platforms;android-35, build-tools;35.0.0
if "%NON_INTERACTIVE%"=="1" (
    echo [ANDROID] Dang xac nhan giay phep Android SDK va cai dat...
    call :accept_android_licenses
) else (
    echo           Ban se duoc hoi dong y giay phep Android SDK cua Google.
    call "%SDKMANAGER%" --sdk_root="%ANDROID_SDK_SHARED%" --licenses
)
call "%SDKMANAGER%" --sdk_root="%ANDROID_SDK_SHARED%" "platform-tools" "platforms;android-35" "build-tools;35.0.0"
if errorlevel 1 (
    echo [CANH BAO] sdkmanager bao loi khi cai goi SDK.
) else (
    echo [OK] Da cai xong Android SDK API 35.
)

echo [OK] Hoan tat phan Android/Gradle.
echo      Luu y: Sau khi xac nhan build Gradle thanh cong, ban co the xoa thu muc cu %USERPROFILE%\.gradle de tiet kiem khoang 2.7 GB.
exit /b 0

:accept_android_licenses
powershell -NoProfile -ExecutionPolicy Bypass -Command "1..25 | ForEach-Object { 'y' } | & $env:SDKMANAGER --sdk_root=$env:ANDROID_SDK_SHARED --licenses | Out-Null"
exit /b 0

rem ============================================================================
rem [5] VERIFY ENVIRONMENT & DISK USAGE
rem ============================================================================
:do_verify
echo.
echo ============================================================================
echo   KIEM TRA MOI TRUONG VA THU VIEN DUNG CHUNG
echo ============================================================================
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Name -in @('C','D') } | Format-Table Name, @{n='UsedGB';e={[math]::Round($_.Used/1GB,2)}}, @{n='FreeGB';e={[math]::Round($_.Free/1GB,2)}} -AutoSize"

echo --- Bien moi truong User ---
for %%V in (CARGO_TARGET_DIR RUSTC_WRAPPER SCCACHE_DIR JAVA_HOME MAVEN_HOME GRADLE_USER_HOME ANDROID_HOME) do (
    powershell -NoProfile -ExecutionPolicy Bypass -Command ^
      "$v = [Environment]::GetEnvironmentVariable('%%V', 'User'); if ($v) { Write-Host ('  %%V = ' + $v) } else { Write-Host ('  %%V = (chua dat)') }"
)

echo.
echo --- Cong cu phat trien ---
call :check_tool "cargo"
call :check_tool "rustc"
call :check_tool "sccache"
call :check_tool "java"
call :check_tool "mvn"
call :check_tool "gradle"
call :check_tool "adb"

echo.
echo --- Kiem tra cau hinh chia se ---
if exist "%USERPROFILE%\.cargo\config.toml" (
    echo   [OK] %USERPROFILE%\.cargo\config.toml
) else (
    echo   [THIEU] %USERPROFILE%\.cargo\config.toml
)
if exist "%USERPROFILE%\.m2\settings.xml" (
    echo   [OK] %USERPROFILE%\.m2\settings.xml
) else (
    echo   [THIEU] %USERPROFILE%\.m2\settings.xml
)
if exist "%SCRIPT_DIR%\rust-mirror\target" (
    echo   [CANH BAO] Van con thu muc target cu tren o D: %SCRIPT_DIR%\rust-mirror\target
) else (
    echo   [OK] Khong con rust-mirror\target chiem dung luong tren o D
)
echo.
echo Luu y: Mo cua so Terminal/IDE moi sau khi cai dat de nhan PATH va bien moi truong moi.
exit /b 0

:check_tool
where "%~1" >nul 2>&1
if errorlevel 1 (
    echo   [THIEU] %~1
) else (
    for /f "delims=" %%P in ('where "%~1"') do (
        echo   [OK]    %~1 ^-^> %%P
        exit /b 0
    )
)
exit /b 0

:done
exit /b %ERRORLEVEL%
