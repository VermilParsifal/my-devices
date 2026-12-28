$ErrorActionPreference="Stop"
(Get-Process -Id $PID).PriorityClass="BelowNormal"
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $null=New-Item -ItemType Directory -Path target -Force
    $vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if(!$vs){throw "MSVC x64 tools not installed"}
    $vars=Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
    & cmd.exe /d /c ('call "'+$vars+'" >nul && rc /nologo /fo target\ai.res camera\ai\models.rc')
    if($LASTEXITCODE){throw "AI resources failed"}
    $libs='ole32.lib mf.lib mfplat.lib mfreadwrite.lib mfuuid.lib mfsensorgroup.lib advapi32.lib user32.lib wtsapi32.lib shell32.lib uuid.lib'
    & rustc --edition 2024 --crate-type staticlib -C opt-level=2 -C codegen-units=1 -C panic=abort camera/autofocus.rs -o target/kiyo-focus.lib
    if($LASTEXITCODE){throw "Focus engine build failed"}
    foreach($task in @(
        'camera\source.cpp /MD /LD target\ai.res target\kiyo-focus.lib ntdll.lib userenv.lib ws2_32.lib dbghelp.lib /Fe:target\kiyo-source.dll /link /IMPLIB:target\kiyo-source.lib /def:camera\source.def',
        'camera\ai\test.cpp target\ai.res /Fe:target\ai-test.exe',
        'camera\stress.cpp pdh.lib psapi.lib /Fe:target\kiyo-stress-ai.exe',
        'camera\manage.cpp src\kiyo_port.cpp cfgmgr32.lib /MT /Fe:target\manage-camera.exe',
        'camera\check.cpp /Fe:target\clients.exe',
        'camera\effects_test.cpp /Fe:target\effects_test.exe',
        'camera\local.cpp /Fe:target\local-camera.exe'
    )){
        & cmd.exe /d /c ('call "'+$vars+'" >nul && cl /nologo /EHsc /std:c++17 /O2 /Fo:target\ '+$task+' '+$libs)
        if($LASTEXITCODE){throw "Build failed for $task"}
    }
    & ./target/ai-test.exe
    if($LASTEXITCODE){throw "AI test failed"}
    & ./target/effects_test.exe
    if($LASTEXITCODE){throw "Effects test failed"}
} finally {Pop-Location}
