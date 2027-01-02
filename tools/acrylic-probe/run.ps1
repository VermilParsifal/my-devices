# Manual XAML test. Requires a local Windows desktop, x64 MSVC and Windows 11 SDK.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'MSVC not found' }
    $vc = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
    New-Item -ItemType Directory -Path target -Force | Out-Null
    (Get-Content app.manifest -Raw).Replace('<application>', '<application><maxversiontested Id="10.0.26100.0"/>') |
        Set-Content target/probe.manifest -Encoding utf8
    cmd.exe /d /c ('call "{0}" >nul && cl /nologo /EHsc /std:c++20 /O1 /Fotarget\probe.obj /Fetarget\probe.exe tools\acrylic-probe\main.cpp windowsapp.lib user32.lib gdi32.lib /link /MANIFEST:EMBED /MANIFESTINPUT:target\probe.manifest' -f $vc)
    if ($LASTEXITCODE) { throw 'Probe compilation failed' }
    Write-Output 'Cold start'
    & ./target/probe.exe
    if ($LASTEXITCODE) { throw 'Cold test failed' }
    Write-Output 'Hidden preparation'
    & ./target/probe.exe warm
    if ($LASTEXITCODE) { throw 'Warm test failed' }
} finally {
    Pop-Location
}
