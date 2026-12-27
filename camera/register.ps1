param([ValidateSet("Install","Rollback","Unregister")][string]$Action="Install")
$ErrorActionPreference="Stop"
$root=Join-Path $env:ProgramFiles "my-devices\Camera"
$clsid="HKLM:\SOFTWARE\Classes\CLSID\{E4BE680D-13F3-4B56-82C4-1579F268B902}"
$key="$clsid\InprocServer32"
$current=$null
if(Test-Path -LiteralPath $clsid){
    if(!(Test-Path -LiteralPath $key)){throw "Unexpected COM registration"}
    $current=(Get-Item -LiteralPath $key).GetValue("")
    if([IO.Path]::GetDirectoryName($current) -ne $root -or [IO.Path]::GetFileName($current) -notmatch '^kiyo-[0-9a-f]{64}\.dll$'){throw "Foreign COM registration"}
}
if($Action -eq "Rollback"){
    if(!$current){throw "Nothing to roll back"}
    $previous=(Get-Item -LiteralPath $key).GetValue("Previous")
    if(!$previous){$Action="Unregister"}
    else{
        if([IO.Path]::GetDirectoryName($previous) -ne $root -or [IO.Path]::GetFileName($previous) -ne ("kiyo-"+(Get-FileHash -LiteralPath $previous).Hash+".dll")){throw "Invalid previous version"}
        Set-Item -LiteralPath $key -Value $previous
        Set-ItemProperty -LiteralPath $key -Name Previous -Value $current
        exit 0
    }
}
if($Action -eq "Unregister"){
    if($current){
        Remove-Item -LiteralPath $key
        Remove-Item -LiteralPath $clsid
    }
    exit 0
}
$src=Join-Path $PSScriptRoot "..\target\kiyo-source.dll"
$hash=(Get-FileHash -LiteralPath $src).Hash
$dest=Join-Path $root "kiyo-$hash.dll"
if($dest -eq $current -and (Test-Path -LiteralPath $dest) -and (Get-FileHash -LiteralPath $dest).Hash -eq $hash){exit 0}
$null=New-Item -ItemType Directory -Path $root -Force
if(!(Test-Path -LiteralPath $dest)){Copy-Item -LiteralPath $src -Destination $dest}
if((Get-FileHash -LiteralPath $dest).Hash -ne $hash){throw "Camera DLL checksum mismatch"}
if(!$current){$null=New-Item -Path $key -Force}
Set-ItemProperty -LiteralPath $key -Name ThreadingModel -Value Both
Set-ItemProperty -LiteralPath $key -Name Previous -Value ([string]$current)
Set-Item -LiteralPath $key -Value $dest
