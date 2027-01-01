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
8. --replace-running, two times, over a pytty with open panes that was started in the install
   folder: it runs on, its panes work and it opens new ones. Each old version stays whole.
   Then the failures, with the old pytty still there: in the middle (a locked shortcut), a
   shell in the install folder and an open file, also in the dialog. Each leaves the installed
   version as it was and says how to correct the problem. The uninstaller refuses while an old
   pytty runs. The next pytty removes the old versions. Then test-relaunch.ps1: the row
   "Relaunch to Update" and the relaunch.
9. The uninstall entry's QuietUninstallString, with one old version left: everything above
   must be gone, the user PATH exactly as in step 1, and the uninstaller must have deleted
   itself.
10. A quiet install into a folder with a space in its name, without the context menu, and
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

# The log of a setup run must contain each text.
function Check-Log([string] $Log, [string[]] $Texts) {
    $text = Get-Content (Join-Path $Out $Log) -Raw
    foreach ($part in $Texts) { Check ($text.Contains($part)) "$Log says '$part'" }
}

# A command of the running pytty, through the installed CLI.
function Invoke-Pytty([string[]] $Arguments) {
    $output = & (Join-Path $binDir 'pytty.exe') @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "pytty $Arguments exited with ${LASTEXITCODE}: $output" }
    $output -join "`n"
}

# Starts pytty in $WorkingDirectory; the smoke timer ends it after ten minutes at the latest.
function Start-Pytty([string] $WorkingDirectory) {
    $env:PYTTY_SMOKE_EXIT_MS = '600000'
    $process = Start-Process $app -WorkingDirectory $WorkingDirectory -PassThru
    Remove-Item Env:PYTTY_SMOKE_EXIT_MS
    Wait-Until { $process.Refresh(); $process.HasExited -or $process.MainWindowHandle -ne [IntPtr]::Zero } 'pytty opens its window'
    if ($process.HasExited) { throw "pytty exited with $($process.ExitCode)" }
    $process
}

# A new tab with cmd.exe; returns the id of its pane.
function New-Pane {
    $tab = Invoke-Pytty 'new-tab', '--', 'cmd.exe', '/d' | ConvertFrom-Json
    "$($tab.pane)"
}

# The pane runs a command and shows its result.
$script:sum = 41000
function Test-Pane([string] $Pane, [string] $What) {
    $script:sum += 1
    $want = "$script:sum"
    $null = Invoke-Pytty 'send-text', '--pane', $Pane, "set /a $($script:sum - 1000)+1000`r"
    Wait-Until { (Invoke-Pytty 'get-text', '--pane', $Pane) -match $want } "$What prints $want" 30
    "ok: $What works"
}

# The folders of old versions that setup keeps next to the install folder. The uninstaller also
# removes the folder above when it is empty.
function Get-OldVersion {
    Get-ChildItem (Split-Path $installDir) -Directory -Filter 'pytty.pytty-setup-*' -ErrorAction Ignore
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

# Clicks through the dialog: Install on the welcome page, Close on the last one, which must be
# $Page. Saves a picture of the two pages.
function Invoke-SetupDialog([string[]] $Arguments, [string] $Log, [string] $Page, [int] $Expect) {
    $logPath = Join-Path $Out $Log
    $dialog = Start-Process $Setup -ArgumentList ($Arguments + "--log `"$logPath`"") -PassThru
    $null = $dialog.Handle
    Wait-Page $logPath 'Welcome' | Out-Null
    $script:hwnd = [IntPtr]::Zero
    Wait-Until {
        $script:hwnd = [PyTTYTest.Win32]::FindWindowW('#32770', 'pytty Setup')
        $script:hwnd -ne [IntPtr]::Zero -and [PyTTYTest.Win32]::IsWindowVisible($script:hwnd)
    } 'the setup window shows'
    Save-Window $script:hwnd (Join-Path $Out 'setup-welcome.png')
    $null = [PyTTYTest.Win32]::SendMessageW($script:hwnd, $TDM_CLICK_BUTTON, [IntPtr] $ID_INSTALL, [IntPtr]::Zero)
    $shown = Wait-Page $logPath 'Done|Failed'
    Save-Window $script:hwnd (Join-Path $Out "setup-$($shown.ToLower()).png")
    $null = [PyTTYTest.Win32]::SendMessageW($script:hwnd, $TDM_CLICK_BUTTON, [IntPtr] $IDCLOSE, [IntPtr]::Zero)
    if ($shown -ne $Page) { Get-Content $logPath; throw "the dialog shows $shown, not $Page" }
    Check ($dialog.WaitForExit(30000) -and $dialog.ExitCode -eq $Expect) "the dialog exited with $($dialog.ExitCode) after the page $shown"
}

$original = Get-UserPath
try {
    # 1. Sentinels.
    $sentinels = 'C:\pytty-test-sentinel;%USERPROFILE%\pytty-test-sentinel'
    $testPath = if ($original.Text) { "$($original.Text);$sentinels" } else { $sentinels }
    Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $testPath -Type ExpandString

    # 2. The dialog.
    Invoke-SetupDialog @() 'install.log' -Page 'Done' -Expect 0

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

    # 8. Replace a pytty that runs. Started in the install folder, as by a double click on
    # pytty.exe: it must leave the folder, or the rename fails.
    $mine = Join-Path $binDir 'mine.txt'
    Set-Content $mine 'not from setup'
    $old = Start-Pytty $installDir
    $panes = @(New-Pane)
    Test-Pane $panes[0] 'a pane before the install'
    foreach ($round in 1, 2) {
        $stamp = (Get-Item $app).LastWriteTimeUtc
        Invoke-Setup $Setup @('--quiet', '--replace-running') "replace-$round.log"
        Check-Log "replace-$round.log" 'pytty still runs (', 'select Relaunch to Update in its window, or quit it and start it again'
        Check (-not $old.HasExited) "pytty still runs after install $round"
        Check ((Get-Item $app).LastWriteTimeUtc -ne $stamp) "install $round replaced pytty.exe"
        Check ((Get-Content $mine) -eq 'not from setup') "install $round kept the file of the user"
        $panes += New-Pane
        for ($i = 0; $i -lt $panes.Count; $i++) { Test-Pane $panes[$i] "pane $($i + 1) after install $round" }
        Check (@(Get-OldVersion).Count -eq $round) "$round old versions are there"
    }
    Check ((Get-UserPath).Text -eq "$testPath;$binDir") 'the installs left the PATH alone'

    # The failures. Each leaves the installed version, the registration and the old pytty.
    function Check-Unchanged([string] $What) {
        Check ((Get-Item $app).LastWriteTimeUtc -eq $stamp) "$What`: pytty.exe is as before"
        foreach ($file in $files) { if (-not (Test-Path (Join-Path $installDir $file))) { throw "$What`: no $file" } }
        Check ((Get-Content $mine) -eq 'not from setup') "$What`: the file of the user is there"
        Check ((Get-ItemProperty $uninstallKey).InstallLocation -eq $installDir) "$What`: the uninstall entry is there"
        Check ((Get-ItemProperty $aumidKey).DisplayName -eq 'pytty') "$What`: the toast registration is there"
        Check ((Get-UserPath).Text -eq "$testPath;$binDir") "$What`: the PATH is as before"
        Check (Test-Path $shortcut) "$What`: the shortcut is there"
        Check (@(Get-OldVersion).Count -eq 2) "$What`: no other folder is left"
        Check (-not $old.HasExited) "$What`: the old pytty runs"
        Test-Pane $panes[-1] "$What`: a pane of the old pytty"
        Check-Log "$What.log" 'The old version of pytty is still installed and works', 'To correct it: '
    }
    $stamp = (Get-Item $app).LastWriteTimeUtc
    $lock = [IO.File]::Open($shortcut, 'Open', 'Read', 'None')
    try { Invoke-Setup $Setup @('--quiet', '--replace-running') 'fail-middle.log' -Expect 1 } finally { $lock.Close() }
    Check-Log 'fail-middle.log' 'pytty.lnk', 'rolling back'
    Check-Unchanged 'fail-middle'

    $shell = Start-Process cmd.exe -ArgumentList '/d', '/k' -WorkingDirectory $installDir -WindowStyle Hidden -PassThru
    try { Invoke-Setup $Setup @('--quiet', '--replace-running') 'fail-shell.log' -Expect 1 } finally { $shell.Kill(); $shell.WaitForExit() }
    Check-Log 'fail-shell.log' "the folder $installDir (Windows error 32)", 'as its working directory', 'close the terminals and programs'
    Check-Unchanged 'fail-shell'

    $lock = [IO.File]::Open((Join-Path $installDir 'licenses.md'), 'Open', 'Read', 'ReadWrite, Delete')
    try { Invoke-Setup $Setup @('--quiet', '--replace-running') 'fail-file.log' -Expect 1 } finally { $lock.Close() }
    Check-Log 'fail-file.log' "the folder $installDir (Windows error 5)", 'These programs have a file in it open: '
    Check-Unchanged 'fail-file'

    # The same in the dialog, whose last page has the text (setup-failed.png).
    $lock = [IO.File]::Open((Join-Path $installDir 'licenses.md'), 'Open', 'Read', 'ReadWrite, Delete')
    try { Invoke-SetupDialog @('--replace-running') 'fail-dialog.log' -Page 'Failed' -Expect 1 } finally { $lock.Close() }
    Check-Unchanged 'fail-dialog'

    # A clean-up takes nothing from the old pytty, and the uninstaller refuses.
    Start-Process (Join-Path $installDir 'pytty-setup.exe') -ArgumentList '--quiet', '--clean-up' -Wait
    foreach ($dir in Get-OldVersion) {
        foreach ($file in $files) { if (-not (Test-Path (Join-Path $dir.FullName $file))) { throw "the clean-up took $file from $dir" } }
    }
    'ok: the clean-up left the old versions in use alone'
    Invoke-Setup (Join-Path $installDir 'pytty-setup.exe') @('--uninstall', '--quiet', '--wait 0') 'uninstall-refused.log' -Expect 4
    Check (Test-Path $app) 'the refused uninstall removed nothing'
    Test-Pane (New-Pane) 'a new pane of the old pytty after all that'

    # The next pytty removes them. Then one more install, whose old version the uninstaller gets.
    $old.Kill($true)
    $null = $old.WaitForExit(10000)
    $next = Start-Pytty $env:USERPROFILE
    Wait-Until { @(Get-OldVersion).Count -eq 0 } 'the next pytty removes the old versions' 30
    'ok: the next pytty removed the old versions'
    $next.Kill($true)
    $null = $next.WaitForExit(10000)

    # Relaunch to Update, with settings and state of its own.
    & (Join-Path $PSScriptRoot '../scripts/test-relaunch.ps1') -Package $installDir -Setup $Setup -Out (Join-Path $Out 'relaunch')
    $next = Start-Pytty $env:USERPROFILE
    Invoke-Setup $Setup @('--quiet', '--replace-running') 'replace-3.log'
    Check (@(Get-OldVersion).Count -eq 1) 'an old version is left for the uninstaller'
    $next.Kill($true)
    $null = $next.WaitForExit(10000)
    Remove-Item $mine

    # Nothing of the installed copy may still run, or uninstall would refuse.
    Get-Process pytty, OpenConsole -ErrorAction Ignore | Where-Object { $_.Path -like "$installDir*" } |
        ForEach-Object { if (-not $_.WaitForExit(10000)) { throw "$($_.Path) is still running" } }

    # 9. Uninstall the way Apps & features and winget do: the registered quiet command.
    $quiet = (Get-ItemProperty $uninstallKey).QuietUninstallString
    Check ($quiet -match '^"([^"]+)" (.+)$') "QuietUninstallString $quiet"
    Invoke-Setup $Matches[1] ($Matches[2] -split ' ') 'uninstall.log'
    Check (-not (Test-Path $installDir)) "removed $installDir"
    Check (@(Get-OldVersion).Count -eq 0) 'removed the old version'
    foreach ($key in @($uninstallKey, $aumidKey, 'HKCU:\Software\PyTTY') + $verbs) {
        Check (-not (Test-Path $key)) "removed $key"
    }
    Check (-not (Test-Path $shortcut)) 'removed the Start-menu shortcut'
    $path = Get-UserPath
    Check ($path.Text -eq $testPath -and $path.Kind -eq 'ExpandString') 'the user PATH is as before, sentinels and type included'
    Wait-Until { -not (Get-ChildItem $env:TEMP -Filter '.pytty-setup.*' -Force -ErrorAction Ignore) } 'the uninstaller has deleted itself' 15
    'ok: the uninstaller deleted itself'

    # 10. A folder with a space, no context menu.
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
