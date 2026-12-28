$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
try {
    Add-Type -AssemblyName System.Windows.Forms
    $import=$env:MY_DEVICES_TRANSFER -eq 'import'
    if ($import) { $dlg=[Windows.Forms.OpenFileDialog]::new() }
    else {
        $dlg=[Windows.Forms.SaveFileDialog]::new()
        $dlg.FileName='my-devices-{0}.zip' -f (Get-Date -Format yyyyMMdd-HHmmss)
    }
    $dlg.Filter='my-devices (*.zip)|*.zip'
    $dlg.RestoreDirectory=$true
    if ($dlg.ShowDialog() -ne 'OK') {exit 0}
    $path=$dlg.FileName
    if (!$import) {
        if ([IO.File]::Exists($path)) { throw 'Выбери новое имя для архива.' }
        $saved=Export-DeviceSettings -Destination ([IO.Path]::GetDirectoryName($path)) -FileName ([IO.Path]::GetFileName($path))
        Write-Output "Настройки сохранены в $saved"
    } else {
        $bundle=Read-DeviceSettings $path
        $root=Join-Path $env:LOCALAPPDATA 'my-devices'
        $camera=Join-Path $env:ProgramFiles 'my-devices\Camera'
        $profiles='settings/Kiyo/profiles.json'
        if ($bundle.Files.ContainsKey($profiles) -and $env:MY_DEVICES_KIYO) {
            $rows=@([Text.Encoding]::UTF8.GetString($bundle.Files[$profiles]) | ConvertFrom-Json)
            $paths=@($rows.device | Sort-Object -Unique)
            if ($paths.Count -eq 1 -and $paths[0] -match 'vid_1532&pid_0e03&mi_00' -and $paths[0] -cne $env:MY_DEVICES_KIYO) {
                foreach ($row in $rows) { $row.device=$env:MY_DEVICES_KIYO }
                $bundle.Files[$profiles]=[Text.Encoding]::UTF8.GetBytes((ConvertTo-Json -InputObject $rows -Depth 20 -Compress))
            }
        }
        $warning="Заменить текущие настройки и назначения кнопок из архива? Используй только собственный архив. Перед заменой сохраним резервную копию. После импорта перезапусти my-devices."
        if ($bundle.MicIconSkipped) {
            if (!$bundle.Files.Count -and !$bundle.Values.Count) {
                Write-Output "В архиве только настройка скрытия системного значка микрофона. Изменений нет."
                exit 0
            }
            $warning += "`n`nВ архиве включено скрытие системного значка микрофона. На этом ПК его настройка останется без изменений."
        }
        if ([Windows.Forms.MessageBox]::Show($warning,'my-devices','YesNo','Warning','Button2') -ne 'Yes'){exit 0}
        $backup=Export-DeviceSettings -Destination (Join-Path $root 'backups') -AllowEmpty
        Install-DeviceSettings $bundle $root $camera 'SOFTWARE\my-devices\Virtual Kiyo'
        if (!$backup) {Write-Output "Настройки импортированы. Выйди через трей и запусти my-devices заново.";exit 0}
        Write-Output "Готово. Выйди через трей и запусти my-devices заново. Резервная копия сохранена в $backup"
    }
} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }
