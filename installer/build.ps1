[CmdletBinding()]
param([switch]$Offline, [switch]$UseExistingBuild)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot -Parent
Push-Location $root
$process=Get-Process -Id $PID
$priority=$process.PriorityClass
try {
    $process.PriorityClass='BelowNormal'
    if (!$UseExistingBuild) {
        & ./build.ps1 -Offline:$Offline
        & ./camera/build.ps1
    }
    $vs=& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $vc=Get-ChildItem "$vs\VC\Redist\MSVC\*\vc_redist.x64.exe" | Sort-Object { [version]$_.VersionInfo.FileVersion } -Descending | Select-Object -First 1
    if (!$vc) {throw 'Install the MSVC x64 redistributable with Visual Studio.'}
    $sig=Get-AuthenticodeSignature -LiteralPath $vc.FullName
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation,') {throw 'Invalid VC++ signature'}
    $csc="$env:windir\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
    & $csc /nologo /platform:x64 /main:TestSetup /codepage:65001 /reference:System.Windows.Forms.dll /out:target\setup-test.exe installer\Setup.cs installer\TestSetup.cs
    if ($LASTEXITCODE) {throw 'Setup tests failed to compile'}
    & ./target/setup-test.exe
    if ($LASTEXITCODE) {throw 'Setup transaction test failed'}
    $out='target\my-devices-setup.exe'
    & $csc /nologo /platform:x64 /target:winexe /optimize+ /codepage:65001 /reference:System.Windows.Forms.dll "/out:$out" `
        "/resource:$($vc.FullName),vc" /resource:target\debug\my-devices.exe,app `
        /resource:target\manage-camera.exe,manager /resource:target\kiyo-source.dll,camera `
        /resource:camera\ai\LICENSE-RVM,RVM `
        /resource:camera\ai\LICENSE-MediaPipe,MediaPipe /resource:camera\ai\LICENSE-ORT,ORT `
        /resource:camera\ai\LICENSE-UltraFace,UltraFace installer\Setup.cs
    if ($LASTEXITCODE) { throw 'Setup build failed' }
    $check=Start-Process -FilePath $out -ArgumentList '--check' -WindowStyle Hidden -Wait -PassThru
    if ($check.ExitCode) {throw 'Package self-check failed'}
    Get-Item $out | Select-Object FullName,Length
} finally {
    $process.PriorityClass=$priority
    Pop-Location
}
