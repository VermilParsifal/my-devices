param([Parameter(Mandatory)][ValidateSet("Hide","Restore")][string]$Action)
$ErrorActionPreference="Stop"
$dev=@(Get-PnpDevice -PresentOnly | Where-Object InstanceId -like 'USB\VID_1532&PID_0E03&MI_00\*')
if($dev.Count -ne 1 -or $dev[0].Service -ne "usbvideo"){throw "Expected one USB Kiyo video interface"}
$id=$dev[0].InstanceId
$key="HKLM:\SYSTEM\CurrentControlSet\Enum\$id\Device Parameters"
$backup="HKLM:\SOFTWARE\my-devices\Virtual Kiyo\Backup\$id"
$names="SensorCameraMode","SkipCameraEnumeration"
function Restore-KiyoSettings {
    $state=Get-Item -LiteralPath $backup
    if($state.GetValue("Complete") -ne 1){throw "Missing Kiyo backup"}
    foreach($name in $names){
        $value=$state.GetValue($name)
        if($null -eq $value){
            if((Get-Item -LiteralPath $key).GetValueNames() -contains $name){Remove-ItemProperty -LiteralPath $key -Name $name}
        }else{New-ItemProperty -LiteralPath $key -Name $name -Value $value -PropertyType DWord -Force|Out-Null}
    }
    Write-Output "Reconnect Kiyo to the same USB port to apply the change."
}
if($Action -eq "Restore"){
    Restore-KiyoSettings
    New-ItemProperty -LiteralPath $backup -Name KeepVisible -Value 1 -PropertyType DWord -Force|Out-Null
    exit 0
}
if(!(Test-Path -LiteralPath $backup)){
    New-Item -Path $backup -Force|Out-Null
    $state=Get-Item -LiteralPath $key
    foreach($name in $names){
        if($state.GetValueNames() -contains $name){
            if($state.GetValueKind($name) -ne 'DWord'){throw "Unexpected parameter type"}
            New-ItemProperty -LiteralPath $backup -Name $name -Value $state.GetValue($name) -PropertyType DWord|Out-Null
        }
    }
    New-ItemProperty -LiteralPath $backup -Name Complete -Value 1 -PropertyType DWord|Out-Null
}
if((Get-Item -LiteralPath $backup).GetValue("Complete") -ne 1){throw "Incomplete Kiyo backup"}
try{
    New-ItemProperty -LiteralPath $backup -Name KeepVisible -Value 0 -PropertyType DWord -Force|Out-Null
    foreach($name in $names){New-ItemProperty -LiteralPath $key -Name $name -Value 1 -PropertyType DWord -Force|Out-Null}
    Write-Output "Reconnect Kiyo to the same USB port to apply the change."
}catch{Restore-KiyoSettings;throw}
