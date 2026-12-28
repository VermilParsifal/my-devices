[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$src = Join-Path $PSScriptRoot 'mic_tray_helper.cpp'
$outDir = Join-Path $repoRoot 'target\mic-tray'
$dll = Join-Path $outDir 'MicTrayHelper.dll'
$verFile = Join-Path $outDir 'MicTrayHelper.version'

$null = New-Item -ItemType Directory -Force -Path $outDir
if ((Get-Item -LiteralPath $outDir).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "Unexpected linked directory: $outDir"
}

$hash = 'v' + (Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
if ((Test-Path -LiteralPath $dll -PathType Leaf) -and (Test-Path -LiteralPath $verFile -PathType Leaf)) {
    $cached = (Get-Content -LiteralPath $verFile -Raw).Trim()
    if ($cached -eq $hash) {
        return
    }
}

$vcvars = $null
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (Test-Path -LiteralPath $vswhere) {
    $inst = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1)
    if ($inst) {
        $candidate = Join-Path $inst 'VC\Auxiliary\Build\vcvars64.bat'
        if (Test-Path -LiteralPath $candidate) { $vcvars = $candidate }
    }
}
if (-not $vcvars) {
    $fallback = 'C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat'
    if (Test-Path -LiteralPath $fallback) { $vcvars = $fallback }
}
if (-not $vcvars) {
    throw 'Could not locate vcvars64.bat to build MicTrayHelper.dll.'
}

$tmpDll = Join-Path $outDir 'MicTrayHelper.tmp.dll'
Remove-Item -LiteralPath $tmpDll -ErrorAction SilentlyContinue
$cmdLine = "call `"$vcvars`" >nul && cl /nologo /utf-8 /std:c++20 /EHsc /O2 /MT /LD /DMIC_TRAY_VERSION=$hash /Fo:`"$outDir\mic_tray_helper.obj`" /Fe:`"$tmpDll`" `"$src`" /link /DLL /IMPLIB:`"$outDir\MicTrayHelper.lib`""
cmd /c $cmdLine
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $tmpDll -PathType Leaf)) {
    throw "MicTrayHelper.dll build failed (exit $LASTEXITCODE)."
}

Move-Item -LiteralPath $tmpDll -Destination $dll -Force
Remove-Item -LiteralPath (Join-Path $outDir 'mic_tray_helper.obj'), (Join-Path $outDir 'MicTrayHelper.lib'), (Join-Path $outDir 'MicTrayHelper.exp') -ErrorAction SilentlyContinue
Set-Content -LiteralPath $verFile -Value $hash -NoNewline
Write-Output "Built MicTrayHelper.dll ($hash)."
