# Build just the visual rules in an isolated, hidden XAML host.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'MSVC not found' }
    $vc = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
    New-Item -ItemType Directory -Path target -Force | Out-Null
    $source = Get-Content -Raw xaml-styler/shell_styler_tap.cpp
    $source.Substring(0, $source.IndexOf('static void DispatchApply(')) | Set-Content target/style-rules.h -Encoding utf8
    (Get-Content app.manifest -Raw).Replace('<application>', '<application><maxversiontested Id="10.0.26100.0"/>') |
        Set-Content target/style-check.manifest -Encoding utf8
    cmd.exe /d /c ('call "{0}" >nul && cl /nologo /EHsc /std:c++20 /O1 /Itarget /Fotarget\style-check.obj /Fetarget\style-check.exe tools\acrylic-probe\check-styles.cpp /link /MANIFEST:EMBED /MANIFESTINPUT:target\style-check.manifest' -f $vc)
    if ($LASTEXITCODE) { throw 'Compilation failed' }
    & ./target/style-check.exe
    if ($LASTEXITCODE) { throw 'XAML check failed' }
} finally { Pop-Location }
