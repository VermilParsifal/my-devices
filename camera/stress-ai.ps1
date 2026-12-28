# Run elevated with no active camera applications. Logs contain only performance counters.
[CmdletBinding()]
param([switch]$Install, [switch]$Baseline)
$ErrorActionPreference='Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
(Get-Process -Id $PID).PriorityClass='BelowNormal'
$k='HKLM:\SOFTWARE\my-devices\Virtual Kiyo'
$base=Get-ItemProperty $k
$dir=Join-Path (Get-Location) ('target\stress-ai-'+(Get-Date -Format yyyyMMdd-HHmmss))
$null=New-Item -ItemType Directory -Path $dir
function report($msg){"$(Get-Date -Format HH:mm:ss) $msg" | Add-Content "$dir\run.log"}
$exe=(Resolve-Path 'target\kiyo-stress-ai.exe').Path
$app=@((Get-Process my-devices -ErrorAction SilentlyContinue).Id | Where-Object {$_})
function Set-StressEffects {
 $v=New-Object byte[] 15000
 $v[0]=1
 $params=@{0=12;1=15;2=6;3=10;4=10;5=10;6=10;7=8;8=6;9=4;10=5;11=80;12=25;13=45;14=50;15=45;16=25;17=14;18=40;19=18;20=10;21=5;22=2;23=2;24=2;25=2;28=1}
 $bits=0
 foreach($i in $params.Keys){$bits=$bits -bor (1 -shl $i);$v[8+4*$i]=$params[$i]}
 [BitConverter]::GetBytes([int]$bits).CopyTo($v,4)
 $idx=132
 for($b=0;$b -le 16;$b++){for($g=0;$g -le 16;$g++){for($r=0;$r -le 16;$r++){
 $v[$idx++]=8+15*$r;$v[$idx++]=8+15*$g;$v[$idx++]=8+15*$b
 }}}
 $v[$idx]=65
 Set-ItemProperty $k EffectsV1 $v
 report "full tick=$([Environment]::TickCount)"
}

function Measure-KiyoPhase($name,$seconds,$n){
 report "begin $name"
 $clients=@()
 try{
 for($i=1;$i -le $n;$i++){
 $proc=Start-Process -FilePath $exe -ArgumentList "$i $seconds" -WindowStyle Hidden -PassThru -RedirectStandardOutput "$dir\$name-$i.csv"
 $clients+=$proc
 Start-Sleep -Milliseconds 200
 }
 $fs=(Get-CimInstance Win32_Service -Filter "Name='FrameServer'").ProcessId
 if (!$fs) { throw "Frame Server did not start" }; $ids=@($app)+@($fs)+@($clients|ForEach-Object {$_.Id})
 report "$name ids $ids"
 $mon=Start-Process -FilePath $exe -ArgumentList "mon $($seconds-2) $ids" -WindowStyle Hidden -PassThru -RedirectStandardOutput "$dir\$name-mon.csv"
 if(!$mon.WaitForExit(($seconds+4)*1000)){throw 'monitor timeout'}
 foreach($c in $clients){if(!$c.WaitForExit(8000)){throw 'client timeout'}}
 foreach($i in 1..$n){if($n -and (Get-Content "$dir\$name-$i.csv" -Tail 1) -ne 'hr,00000000'){throw "client $i failed"}}
 if((Get-ItemPropertyValue $k EffectsV1).Length -ne 15000){throw 'unexpected effects'}
 if ($name -match "^ai" -and !((Import-Csv "$dir\$name-mon.csv") | Where-Object ai -eq 1)) {throw "No inference in Frame Server"}; report "done $name"
 }finally{
 foreach($c in $clients){if(!$c.HasExited){if(!$c.WaitForExit(2500)){$c.Kill();$c.WaitForExit()}}}
 }
}

try {
 if ((Get-Service FrameServer).Status -ne 'Stopped') {throw 'Close all camera clients and wait for idle Frame Server'}
 if ($base.CoverActive -ne 0 -or $base.Output -ne 0 -or $base.EffectsV1.Length -ne 15000) {throw 'Expected idle 1080p30'}
 if ($Install) {
    & ./camera/register.ps1 Install
    $path=(Get-Item 'HKLM:\SOFTWARE\Classes\CLSID\{E4BE680D-13F3-4B56-82C4-1579F268B902}\InprocServer32').GetValue('')
    if ((Get-FileHash -LiteralPath $path).Hash -ne (Get-FileHash ./target/kiyo-source.dll).Hash) {throw 'DLL mismatch'}
    report 'installed'
 }
 try {
    Set-StressEffects
    $ai=New-Object byte[] 568
    $ai[0]=1
    if ($Baseline) {
      New-ItemProperty $k -Name AiV1 -PropertyType Binary -Value $ai -Force | Out-Null
      Measure-KiyoPhase base1 36 1
      Measure-KiyoPhase base3 48 3
    }
    $ai[4]=1; $ai[8]=100; $ai[16]=40; $ai[20]=60; $ai[24]=60; $ai[28]=60
    New-ItemProperty $k -Name AiV1 -PropertyType Binary -Value $ai -Force | Out-Null
    Measure-KiyoPhase ai1 36 1
    Measure-KiyoPhase ai3 48 3
 } finally {
    Set-ItemProperty $k EffectsV1 $base.EffectsV1
    if ($null -eq $base.AiV1) {Remove-ItemProperty $k AiV1 -ErrorAction SilentlyContinue}
    else { Set-ItemProperty $k AiV1 $base.AiV1 }
    $after=Get-ItemProperty $k
    report "restored $([Convert]::ToBase64String($after.EffectsV1) -eq [Convert]::ToBase64String($base.EffectsV1) -and [string]$after.AiV1 -eq [string]$base.AiV1) mode $($after.Output) cover $($after.CoverActive)"
 }
} catch {report "$_ $($_.ScriptStackTrace)";throw}
