# Dot-sourced by the dashboard. Archive paths are never extracted directly.
function Read-DeviceSettings([string]$Archive) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        if ($zip.Entries.Count -gt 512) { throw 'Too many entries' }
        $data = @{}
        $total = 0L
        $id = '\{[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}\}'
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            $total += $entry.Length
            if ($entry.Length -gt 64MB -or $total -gt 256MB -or $data.ContainsKey($name)) { throw 'Invalid size or duplicate' }
            if ($name -notmatch "^(manifest\.json|covers/$id\.nv12|settings/(Akko/profiles\.json|tray-enabled|mic-tray-icon|fifine\.json|kiyo-profiles\.json|Kiyo/(profiles\.json|covers/$id\.(png|jpg|nv12))|gamepad/(config|lighting)\.json|Pulsar/((profiles/)?profile-[1-6]\.(bin|json)|(bindings/)?buttons-[1-6]\.json|(settings/)?buttons-0\.json|(settings/)?(default-stage|follow-dpi))))\z") { throw 'Unexpected archive entry' }
            $stream = $entry.Open()
            try {
                $bytes = [byte[]]::new($entry.Length)
                $i = 0
                while ($i -lt $bytes.Length) {
                    $count = $stream.Read($bytes,$i,$bytes.Length-$i)
                    if (!$count) { throw 'Truncated entry' }
                    $i += $count
                }
                if ($stream.ReadByte() -ne -1) { throw 'Entry too long' }
                $data[$name] = $bytes
            } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
    $utf = [Text.UTF8Encoding]::new($false,$true)
    $manifest = $utf.GetString($data['manifest.json']) | ConvertFrom-Json
    $data.Remove('manifest.json')
    if ($manifest.schema -ne 1 -or (!$data.Count -and !$manifest.virtualKiyo.psobject.Properties.Name) -or @($manifest.sha256.psobject.Properties).Count -ne $data.Count) { throw 'Invalid manifest' }
    $files = @{}
    $micIconSkipped = $false
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        foreach ($name in $data.Keys) {
            $bytes = $data[$name]
            $hash = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-','')
            if ($hash -ne $manifest.sha256.$name) { throw "Checksum mismatch $name" }
            # Accept older archives, but leave the retired keyboard's local copies untouched.
            if ($name -eq 'settings/Akko/profiles.json') { continue }
            if ($name -eq 'settings/mic-tray-icon') {
                if ($bytes.Length -gt 32) { throw 'Invalid microphone icon preference' }
                $pref = $utf.GetString($bytes).Trim()
                if ($pref -cin 'hide','hidden','0','false') {
                    # An archive must not disable a Windows privacy indicator.
                    $micIconSkipped = $true
                    continue
                }
                if ($pref -cnotin 'show','1','true') { throw 'Invalid microphone icon preference' }
                $bytes = $utf.GetBytes('show')
            }
            if ($name -match '\.json$') {
                $json = $utf.GetString($bytes) | ConvertFrom-Json
                if ($name -match 'gamepad/config' -and ($json.bindings.psobject.Properties.Value.type -contains 'command')) { throw 'Remove external program bindings before import' }
            }
            if (($name -match '\.nv12$' -and $bytes.Length -ne 3110400) -or
                ($name -match '\.bin$' -and $bytes.Length -ne 154) -or
                ($name -match 'default-stage$' -and ($bytes.Length -ne 1 -or $bytes[0] -gt 7)) -or
                ($name -match 'follow-dpi$' -and ($bytes.Length -ne 1 -or $bytes[0] -gt 1))) { throw "Invalid data $name" }
            $target = $name -replace '^settings/kiyo-profiles.json$','settings/Kiyo/profiles.json' -replace '^settings/Pulsar/(?=profile-)','settings/Pulsar/profiles/' -replace '^settings/Pulsar/(?=buttons-0)','settings/Pulsar/settings/' -replace '^settings/Pulsar/(?=buttons-[1-6])','settings/Pulsar/bindings/' -replace '^settings/Pulsar/(?=follow-|default-)','settings/Pulsar/settings/'
            if ($files.ContainsKey($target)) { throw 'Duplicate target' }
            $files[$target] = $bytes
        }
    } finally { $sha.Dispose() }
    $values = @{}
    foreach ($p in $manifest.virtualKiyo.psobject.Properties) {
        switch ($p.Name) {
            'Output' { $v=[int]$p.Value; if ($v -lt 0 -or $v -gt 15 -or ($v -band 3) -eq 3) { throw 'Invalid output' } }
            'CoverActive' { $v=[int]$p.Value; if ($v -notin 0,1) {throw 'Invalid switch'} }
            'Cover' {
                $v=[Convert]::FromBase64String($p.Value)
                if ($v.Length -ne 536 -or $v[534] -or $v[535]) {throw 'Invalid cover'}
                $guid=[guid]::new([byte[]]$v[0..15])
                if ($guid -ne [guid]::Empty -and !$files.ContainsKey("covers/{$guid}.nv12")) {throw 'Missing cover'}
            }
            'EffectsV1' { $v=[Convert]::FromBase64String($p.Value); if ($v.Length -ne 15000 -or [BitConverter]::ToUInt32($v,0) -ne 1) {throw 'Invalid effects'} }
            'AiV1' {
                $v=[Convert]::FromBase64String($p.Value)
                if ($v.Length -ne 568 -or $v[566] -or $v[567] -or [BitConverter]::ToUInt32($v,0) -ne 1) {throw 'Invalid AI settings'}
                $limits=1,3,100,16777215,100,100,100,60
                foreach ($i in 1..7) {
                    if ([BitConverter]::ToUInt32($v,4*$i) -gt $limits[$i]) {throw 'Invalid AI parameter'}
                }
                $guid=[guid]::new([byte[]]$v[32..47])
                if (($guid -ne [guid]::Empty -or $v[4] -eq 2) -and !$files.ContainsKey("covers/{$guid}.nv12")) {throw 'Missing AI background'}
            }
            default { throw 'Unexpected camera setting' }
        }
        $values[$p.Name]=$v
    }
    return @{Files=$files;Values=$values;MicIconSkipped=$micIconSkipped}
}

function Install-DeviceSettings($Bundle,[string]$Root,[string]$Camera,[string]$Key) {
    $undo = @{}
    $prior = @{}
    $reg = $null
    try {
        if ($Bundle.Values.Count) {
            $reg = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($Key,$true)
            if (!$reg) { throw 'Install Virtual Kiyo first' }
        }
        foreach ($name in $Bundle.Files.Keys) {
            $dest = $Root
            if ($name.StartsWith('covers/',[StringComparison]::OrdinalIgnoreCase)) { $dest=$Camera }
            $parts = $name.Split('/')
            foreach ($part in $parts[1..($parts.Length-1)]) {
                $dir=[IO.Directory]::CreateDirectory($dest)
                if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked directory'}
                $dest=Join-Path $dest $part
            }
            $bytes = $Bundle.Files[$name]
            $old=$null
            if ([IO.File]::Exists($dest)) {
                if ([IO.File]::GetAttributes($dest) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked file' }
                $old=[IO.File]::ReadAllBytes($dest)
                if ([Linq.Enumerable]::SequenceEqual($bytes,$old)) { continue }
                if ($name -match 'covers/') {throw 'Cover ID collision'}
            }
            $tmp="$dest.$([guid]::NewGuid()).tmp"
            try {
                [IO.File]::WriteAllBytes($tmp,$bytes)
                if ($name -match '^covers/') {
                    $acl=[Security.AccessControl.FileSecurity]::new()
                    $acl.SetSecurityDescriptorSddlForm('D:P(A;;GA;;;BA)(A;;GR;;;LS)(A;;GA;;;SY)')
                    Set-Acl -LiteralPath $tmp -AclObject $acl
                }
                if ($null -ne $old) { [IO.File]::Replace($tmp,$dest,[NullString]::Value) }
                else { [IO.File]::Move($tmp,$dest) }
                $undo[$dest]=$old
            } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
        }
        foreach ($name in 'EffectsV1','Output','Cover','AiV1','CoverActive') {
            if (!$Bundle.Values.ContainsKey($name)) {continue}
            $prior[$name]=$reg.GetValue($name)
            $reg.SetValue($name,$Bundle.Values[$name])
        }
    } catch {
        foreach ($name in $prior.Keys) {
            if ($null -eq $prior[$name]) { $reg.DeleteValue($name,$false) } else { $reg.SetValue($name,$prior[$name]) }
        }
        foreach ($dest in $undo.Keys) {
            if ($null -eq $undo[$dest]) { [IO.File]::Delete($dest) } else { [IO.File]::WriteAllBytes($dest,$undo[$dest]) }
        }
        throw
    } finally { if ($reg) { $reg.Dispose() } }
}
