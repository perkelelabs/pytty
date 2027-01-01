<#
.SYNOPSIS
Installs pytty with pytty-setup, checks and runs it, upgrades it under a running pytty,
uninstalls it and checks that everything is gone.

.DESCRIPTION
CI's packaging test (docs/windows.md#packaging), run as a normal user (per user, no
elevation):
1. Two sentinel entries go into the user PATH, one with a %variable%: setup must keep their
   text and the value's REG_EXPAND_SZ type.
2. The dialog, driven with task dialog messages: the welcome page is captured, Install
   clicked, the done page (waited for in setup's log) captured, Close clicked.
3. The files, the Start-menu shortcut (target and AppUserModelID), the toast registration,
   the "Open PyTTY here" verbs, the uninstall entry and the PATH entry must be there.
4. `pytty help` from the updated PATH must reach the console CLI in bin\, and build-info must
   name its version.
5. The full self-test against the app the shortcut points to, with the CLI found on PATH.
6. The Explorer verb's command line (`--cwd "<dir>\."`) must start the shell in that folder.
7. An upgrade while pytty runs: `--quiet` alone must refuse with exit code 4 and change
   nothing; with --close-running pytty closes and the files are replaced. A file setup did
   not install survives the swap.
8. The uninstall entry's QuietUninstallString: everything above must be gone, the user PATH
   exactly as in step 1, and the uninstaller must have deleted itself.
9. A quiet install into a folder with a space in its name, without the context menu, and
   its uninstall: the quoting of the registered commands.

.PARAMETER Setup
The pytty-setup-<version>-<arch>.exe to test.

.PARAMETER Out
Folder for setup's logs, the dialog captures and the self-test's log and screenshots.
#>
param(
    [Parameter(Mandatory)] [string] $Setup,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$Setup = (Resolve-Path $Setup).Path
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\pytty'
$app = Join-Path $installDir 'pytty.exe'
$binDir = Join-Path $installDir 'bin'
$files = 'pytty.exe', 'conpty.dll', 'OpenConsole.exe', 'bin\pytty.exe', 'pytty-setup.exe', 'LICENSE.txt', 'licenses.md', 'build-info'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'pytty.lnk'
$verbs = 'Directory\Background', 'Directory', 'Drive' |
    ForEach-Object { "HKCU:\Software\Classes\$_\shell\pytty" }
$aumidKey = 'HKCU:\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\pytty'

function Check([bool] $Ok, [string] $What) {
    if (-not $Ok) { throw "check failed: $What" }
    "ok: $What"
}

# Runs setup to the end. Start-Process joins the arguments with spaces: quote paths.
function Invoke-Setup([string] $Exe, [string[]] $Arguments, [string] $Log, [int] $Expect = 0) {
    $logPath = Join-Path $Out $Log
    $process = Start-Process $Exe -ArgumentList ($Arguments + "--log `"$logPath`"") -Wait -PassThru
    if ($process.ExitCode -ne $Expect) {
        Get-Content $logPath -ErrorAction Ignore
        throw "$(Split-Path $Exe -Leaf) $Arguments exited with $($process.ExitCode), expected $Expect"
    }
    "ok: $(Split-Path $Exe -Leaf) $Arguments exited with $Expect"
}

# The user PATH as stored: unexpanded, with its registry type.
function Get-UserPath {
    $key = Get-Item 'HKCU:\Environment'
    $text = $key.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
    [pscustomobject]@{ Text = $text; Kind = if ($null -ne $text) { $key.GetValueKind('Path') } }
}

function Wait-Until([scriptblock] $Condition, [string] $What, [int] $Seconds = 60) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Condition)) {
        if ((Get-Date) -gt $deadline) { throw "timed out waiting until $What" }
        Start-Sleep -Milliseconds 100
    }
}

# Setup logs each dialog page it shows ("page: Done"); returns the page's name. Get-Content
# reads a file another process is still writing.
function Wait-Page([string] $Log, [string] $Pattern) {
    $regex = [regex] "page: ($Pattern)"
    Wait-Until {
        $text = Get-Content $Log -Raw -ErrorAction Ignore
        $script:page = if ($text) { $regex.Matches($text) | Select-Object -Last 1 }
        $null -ne $script:page
    } "setup shows $Pattern"
    $script:page.Groups[1].Value
}

Add-Type -AssemblyName System.Drawing
Add-Type -Namespace PyTTYTest -Name Win32 -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindowW(string className, string title);
[DllImport("user32.dll")]
public static extern IntPtr SendMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
[DllImport("user32.dll")]
public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
[DllImport("user32.dll")]
public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
[DllImport("user32.dll")]
public static extern bool IsWindowVisible(IntPtr hwnd);
public struct RECT { public int Left, Top, Right, Bottom; }
'@
$TDM_CLICK_BUTTON = 0x466  # WM_USER + 102
$ID_INSTALL = 100          # apps/windows-installer/src/win/ui.rs ID_GO
$IDCLOSE = 8

function Save-Window([IntPtr] $Hwnd, [string] $Png) {
    $rect = New-Object PyTTYTest.Win32+RECT
    $null = [PyTTYTest.Win32]::GetWindowRect($Hwnd, [ref] $rect)
    $bitmap = [System.Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $hdc = $graphics.GetHdc()
    $null = [PyTTYTest.Win32]::PrintWindow($Hwnd, $hdc, 2)  # PW_RENDERFULLCONTENT
    $graphics.ReleaseHdc($hdc)
    $graphics.Dispose()
    $bitmap.Save($Png, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
}

$original = Get-UserPath
try {
    # 1. Sentinels.
    $sentinels = 'C:\pytty-test-sentinel;%USERPROFILE%\pytty-test-sentinel'
    $testPath = if ($original.Text) { "$($original.Text);$sentinels" } else { $sentinels }
    Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $testPath -Type ExpandString

    # 2. The dialog.
    $dialogLog = Join-Path $Out 'install.log'
    $dialog = Start-Process $Setup -ArgumentList "--log `"$dialogLog`"" -PassThru
    $null = $dialog.Handle
    Wait-Page $dialogLog 'Welcome' | Out-Null
    $hwnd = [IntPtr]::Zero
    Wait-Until {
        $script:hwnd = [PyTTYTest.Win32]::FindWindowW('#32770', 'pytty Setup')
        $script:hwnd -ne [IntPtr]::Zero -and [PyTTYTest.Win32]::IsWindowVisible($script:hwnd)
    } 'the setup window shows'
    Save-Window $hwnd (Join-Path $Out 'setup-welcome.png')
    $null = [PyTTYTest.Win32]::SendMessageW($hwnd, $TDM_CLICK_BUTTON, [IntPtr] $ID_INSTALL, [IntPtr]::Zero)
    $page = Wait-Page $dialogLog 'Done|Failed'
    Save-Window $hwnd (Join-Path $Out "setup-$($page.ToLower()).png")
    if ($page -ne 'Done') { Get-Content $dialogLog; throw 'the dialog install failed' }
    $null = [PyTTYTest.Win32]::SendMessageW($hwnd, $TDM_CLICK_BUTTON, [IntPtr] $IDCLOSE, [IntPtr]::Zero)
    Check ($dialog.WaitForExit(30000) -and $dialog.ExitCode -eq 0) "the dialog install exited with $($dialog.ExitCode)"

    # 3. What the install leaves.
    foreach ($file in $files) { Check (Test-Path (Join-Path $installDir $file)) "installed $file" }
    Check (Test-Path $shortcut) "Start-menu shortcut $shortcut"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    Check ($target -eq $app) "shortcut target $target"
    $folder = (New-Object -ComObject Shell.Application).Namespace((Split-Path $shortcut))
    $aumid = $folder.ParseName((Split-Path $shortcut -Leaf)).ExtendedProperty('System.AppUserModel.ID')
    Check ($aumid -eq 'PerkeleLabs.PyTTY') "shortcut AppUserModelID '$aumid'"
    $toast = Get-ItemProperty $aumidKey
    Check ($toast.DisplayName -eq 'pytty' -and $toast.IconUri -eq (Join-Path $env:LOCALAPPDATA 'pytty\pytty.png')) 'toast registration'
    foreach ($verb in $verbs) {
        $command = (Get-ItemProperty "$verb\command").'(default)'
        Check ($command -eq "`"$app`" --cwd `"%V\.`"") "$verb command $command"
    }
    $entry = Get-ItemProperty $uninstallKey
    Check ($entry.DisplayName -eq 'PyTTY' -and $entry.Publisher -eq 'Perkele Labs') 'uninstall entry name and publisher'
    Check ($entry.InstallLocation -eq $installDir -and $entry.DisplayIcon -eq "$app,0") 'uninstall entry location and icon'
    Check ($entry.UninstallString -eq "`"$installDir\pytty-setup.exe`" --uninstall") "UninstallString $($entry.UninstallString)"
    Check ($entry.EstimatedSize -gt 10000 -and $entry.NoModify -eq 1 -and $entry.NoRepair -eq 1) 'uninstall entry size and flags'
    $path = Get-UserPath
    Check ($path.Kind -eq 'ExpandString') "the user PATH is still REG_EXPAND_SZ ($($path.Kind))"
    Check ($path.Text -eq "$testPath;$binDir") "the user PATH is the old one plus $binDir"

    # 4. The console CLI from PATH, as a new shell would see it.
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
        [Environment]::GetEnvironmentVariable('Path', 'User')
    $cli = (Get-Command pytty).Source
    Check ($cli -eq (Join-Path $binDir 'pytty.exe')) "pytty on PATH is $cli"
    $help = pytty help
    Check ($LASTEXITCODE -eq 0 -and ($help -join "`n") -match 'set-badge') 'pytty help lists the CLI commands'
    $version = (pytty --version) -replace '^pytty '
    Check ((Get-Content (Join-Path $installDir 'build-info')) -contains "version = `"$version`"") "build-info names $version"

    # 5. The self-test against the app the shortcut starts; the CLI comes from PATH.
    & (Join-Path $PSScriptRoot '../scripts/self-test.ps1') -Exe $target -Cli 'pytty' -Out (Join-Path $Out 'self-test')

    # 6. "Open PyTTY here": the shell must start in the folder.
    $here = Join-Path ([IO.Path]::GetTempPath()) 'pytty-open-here'
    New-Item -ItemType Directory -Force $here | Out-Null
    $env:PYTTY_DEBUG_SCRIPT = "expect pytty-open-here>`nquit"
    & (Join-Path $PSScriptRoot '../scripts/run-logged.ps1') -Exe $target -Log (Join-Path $Out 'open-here.log') `
        -Arguments '--cwd', "`"$here\.`""
    Remove-Item Env:PYTTY_DEBUG_SCRIPT

    # 7. Upgrade over a running pytty (the smoke timer only ends it after two minutes).
    $env:PYTTY_SMOKE_EXIT_MS = '120000'
    $running = Start-Process $app -PassThru
    Remove-Item Env:PYTTY_SMOKE_EXIT_MS
    Wait-Until { $running.Refresh(); $running.HasExited -or $running.MainWindowHandle -ne [IntPtr]::Zero } 'pytty opens its window'
    Check (-not $running.HasExited) 'pytty runs'
    $stamp = (Get-Item $app).LastWriteTimeUtc
    $notes = Join-Path $installDir 'notes.txt'
    Set-Content $notes 'not from setup'
    Invoke-Setup $Setup @('--quiet', '--wait 0') 'upgrade-refused.log' -Expect 4
    Check (-not $running.HasExited) 'pytty still runs after the refused upgrade'
    Check ((Get-Item $app).LastWriteTimeUtc -eq $stamp) 'the refused upgrade left the files alone'
    Invoke-Setup $Setup @('--quiet', '--close-running') 'upgrade.log'
    Check ($running.WaitForExit(10000)) 'setup closed the running pytty'
    Check ((Get-Item $app).LastWriteTimeUtc -ne $stamp) 'the upgrade replaced pytty.exe'
    Check ((Get-Content $notes) -eq 'not from setup') 'a file setup did not install survived the swap'
    Remove-Item $notes
    Check ((Get-UserPath).Text -eq "$testPath;$binDir") 'the upgrade left the PATH alone'
    Check ((Get-ItemProperty "$($verbs[0])\command").'(default)' -eq "`"$app`" --cwd `"%V\.`"") 'the upgrade kept the context menu'

    # Nothing of the installed copy may still run, or uninstall would refuse.
    Get-Process pytty, OpenConsole -ErrorAction Ignore | Where-Object { $_.Path -like "$installDir*" } |
        ForEach-Object { if (-not $_.WaitForExit(10000)) { throw "$($_.Path) is still running" } }

    # 8. Uninstall the way Apps & features and winget do: the registered quiet command.
    $quiet = (Get-ItemProperty $uninstallKey).QuietUninstallString
    Check ($quiet -match '^"([^"]+)" (.+)$') "QuietUninstallString $quiet"
    Invoke-Setup $Matches[1] ($Matches[2] -split ' ') 'uninstall.log'
    Check (-not (Test-Path $installDir)) "removed $installDir"
    foreach ($key in @($uninstallKey, $aumidKey, 'HKCU:\Software\PyTTY') + $verbs) {
        Check (-not (Test-Path $key)) "removed $key"
    }
    Check (-not (Test-Path $shortcut)) 'removed the Start-menu shortcut'
    $path = Get-UserPath
    Check ($path.Text -eq $testPath -and $path.Kind -eq 'ExpandString') 'the user PATH is as before, sentinels and type included'
    Wait-Until { -not (Get-ChildItem $env:TEMP -Filter '.pytty-setup.*' -Force -ErrorAction Ignore) } 'the uninstaller has deleted itself' 15
    'ok: the uninstaller deleted itself'

    # 9. A folder with a space, no context menu.
    $customDir = Join-Path $env:LOCALAPPDATA 'pytty test\pytty'
    Invoke-Setup $Setup @('--quiet', '--no-context-menu', "--dir `"$customDir`"") 'custom-install.log'
    Check (Test-Path (Join-Path $customDir 'pytty.exe')) "installed into $customDir"
    Check ((Get-ItemProperty $uninstallKey).InstallLocation -eq $customDir) 'InstallLocation is the custom folder'
    foreach ($verb in $verbs) { Check (-not (Test-Path $verb)) "no $verb" }
    Check ((Get-UserPath).Text -eq "$testPath;$customDir\bin") 'the user PATH has the custom bin'
    $quiet = (Get-ItemProperty $uninstallKey).QuietUninstallString
    Check ($quiet -eq "`"$customDir\pytty-setup.exe`" --uninstall --quiet") "QuietUninstallString $quiet"
    $null = $quiet -match '^"([^"]+)" (.+)$'
    Invoke-Setup $Matches[1] ($Matches[2] -split ' ') 'custom-uninstall.log'
    Check (-not (Test-Path $customDir)) "removed $customDir"
    Check ((Get-UserPath).Text -eq $testPath) 'the user PATH is as before'
    Remove-Item (Split-Path $customDir) -ErrorAction Ignore
} finally {
    # Leave the user PATH as it was found.
    if ($null -eq $original.Text) {
        Remove-ItemProperty 'HKCU:\Environment' -Name Path -ErrorAction Ignore
    } else {
        Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $original.Text -Type $original.Kind
    }
}
