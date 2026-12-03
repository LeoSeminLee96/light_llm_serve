@echo off
setlocal
set "root=%~dp0"
set "out=%root%target\windows-launcher"
set "cargo=%USERPROFILE%\.cargo\bin\cargo.exe"
if defined CARGO_HOME set "cargo=%CARGO_HOME%\bin\cargo.exe"
set "compiler=%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if not exist "%compiler%" set "compiler=%SystemRoot%\Microsoft.NET\Framework\v4.0.30319\csc.exe"
if not exist "%compiler%" (
    echo Windows .NET Framework 4.5 or later is required.
    pause
    exit /b 1
)
if exist "%cargo%" (
    pushd "%root%"
    "%cargo%" build --release --locked --target-dir "%root%target"
    if errorlevel 1 (
        popd
        pause
        exit /b 1
    )
    popd
)
if not exist "%out%" mkdir "%out%"
"%compiler%" /nologo /codepage:65001 /target:winexe /out:"%out%\LightLlmLauncher.exe" /reference:System.Windows.Forms.dll /reference:System.Drawing.dll /reference:System.Runtime.Serialization.dll /reference:System.IO.Compression.dll "%root%launcher\Settings.cs" "%root%launcher\MainWindow.cs" "%root%launcher\ModelDownloads.cs"
if errorlevel 1 (
    pause
    exit /b 1
)
start "" "%out%\LightLlmLauncher.exe"
