<#
.SYNOPSIS
Installs the MSI silently, checks and runs the installed kukka, uninstalls, checks it is gone.

.DESCRIPTION
CI's packaging test (docs/windows.md#packaging), run as a normal user (per-user MSI, no
elevation):
1. msiexec /i /qn; the files, the Start-menu shortcut (target and AppUserModelID), the toast
   registration, the "Open kukka here" verbs and the PATH entry must exist.
2. `kukka help` from the updated PATH must reach the console CLI in bin\.
3. The full self-test against the app the shortcut points to, with the CLI found on PATH.
4. The Explorer verb's command line (`--cwd "<dir>\."`) must start the shell in that folder.
5. msiexec /x /qn; all of the above must be gone again.

.PARAMETER Msi
The kukka-<version>-<arch>.msi to test.

.PARAMETER Out
Folder for msiexec logs and the self-test's log and screenshots.
#>
param(
    [Parameter(Mandatory)] [string] $Msi,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$Msi = (Resolve-Path $Msi).Path
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\kukka'
$app = Join-Path $installDir 'kukka.exe'
$files = @('kukka.exe', 'conpty.dll', 'OpenConsole.exe', 'bin\kukka.exe', 'LICENSE.txt', 'licenses.md') |
    ForEach-Object { Join-Path $installDir $_ }
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'kukka.lnk'
$verbs = 'Directory\Background', 'Directory', 'Drive' |
    ForEach-Object { "HKCU:\Software\Classes\$_\shell\kukka" }
$keys = @('HKCU:\Software\kukka', 'HKCU:\Software\Classes\AppUserModelId\Kukka.Terminal') + $verbs
$binDir = Join-Path $installDir 'bin'

function Check([bool] $Ok, [string] $What) {
    if (-not $Ok) { throw "check failed: $What" }
    "ok: $What"
}

function Msiexec([string] $Action, [string] $Log) {
    $arguments = "$Action `"$Msi`" /qn /norestart /l*v `"$(Join-Path $Out $Log)`""
    $process = Start-Process msiexec.exe -ArgumentList $arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        Get-Content (Join-Path $Out $Log) -Tail 40
        throw "msiexec $Action exited with $($process.ExitCode)"
    }
}

function UserPathEntries {
    ([Environment]::GetEnvironmentVariable('Path', 'User') -split ';') | ForEach-Object { $_.TrimEnd('\') }
}

# 1. Install.
Msiexec '/i' 'install.log'
foreach ($file in $files) { Check (Test-Path $file) "installed $file" }
foreach ($key in $keys) { Check (Test-Path $key) "registry key $key" }
Check (Test-Path $shortcut) "Start-menu shortcut $shortcut"
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
Check ($target -eq $app) "shortcut target $target"
$folder = (New-Object -ComObject Shell.Application).Namespace((Split-Path $shortcut))
$aumid = $folder.ParseName((Split-Path $shortcut -Leaf)).ExtendedProperty('System.AppUserModel.ID')
Check ($aumid -eq 'Kukka.Terminal') "shortcut AppUserModelID '$aumid'"
$command = (Get-ItemProperty "$($verbs[0])\command").'(default)'
Check ($command -eq "`"$app`" --cwd `"%V\.`"") "context menu command $command"
Check ((UserPathEntries) -contains $binDir) "user PATH contains $binDir"

# 2. The console CLI from PATH, as a new shell would see it.
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
    [Environment]::GetEnvironmentVariable('Path', 'User')
$cli = (Get-Command kukka).Source
Check ($cli -eq (Join-Path $binDir 'kukka.exe')) "kukka on PATH is $cli"
$help = kukka help
Check ($LASTEXITCODE -eq 0 -and ($help -join "`n") -match 'set-badge') 'kukka help lists the CLI commands'

# 3. The self-test against the app the shortcut starts; the CLI comes from PATH.
& (Join-Path $PSScriptRoot '../scripts/self-test.ps1') -Exe $target -Cli 'kukka' -Out (Join-Path $Out 'self-test')

# 4. "Open kukka here": the shell must start in the folder.
$here = Join-Path ([IO.Path]::GetTempPath()) 'kukka-open-here'
New-Item -ItemType Directory -Force $here | Out-Null
$env:KUKKA_DEBUG_SCRIPT = "expect kukka-open-here>`nquit"
& (Join-Path $PSScriptRoot '../scripts/run-logged.ps1') -Exe $target -Log (Join-Path $Out 'open-here.log') `
    -Arguments '--cwd', "`"$here\.`""
Remove-Item Env:KUKKA_DEBUG_SCRIPT

# Nothing of the installed copy may still run, or uninstall would leave files for a reboot.
Get-Process kukka, OpenConsole -ErrorAction Ignore | Where-Object { $_.Path -like "$installDir*" } |
    ForEach-Object { if (-not $_.WaitForExit(10000)) { throw "$($_.Path) is still running" } }

# 5. Uninstall.
Msiexec '/x' 'uninstall.log'
Check (-not (Test-Path $installDir)) "removed $installDir"
foreach ($key in $keys) { Check (-not (Test-Path $key)) "removed registry key $key" }
Check (-not (Test-Path $shortcut)) 'removed the Start-menu shortcut'
Check (-not ((UserPathEntries) -contains $binDir)) "user PATH no longer contains $binDir"
