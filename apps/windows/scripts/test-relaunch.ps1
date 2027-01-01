<#
.SYNOPSIS
Runs pytty, installs newer builds under it, and checks "Relaunch to Update".

.DESCRIPTION
The test of docs/windows.md#relaunch-to-update, for CI (test-install.ps1 runs it with the real
setup) and for a computer that somebody uses (`just windows test-relaunch`). One pytty with two
terminal windows, three tabs and the hotkey window:
1. A newer build in the install folder: each window shows the row, the old panes and a new pane
   work. Pictures of the row in a wide and a narrow window, with the config problem banner, and
   in the hotkey window.
2. "Dismiss" hides the row for this run, and the next build shows it again. With the check box
   it is saved, and the same build does not show the row again.
3. Cancel in the question about running programs keeps pytty and the programs.
4. A damaged new build: pytty says why it did not relaunch, and all stays.
5. The relaunch: the new pytty has the windows, the tabs, the directories and the hotkey window,
   and the folders of the old versions go.

The pyttys have their own settings, state and scripting pipe in a folder in %TEMP%. Their
windows open on the screen. They do not take the focus, and a dialog gives it back at once. Without -Setup, the script renames
folders as pytty-setup does and installs nothing. The only other change is the notification icon
in HKCU\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY, which each start of pytty writes. The
script puts it back. It does not start while another pytty runs. Works in Windows PowerShell 5.1
and in PowerShell 7.

.PARAMETER Package
A folder with the files of the package (package.sh, package.ps1 or an install folder).

.PARAMETER Out
Folder for the log and the pictures.

.PARAMETER Setup
Install with this pytty-setup-<version>-<arch>.exe. -Package is then the install folder of the
user, which the script uses and changes: only for CI.
#>
param(
    [Parameter(Mandatory)] [string] $Package,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Setup
)
$ErrorActionPreference = 'Stop'

if (Get-Process pytty -ErrorAction Ignore) { throw 'a pytty runs: quit it first. Nothing was started' }

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).ProviderPath
$Package = (Resolve-Path $Package).ProviderPath
if ($Setup) { $Setup = (Resolve-Path $Setup).ProviderPath }
$root = Join-Path ([IO.Path]::GetTempPath()) "pytty-relaunch-test-$PID"
$sync = Join-Path $root 'sync'
$state = Join-Path $root 'local\pytty'
foreach ($dir in $sync, "$root\local", "$root\roaming", "$root\one", "$root\two", "$root\three") {
    New-Item -ItemType Directory -Force $dir | Out-Null
}
# The long form, as the programs in the panes report it.
$root = (Get-Item $root).FullName
$app = if ($Setup) { $Package } else { Join-Path $root 'app\pytty' }
$exe = Join-Path $app 'pytty.exe'
$config = Join-Path $root 'config.toml'
$log = Join-Path $Out 'relaunch.log'
Remove-Item $log -ErrorAction Ignore

$goodConfig = @'
[terminal]
command = ["cmd.exe", "/d"]
[hotkey]
shortcut = ""
animation_ms = 0
hide_on_focus_loss = false
[notifications]
desktop = false
'@
# PowerShell 5.1 writes a BOM for UTF8.
function Set-Text([string] $Path, [string] $Text) { [IO.File]::WriteAllText($Path, $Text) }

function Check([bool] $Ok, [string] $What) {
    if (-not $Ok) { throw "check failed: $What" }
    Write-Host "ok: $What"
}

Add-Type -AssemblyName System.Drawing
Add-Type -Namespace PyTTYRelaunch -Name Win32 -MemberDefinition @'
public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
[DllImport("user32.dll")]
public static extern bool EnumWindows(EnumProc callback, IntPtr lparam);
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern int GetClassNameW(IntPtr hwnd, System.Text.StringBuilder name, int size);
[DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
[DllImport("user32.dll")]
public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
[DllImport("user32.dll")]
public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
[DllImport("user32.dll")]
public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
[DllImport("user32.dll")]
public static extern bool IsWindowVisible(IntPtr hwnd);
public struct RECT { public int Left, Top, Right, Bottom; }
public static IntPtr Dialog(uint process) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((hwnd, _) => {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        var name = new System.Text.StringBuilder(64);
        GetClassNameW(hwnd, name, 64);
        if (pid == process && IsWindowVisible(hwnd) && name.ToString() == "#32770") { found = hwnd; return false; }
        return true;
    }, IntPtr.Zero);
    return found;
}
// The windows of a process that are on the screen.
public static int Windows(uint process) {
    int count = 0;
    EnumWindows((hwnd, _) => {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        if (pid == process && IsWindowVisible(hwnd)) count++;
        return true;
    }, IntPtr.Zero);
    return count;
}
public static uint ForegroundProcess() {
    uint pid;
    GetWindowThreadProcessId(GetForegroundWindow(), out pid);
    return pid;
}
'@
$TDM_CLICK_BUTTON = 0x466  # WM_USER + 102
$ID_RELAUNCH = 100         # apps/windows/src/win/dialogs.rs ID_CLOSE
$IDCANCEL = 2
$IDOK = 1

# The process ids of the pyttys of this test, and whether one had the focus.
$script:ours = @()
$script:focus = @()
function Wait-Until([scriptblock] $Condition, [string] $What, [int] $Seconds = 30) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Condition)) {
        $front = [PyTTYRelaunch.Win32]::ForegroundProcess()
        if ($script:ours -contains $front -and $script:focus -notcontains $What) { $script:focus += $What }
        if ((Get-Date) -gt $deadline) { throw "timed out waiting until $What" }
        Start-Sleep -Milliseconds 50
    }
}

function Get-Log {
    $text = ''
    if (Test-Path $log) {
        $stream = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite, Delete')
        try { $text = (New-Object IO.StreamReader $stream).ReadToEnd() } finally { $stream.Close() }
    }
    $text
}

# Lets the script of pytty go on behind its step `waitfile <sync>\<name>`.
function Open-Gate([string] $Name) { Set-Text (Join-Path $sync $Name) '' }
# Waits for the step `update check` and the like: the log has each step before it runs.
function Wait-Step([string] $Text, [int] $Seconds = 30) { Wait-Until { (Get-Log).Contains($Text) } "the log says '$Text'" $Seconds }

# A command of the running pytty, through the CLI of the install folder.
function Invoke-Pytty([string[]] $Arguments) {
    $ErrorActionPreference = 'Continue'
    $output = & (Join-Path $app 'bin\pytty.exe') @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "pytty $Arguments exited with ${LASTEXITCODE}: $output" }
    $output -join "`n"
}

# The pane runs a command and shows its result.
$script:sum = 41000
function Test-Pane([string] $Pane, [string] $What) {
    $script:sum += 1
    $want = "$script:sum"
    $null = Invoke-Pytty 'send-text', '--pane', $Pane, "set /a $($script:sum - 1000)+1000`r"
    Wait-Until { (Invoke-Pytty 'get-text', '--pane', $Pane) -match $want } "$What prints $want"
    Write-Host "ok: $What works"
}

# The windows of `pytty list`. PowerShell 5.1 gives a JSON array as one object: take it apart.
function Get-Windows { Invoke-Pytty 'list', '--json' | ConvertFrom-Json | ForEach-Object { $_ } }

# The directory in the last prompt of cmd.exe in the pane: a restored pane also has old text, so
# run a command in it first.
function Get-PaneDirectory([string] $Pane) {
    $text = (Invoke-Pytty 'get-text', '--pane', $Pane) -replace "`r?`n"
    [regex]::Matches($text, '[A-Z]:\\(?:[^\\>]+\\)*([^\\>]*)>') | Select-Object -Last 1 | ForEach-Object { $_.Groups[1].Value }
}

# "tab directory, tab directory | ..." of each window in the order of the names.
function Get-Layout {
    $windows = @(foreach ($window in Get-Windows) {
            @(foreach ($tab in $window.tabs) { ($tab.panes | ForEach-Object { Get-PaneDirectory $_.id }) -join '+' }) -join ', '
        })
    ($windows | Sort-Object) -join ' | '
}

function Write-BuildInfo([string] $Dir, [string] $Version) {
    Set-Text (Join-Path $Dir 'build-info') "version = `"$Version`"`ndescribe = `"v$Version`"`nbuild = `"test`"`n"
}

# The folders of old versions next to the install folder.
function Get-OldVersion { Get-ChildItem (Split-Path $app) -Directory -Filter 'pytty.pytty-setup-*' }

# A newer build in the install folder, as setup puts it there (ADR 0045).
$script:number = 0
function Install-Build([string] $Version, [switch] $Damaged) {
    if ($Setup) {
        $process = Start-Process $Setup -ArgumentList '--quiet', '--replace-running', '--log', "`"$Out\relaunch-setup.log`"" -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "pytty-setup exited with $($process.ExitCode)" }
    } else {
        $script:number += 1
        $new = "$app.pytty-setup-new-$script:number"
        $old = "$app.pytty-setup-old-$script:number"
        Copy-Item $Package $new -Recurse
        Write-BuildInfo $new $Version
        if ($Damaged) { Set-Text (Join-Path $new 'pytty.exe') 'not a program' }
        # An antivirus program can have a file open for a moment.
        foreach ($move in @($app, $old), @($new, $app)) {
            Wait-Until { try { [IO.Directory]::Move($move[0], $move[1]); $true } catch { $script:why = $_; $false } } "Windows renames $($move[0]) ($script:why)" 10
        }
        Set-Text (Join-Path $old 'pytty-setup-done') ''
    }
    if ($Setup -and $Damaged) {
        Remove-Item $exe
        Set-Text $exe 'not a program'
    }
    Write-BuildInfo $app $Version
    Write-Host "ok: installed the build $Version under the running pytty"
}

function Save-Window([IntPtr] $Hwnd, [string] $Name) {
    $rect = New-Object PyTTYRelaunch.Win32+RECT
    $null = [PyTTYRelaunch.Win32]::GetWindowRect($Hwnd, [ref] $rect)
    $bitmap = New-Object System.Drawing.Bitmap ($rect.Right - $rect.Left), ($rect.Bottom - $rect.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $hdc = $graphics.GetHdc()
    $null = [PyTTYRelaunch.Win32]::PrintWindow($Hwnd, $hdc, 2)  # PW_RENDERFULLCONTENT
    $graphics.ReleaseHdc($hdc)
    $graphics.Dispose()
    $bitmap.Save((Join-Path $Out $Name), [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
}

# Answers the dialog of pytty with a button, and saves a picture of it.
function Invoke-Dialog([int] $Button, [string] $Name) {
    $script:dialog = [IntPtr]::Zero
    Wait-Until {
        $script:dialog = [PyTTYRelaunch.Win32]::Dialog($old.Id)
        $script:dialog -ne [IntPtr]::Zero
    } "pytty shows the dialog of $Name"
    Start-Sleep -Milliseconds 300
    Save-Window $script:dialog $Name
    $null = [PyTTYRelaunch.Win32]::PostMessageW($script:dialog, $TDM_CLICK_BUTTON, [IntPtr] $Button, [IntPtr]::Zero)
    Wait-Until { [PyTTYRelaunch.Win32]::Dialog($old.Id) -ne $script:dialog } 'the dialog closes'
}

# The names and times of the files of the user that pytty must not touch here.
function Get-UserFiles {
    if ($Setup) { return '' }
    $files = Get-ChildItem (Join-Path $env:LOCALAPPDATA 'pytty'), (Join-Path $env:APPDATA 'pytty') -Recurse -File -ErrorAction Ignore
    ($files | ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" }) -join "`n"
}

$first = @"
update none
waitfile $sync\installed-1
update check
update notice v99.0.1
settle
shot $Out\row.png
resize 480 420
settle
shot $Out\row-narrow.png
resize 820 420
settle
shot $Out\row-two-lines.png
waitfile $sync\problem
expectlog config:
settle
shot $Out\row-and-banner-two-lines.png
resize 480 420
settle
shot $Out\row-and-banner-narrow.png
resize 1200 600
settle
shot $Out\row-and-banner.png
waitfile $sync\no-problem
update dismiss
update none
waitfile $sync\installed-2
update check
update notice v99.0.2
update decline
settle
shot $Out\declined.png
update dismiss
update none
waitfile $sync\installed-2-again
update check
waitfile $sync\declined-checked
update none
waitfile $sync\installed-3
update check
update notice v99.0.3
waitfile $sync\cancel
update relaunch
update notice v99.0.3
waitfile $sync\installed-4
update check
update notice v99.0.4
update relaunch
expectlog relaunch failed
update notice v99.0.4
waitfile $sync\installed-5
update check
update notice v99.0.5
settle
shot $Out\row-light.png
waitfile $sync\relaunch
update relaunch
update relaunch
waitfile $sync\never
"@
$second = @"
update none
settle
shot $Out\restored.png
waitfile $sync\end
quit
"@

$aumidKey = 'HKCU:\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY'
$toast = Get-ItemProperty $aumidKey -ErrorAction Ignore
$userFiles = Get-UserFiles
$old = $null
$new = $null
$socket = $env:PYTTY_SOCKET
try {
    if (-not $Setup) { Copy-Item $Package $app -Recurse }
    Set-Text $config $goodConfig
    $env:PYTTY_SOCKET = "\\.\pipe\pytty-relaunch-test-$PID"

    # The new pytty of the relaunch gets this environment from the old one.
    $start = New-Object Diagnostics.ProcessStartInfo $exe
    $start.UseShellExecute = $false
    $start.WorkingDirectory = Join-Path $root 'one'
    foreach ($pair in @{
            LOCALAPPDATA            = Join-Path $root 'local'
            APPDATA                 = Join-Path $root 'roaming'
            PYTTY_CONFIG            = $config
            PYTTY_SOCKET            = $env:PYTTY_SOCKET
            PYTTY_DEBUG_SCRIPT      = $first
            PYTTY_DEBUG_SCRIPT_2    = $second
            PYTTY_DEBUG_LOG         = $log
            PYTTY_DEBUG_NO_ACTIVATE = '1'
            # Ends each of the two after this time, also when this script stops halfway.
            PYTTY_SMOKE_EXIT_MS     = '420000'
        }.GetEnumerator()) { $start.EnvironmentVariables[$pair.Key] = $pair.Value }
    $start.Arguments = "--cwd `"$root\one`""
    $old = [Diagnostics.Process]::Start($start)
    $null = $old.Handle
    $script:ours += $old.Id
    Wait-Step 'debug script: update none'
    Check (-not $old.HasExited) 'pytty runs'

    # The isolation, before anything else.
    Check (Test-Path (Join-Path $state 'pytty.png')) 'pytty uses the state folder of the test'
    Check ((Get-UserFiles) -eq $userFiles) 'the files of the user are as before'
    $windows = @(Get-Windows)
    Check ($windows.Count -eq 1) 'pytty answers on the pipe of the test, with one window'

    # Two more tabs, one in a second window, and the hotkey window.
    $one = "$($windows[0].tabs[0].panes[0].id)"
    $two = "$((Invoke-Pytty 'new-tab', '--pane', $one, '--cwd', "$root\two" | ConvertFrom-Json).pane)"
    $three = "$((Invoke-Pytty 'new-window', '--cwd', "$root\three" | ConvertFrom-Json).pane)"
    $null = Invoke-Pytty 'toggle-hotkey-window'
    foreach ($pane in $one, $two, $three) { Test-Pane $pane "pane $pane" }

    # 1. The row, in each window.
    Install-Build '99.0.1'
    Open-Gate 'installed-1'
    Wait-Step "waitfile $sync\problem"
    Check $true 'each window shows the row'
    Test-Pane $one 'an old pane after the install'
    $four = "$((Invoke-Pytty 'new-tab', '--pane', $two, '--cwd', "$root\three" | ConvertFrom-Json).pane)"
    Test-Pane $four 'a new pane of the old pytty after the install'
    $null = Invoke-Pytty 'send-text', '--pane', $four, "exit`r"
    Set-Text $config "$goodConfig`n[window]`nno_such_setting = 1`n"
    Open-Gate 'problem'
    Wait-Step "waitfile $sync\no-problem"
    Set-Text $config $goodConfig
    Open-Gate 'no-problem'

    # 2. Dismiss, and Dismiss with the check box.
    Wait-Step "waitfile $sync\installed-2"
    Check (-not (Test-Path (Join-Path $state 'update-declined'))) 'Dismiss hides the row, and saves nothing'
    Install-Build '99.0.2'
    Open-Gate 'installed-2'
    Wait-Step "waitfile $sync\installed-2-again"
    Check (Test-Path (Join-Path $state 'update-declined')) 'the next build shows the row, and the check box saves its dismiss'
    Install-Build '99.0.2'
    Open-Gate 'installed-2-again'
    Wait-Step "waitfile $sync\declined-checked"
    Start-Sleep -Seconds 3
    Open-Gate 'declined-checked'
    Wait-Step "waitfile $sync\installed-3"
    Check $true 'the same build does not show the row again'
    Install-Build '99.0.3'
    Open-Gate 'installed-3'
    Wait-Step "waitfile $sync\cancel"

    # 3. Cancel.
    $null = Invoke-Pytty 'send-text', '--pane', $one, "ping -t 127.0.0.1`r"
    Wait-Until { (Invoke-Pytty 'get-text', '--pane', $one) -match 'TTL=' } 'ping runs'
    Open-Gate 'cancel'
    Invoke-Dialog $IDCANCEL 'question.png'
    Wait-Step "waitfile $sync\installed-4"
    $before = (Invoke-Pytty 'get-text', '--pane', $one).Length
    Wait-Until { (Invoke-Pytty 'get-text', '--pane', $one).Length -ne $before } 'the program prints more after Cancel'
    Check (-not $old.HasExited) 'Cancel keeps pytty and its programs'
    $layout = Get-Layout
    $shown = [PyTTYRelaunch.Win32]::Windows($old.Id)
    Check ($shown -eq 3) "three windows are on the screen before the relaunch: $layout"

    # 4. A new build that is not complete, and then a good one.
    Install-Build '99.0.4' -Damaged
    Open-Gate 'installed-4'
    Invoke-Dialog $ID_RELAUNCH 'question-2.png'
    Invoke-Dialog $IDOK 'did-not-relaunch.png'
    Wait-Step "waitfile $sync\installed-5"
    Check (-not $old.HasExited -and (Get-Layout) -eq $layout) 'after a start that failed, the windows stay'
    Check ((Get-Log).Contains('To correct it: ')) 'pytty says how to correct it'
    Test-Pane $two 'a pane after the start that failed'
    Install-Build '99.0.5'
    Set-Text $config "$goodConfig`n[theme]`nappearance = `"light`"`n"
    Open-Gate 'installed-5'
    Wait-Step "waitfile $sync\relaunch"

    # 5. The relaunch. The second click of the script, while the new build starts, does nothing.
    Open-Gate 'relaunch'
    Invoke-Dialog $ID_RELAUNCH 'question-3.png'
    Wait-Until { $old.HasExited } 'the old pytty ends'
    Check ($old.ExitCode -eq 0) 'the old pytty ended with 0'
    Wait-Step "waitfile $sync\end"
    $ids = [regex]::Matches((Get-Log), '(?m)^pytty (\d+): ') | ForEach-Object { [int] $_.Groups[1].Value } | Select-Object -Unique
    Check (@($ids).Count -eq 2) 'one new pytty started'
    $new = Get-Process -Id ($ids | Where-Object { $_ -ne $old.Id })
    $null = $new.Handle
    $script:ours += $new.Id
    Check ($new.Path -eq $exe) 'it runs from the install folder'
    foreach ($pane in @(Get-Windows).tabs.panes) { Test-Pane "$($pane.id)" "the new pane $($pane.id)" }
    Check ((Get-Layout) -eq $layout) "the new pytty has the same windows, tabs and directories: $(Get-Layout)"
    Wait-Until { [PyTTYRelaunch.Win32]::Windows($new.Id) -eq $shown } 'the three windows are on the screen, also the hotkey window'
    Wait-Until { @(Get-OldVersion).Count -eq 0 } 'the folders of the old versions go' 90
    Check $true 'the folders of the old versions are gone'
    Open-Gate 'end'
    Wait-Until { $new.HasExited } 'the new pytty ends'
    Check ($new.ExitCode -eq 0) 'each step of the two scripts is good'
    Check ((Get-UserFiles) -eq $userFiles) 'the files of the user are still as before'
    if ($script:focus) { Write-Host "note: a window of the test had the focus for a moment: $($script:focus -join '; ')" }
} catch {
    Get-Content $log -ErrorAction Ignore | Select-Object -Last 40 | Out-Host
    throw
} finally {
    $env:PYTTY_SOCKET = $socket
    # Only the processes of this test: their panes end with them.
    foreach ($process in $old, $new) { if ($process -and -not $process.HasExited) { $process.Kill() } }
    if ($toast) {
        Set-ItemProperty $aumidKey -Name IconUri -Value $toast.IconUri
        Set-ItemProperty $aumidKey -Name DisplayName -Value $toast.DisplayName
    } else { Remove-Item $aumidKey -ErrorAction Ignore }
    for ($i = 0; (Test-Path $root) -and $i -lt 20; $i++) {
        Remove-Item $root -Recurse -Force -ErrorAction Ignore
        Start-Sleep -Milliseconds 500
    }
    if (Test-Path $root) { Write-Warning "cannot remove $root" }
}
