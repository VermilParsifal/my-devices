# Portable settings only. No logs, device backups or driver registrations.
[CmdletBinding()]
param([string]$Destination = (Join-Path $PSScriptRoot 'target\private-backups'), [string]$FileName, [switch]$AllowEmpty)
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess) { throw 'Run in 64-bit PowerShell.' }
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Join-Path $env:LOCALAPPDATA 'my-devices'
$camera = Join-Path $env:ProgramFiles 'my-devices\Camera'
$key = 'HKLM:\SOFTWARE\my-devices\Virtual Kiyo'
$items = [ordered]@{}
foreach ($name in 'tray-enabled','Akko/profiles.json','Kiyo/profiles.json','fifine.json','gamepad/config.json','gamepad/lighting.json','Pulsar/settings/default-stage','Pulsar/settings/follow-dpi') {
    $path = Join-Path $root $name
    if (!(Test-Path -LiteralPath $path)) {
        $path = Join-Path $root ($name.Replace('Kiyo/profiles.json','kiyo-profiles.json').Replace('Pulsar/settings/','Pulsar/'))
    }
    if (Test-Path -LiteralPath $path -PathType Leaf) { $items["settings/$name"] = $path }
}
$covers = Join-Path $root 'Kiyo/covers'
if (Test-Path -LiteralPath $covers) {
    foreach ($file in Get-ChildItem -LiteralPath $covers -File) {
        if ($file.Name -match '^\{[a-f0-9-]{36}\}\.(png|jpg|nv12)$') {
            $items["settings/Kiyo/covers/$($file.Name)"] = $file.FullName
        }
    }
}
foreach ($dir in 'Pulsar','Pulsar/profiles','Pulsar/settings','Pulsar/bindings'){
    $mouse = Join-Path $root $dir
    if (Test-Path -LiteralPath $mouse) {
        foreach ($file in Get-ChildItem -LiteralPath $mouse -File) {
            if ($file.Name -match '^(buttons-[0-6]\.json|profile-[1-6]\.(bin|json))$') {
                $category = if ($file.Name -eq 'buttons-0.json') {'settings'} elseif ($file.Name.StartsWith('buttons-')) {'bindings'} else {'profiles'}
                $items["settings/Pulsar/$category/$($file.Name)"] = $file.FullName
            }
        }
    }
}
if (Test-Path -LiteralPath $camera) {
    foreach ($file in Get-ChildItem -LiteralPath $camera -File -Filter '*.nv12') {
        if ($file.BaseName -match '^\{[a-f0-9-]{36}\}$') {
            $items["covers/$($file.Name)"] = $file.FullName
        }
    }
}

$output = [ordered]@{}
if (Test-Path -LiteralPath $key) {
    $reg = Get-Item -LiteralPath $key
    foreach ($name in 'Output','EffectsV1','Cover','CoverActive','AiV1') {
        $value = $reg.GetValue($name)
        if ($null -eq $value) { continue }
        if ($value -is [byte[]]) { $value = [Convert]::ToBase64String($value) }
        $output[$name] = $value
    }
}
# Retain only images used by a saved profile or the current output.
$used = @{}
if ($output.Cover) {
    $wire = [Convert]::FromBase64String($output.Cover)
    $used[([guid]::new([byte[]]$wire[0..15])).ToString('B')] = $true
}
if ($output.AiV1) {
    $ai = [Convert]::FromBase64String($output.AiV1)
    $used[([guid]::new([byte[]]$ai[32..47])).ToString('B')] = $true
}
if ($items['settings/Kiyo/profiles.json']) {
    foreach ($profile in (Get-Content -Raw -Encoding UTF8 -LiteralPath $items['settings/Kiyo/profiles.json'] | ConvertFrom-Json)) {
        if ($profile.cover.id.Count -eq 16) {
            $used[([guid]::new([byte[]]$profile.cover.id)).ToString('B')] = $true
        }
        if ($profile.ai.background.id.Count -eq 16) {
            $used[([guid]::new([byte[]]$profile.ai.background.id)).ToString('B')] = $true
        }
    }
}
foreach ($entry in @($items.Keys)) {
    if ($entry -match '(^|/)covers/' -and !$used.ContainsKey([IO.Path]::GetFileNameWithoutExtension($entry))) {
        $items.Remove($entry)
    }
}
foreach ($id in $used.Keys) {
    if ($id -eq [guid]::Empty.ToString('B')) { continue }
    if (!$items["covers/$id.nv12"] -or (Get-Item -LiteralPath $items["covers/$id.nv12"]).Length -ne 3110400) {
        throw "Missing Virtual Kiyo cover $id"
    }
}
if (!$items.Count -and !$output.Count) { if ($AllowEmpty) {return}; throw 'No settings found.' }
$dir = [IO.Directory]::CreateDirectory($Destination)
$archive = Join-Path $dir.FullName ('my-devices-{0}.zip' -f (Get-Date -Format yyyyMMdd-HHmmss-fff))
if ($FileName) { $archive = Join-Path $dir.FullName $FileName }
$tmp = "$archive.$([guid]::NewGuid()).partial"
$zip = [IO.Compression.ZipFile]::Open($tmp, [IO.Compression.ZipArchiveMode]::Create)
try {
try {
    $hashes = [ordered]@{}
    foreach ($entry in $items.Keys) {
        $path = $items[$entry]
        if ((Get-Item -LiteralPath $path).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Linked file: $path"
        }
        $hashes[$entry] = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$path,$entry,[IO.Compression.CompressionLevel]::Fastest)
    }
    $manifest = [ordered]@{ schema = 1; virtualKiyo = $output; sha256 = $hashes }
    $writer = [IO.StreamWriter]::new($zip.CreateEntry('manifest.json').Open())
    try { $writer.Write(($manifest | ConvertTo-Json -Depth 5)) } finally { $writer.Dispose() }
} finally { $zip.Dispose() }
$zip = [IO.Compression.ZipFile]::OpenRead($tmp)
try {
    foreach ($entry in $items.Keys) {
        $stream = $zip.GetEntry($entry).Open()
        try {
            if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $hashes[$entry]) {
                throw "Settings changed during export: $entry"
            }
        } finally { $stream.Dispose() }
    }
} finally { $zip.Dispose() }
[IO.File]::Move($tmp,$archive)
} finally {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp }
}
Write-Output $archive
