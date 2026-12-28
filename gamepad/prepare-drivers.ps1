[CmdletBinding()]
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Join-Path (Split-Path $PSScriptRoot -Parent) 'target\driver-pack'
$null = New-Item -ItemType Directory -Force -Path $root
if ((Get-Item -LiteralPath $root).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Unexpected linked driver directory.'
}
$packages = @(
    @{
        Url = 'https://github.com/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe'
        Hash = '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A'
    },
    @{
        Url = 'https://github.com/nefarius/HidHide/releases/download/v1.5.230.0/HidHide_1.5.230_x64.exe'
        Hash = 'F4BBBCB82E6258641B887C74BC81C4C5F66E4AA811808DFC304347687B7605F6'
    }
)
foreach ($package in $packages) {
    $file = Join-Path $root ($package.Url.Split('/')[-1])
    if (!(Test-Path -LiteralPath $file)) {
        if ($Offline) { throw "Missing $file. Run ./build.ps1 once with internet access." }
        $tmp = "$file.$([guid]::NewGuid()).exe"
        try {
            Invoke-WebRequest -UseBasicParsing -Uri $package.Url -OutFile $tmp -TimeoutSec 120
            if ((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash -ne $package.Hash) {
                throw "Unexpected download for $file"
            }
            [IO.File]::Move($tmp,$file)
        } finally {
            if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp }
        }
    }
    if (((Get-Item -LiteralPath $file).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $package.Hash) {
        throw "Invalid cached driver package $file"
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notlike 'CN=Nefarius Software Solutions e.U.,*') {
        throw "Unexpected driver signature on $file"
    }
}
