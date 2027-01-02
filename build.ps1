[CmdletBinding()]
param([switch]$PruneOnly, [switch]$Offline)

$ErrorActionPreference = 'Stop'
$target = Join-Path $PSScriptRoot 'target'
$debugDir = Join-Path $target 'debug'
$current = Join-Path $debugDir 'my-devices.exe'

function Assert-BuildDirectory {
    foreach ($dir in @($target, $debugDir)) {
        if ((Test-Path -LiteralPath $dir) -and
            ((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected linked build directory: $dir"
        }
    }
}

function Remove-OldBuilds {
    Assert-BuildDirectory
    if (!(Test-Path -LiteralPath $current -PathType Leaf)) { return }
    $archives = Get-ChildItem -LiteralPath $debugDir -File -Filter 'my-devices-*.exe' |
        Where-Object {
            $_.Name -match '^my-devices-(?:[a-f0-9]{7}|before-[a-z]+-\d{14}|build-\d{17})\.exe$' -and
            !($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -and
            $_.VersionInfo.ProductName -eq 'my-devices'
        } | Sort-Object LastWriteTimeUtc, Name -Descending
    $count = 0
    $bytes = 0
    foreach ($file in ($archives | Select-Object -Skip 2)) {
        try {
            Remove-Item -LiteralPath $file.FullName
            $count++
            $bytes += $file.Length
        } catch [System.IO.IOException], [System.UnauthorizedAccessException] {
            Write-Warning "Kept busy build for the next cleanup: $($file.Name)"
        }
    }
    Write-Output ("Removed {0} old builds ({1:N1} MiB)." -f $count, ($bytes / 1MB))
}

if ($PruneOnly) { Remove-OldBuilds; return }
Assert-BuildDirectory
$archive = $null
$process = Get-Process -Id $PID
$priority = $process.PriorityClass
Push-Location $PSScriptRoot
try {
    $process.PriorityClass = 'BelowNormal'
    & (Join-Path $PSScriptRoot 'gamepad\prepare-drivers.ps1') -Offline:$Offline
    & (Join-Path $PSScriptRoot 'mic-tray\build-helper.ps1')
    & (Join-Path $PSScriptRoot 'xaml-styler\build-styler.ps1')
    if (Test-Path -LiteralPath $current) {
        $archive = Join-Path $debugDir ("my-devices-build-{0}.exe" -f (Get-Date -Format yyyyMMddHHmmssfff))
        Rename-Item -LiteralPath $current -NewName ([IO.Path]::GetFileName($archive))
    }
    $options = @('build', '--locked', '--features', 'gamepad/bundled-drivers', '-j', '1', '--target-dir', $target)
    if ($Offline) { $options += '--offline' }
    & cargo @options
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $current -PathType Leaf)) {
        throw 'Build failed'
    }
    # A no-op Cargo invocation may recreate the same binary from deps.
    if ($archive -and (Get-FileHash -LiteralPath $current).Hash -eq (Get-FileHash -LiteralPath $archive).Hash) {
        Remove-Item -LiteralPath $current
    }
} finally {
    Pop-Location
    $process.PriorityClass = $priority
    if ($archive -and !(Test-Path -LiteralPath $current) -and (Test-Path -LiteralPath $archive)) {
        Rename-Item -LiteralPath $archive -NewName 'my-devices.exe'
    }
}
Remove-OldBuilds
