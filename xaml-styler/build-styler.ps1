[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$src = Join-Path $PSScriptRoot 'shell_styler_tap.cpp'
$outDir = Join-Path $repoRoot 'target\xaml-styler'
$dll = Join-Path $outDir 'ShellStylerTAP.dll'
$verFile = Join-Path $outDir 'ShellStylerTAP.version'
$def = Join-Path $outDir 'shell_styler_tap.def'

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
    throw 'Could not locate vcvars64.bat to build ShellStylerTAP.dll.'
}

Set-Content -LiteralPath $def -Value "EXPORTS`r`nDllGetClassObject PRIVATE`r`nDllCanUnloadNow PRIVATE`r`n" -Encoding ascii
$tmpDll = Join-Path $outDir 'ShellStylerTAP.tmp.dll'
Remove-Item -LiteralPath $tmpDll -ErrorAction SilentlyContinue
$cmdLine = "call `"$vcvars`" >nul && cl /nologo /utf-8 /std:c++20 /EHsc /O2 /MT /LD /Fo:`"$outDir\shell_styler_tap.obj`" /Fe:`"$tmpDll`" `"$src`" /link /DLL /DEF:`"$def`" /IMPLIB:`"$outDir\ShellStylerTAP.lib`""
cmd /c $cmdLine
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $tmpDll -PathType Leaf)) {
    throw "ShellStylerTAP.dll build failed (exit $LASTEXITCODE)."
}

if (Test-Path -LiteralPath $dll -PathType Leaf) {
    try {
        Remove-Item -LiteralPath $dll -Force
    } catch {
        $prev = Join-Path $outDir ("ShellStylerTAP.prev-{0}.dll" -f (Get-Date -Format yyyyMMddHHmmss))
        Move-Item -LiteralPath $dll -Destination $prev -Force
    }
}
Move-Item -LiteralPath $tmpDll -Destination $dll -Force
Get-ChildItem -LiteralPath $outDir -File -Filter 'ShellStylerTAP.prev-*.dll' -ErrorAction SilentlyContinue | ForEach-Object {
    Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue
}
Remove-Item -LiteralPath (Join-Path $outDir 'shell_styler_tap.obj'), (Join-Path $outDir 'ShellStylerTAP.lib'), (Join-Path $outDir 'ShellStylerTAP.exp'), $def -ErrorAction SilentlyContinue
Set-Content -LiteralPath $verFile -Value $hash -NoNewline
Write-Output "Built ShellStylerTAP.dll ($hash)."
