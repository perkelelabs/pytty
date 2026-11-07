<#
.SYNOPSIS
Runs a PowerShell command in admin's logged-in desktop session of kukka-win-vm and waits.

.DESCRIPTION
An SSH session runs in session 0, where windows are never shown or drawn; the self-test needs
the interactive desktop, as on CI's runners. This registers a one-off scheduled task for the
logged-on user (interactive only), runs it, waits up to -TimeoutSec, then prints the command's
output and exits with its exit code. Used by apps/windows/scripts/vm.sh.

.PARAMETER Command
The pwsh command line, run in -WorkingDirectory.
#>
param(
    [Parameter(Mandatory)] [string] $Command,
    [string] $WorkingDirectory = 'C:\kukka',
    [int] $TimeoutSec = 1200
)
$ErrorActionPreference = 'Stop'
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$dir = "C:\kukka-vm\runs\$id"
New-Item -ItemType Directory -Force $dir | Out-Null
# The wrapper keeps the command's output and exit code where this session can read them.
@"
Set-Location '$WorkingDirectory'
`$code = 0
try {
    & { $Command } *>&1 | Out-File -Encoding utf8 '$dir\out.log'
    if (`$LASTEXITCODE) { `$code = `$LASTEXITCODE }
} catch {
    `$_ | Out-String | Out-File -Append -Encoding utf8 '$dir\out.log'
    `$code = 1
}
Set-Content '$dir\exit' `$code
"@ | Set-Content -Encoding utf8 "$dir\run.ps1"

$pwsh = (Get-Command pwsh -ErrorAction SilentlyContinue).Source
if (-not $pwsh) { $pwsh = (Get-Command powershell).Source }
$action = New-ScheduledTaskAction -Execute $pwsh -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $dir\run.ps1"
$principal = New-ScheduledTaskPrincipal -UserId admin -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Seconds $TimeoutSec) -AllowStartIfOnBatteries
Register-ScheduledTask -TaskName "kukka-$id" -Action $action -Principal $principal -Settings $settings -Force | Out-Null
try {
    Start-ScheduledTask -TaskName "kukka-$id"
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while (-not (Test-Path "$dir\exit") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 250 }
} finally {
    Unregister-ScheduledTask -TaskName "kukka-$id" -Confirm:$false
}
if (Test-Path "$dir\out.log") { Get-Content "$dir\out.log" }
if (-not (Test-Path "$dir\exit")) { Write-Error "timed out after $TimeoutSec s: $Command"; exit 124 }
exit [int](Get-Content "$dir\exit")
