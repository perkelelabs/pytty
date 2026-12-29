<#
.SYNOPSIS
Drives a pytty.exe through the self-test (PYTTY_DEBUG_SCRIPT) and saves its log and screenshots.

.DESCRIPTION
Used by CI against the debug build and against the installed release app (docs/windows.md, CI).
The script types into the default shell (pwsh with automatic shell integration):
- a command and its output, a split, the find bar and the Settings window;
- pane title bars (shown in split tabs): the pin button on the right pane's bar pins it
  (`pin_pane`), a new tab must show it too (focus moves into it and finds its `world`), the
  pin button unpins it into that tab, and a drag by its title bar moves it to the left of the
  tab's other pane (`move_pane`; that pane is then to its right);
- the app icon printed inline with OSC 1337 File, to see whether images survive ConPTY;
- `exit 3`, which must arrive as OSC 133 marks and CommandFinished(3);
- a badge set through the CLI over IPC (the pane comes from PYTTY_PANE);
- the sidebar: a second space with its own shell, a drag of the edge, a drag of the second
  space to the first place, and clicks on both rows (each must show its own terminal again);
- bells for 1.5 s (the visual bell fades in 200 ms), so one shot catches the badge and the flash.

.PARAMETER Exe
The pytty.exe to run: a debug build (console app) or the installed GUI app.

.PARAMETER Cli
What the shell inside pytty runs for the CLI: a console pytty.exe, or `pytty` from PATH.

.PARAMETER Out
Folder for pytty.log and the PNGs.
#>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Cli,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $Out | Out-Null
$shots = (Resolve-Path $Out).Path
# Single-quoted: pwsh must not expand the $ and ` the typed commands contain.
$script = @'
type echo ('hel' + 'lo')\n
expect hello
settle
shot SHOTS/pytty.png
type $p = Join-Path $env:LOCALAPPDATA 'pytty/pytty.png'; $b = [Convert]::ToBase64String([IO.File]::ReadAllBytes($p)); Write-Host -NoNewline ("`e]1337;File=inline=1;width=16;height=8:" + $b + "`a"); Write-Host ''; echo ('ima' + 'ge-done')\n
expect image-done
settle
shot SHOTS/pytty-image.png
expectlog mark PromptStart
type cd C:\\; pwsh -NoProfile -Command 'exit 3'\n
expectlog command finished: exit Some(3)
do split:right
type echo ('wor' + 'ld')\n
expect world
settle
shot SHOTS/pytty-split.png
bar pin
do new_tab
type echo ('tab' + 'two')\n
expect tabtwo
do focus_pane:right
expect world
settle
shot SHOTS/pytty-pinned.png
bar pin
bar move left
expectlog pane drop moved
do focus_pane:right
expect tabtwo
settle
shot SHOTS/pytty-moved.png
do focus_pane:left
type & $env:PYTTY_CLI set-badge CI; echo ('bad' + 'ge-set')\n
expect badge-set
type 1..30 | % { Write-Host -NoNewline ([char]7); Start-Sleep -Milliseconds 50 }; echo ('bel' + 'l-done')\n
expectlog rang the bell
shot SHOTS/pytty-badge-bell.png
expect bell-done
find world
settle
shot SHOTS/pytty-find.png
findclose
do toggle_sidebar
expectlog spaces [*1
sidebar new
expectlog , *2
type echo ('spa' + 'ce-two')\n
expect space-two
sidebar width 260
expectlog sidebar width 260
settle
shot SHOTS/pytty-sidebar.png
sidebar move 2 1
sidebar space 2
expect bell-done
sidebar space 1
expect space-two
settings
settle
shotsettings SHOTS/pytty-settings.png
quit
'@
$env:PYTTY_DEBUG_SCRIPT = $script.Replace('SHOTS', $shots)
# Read by the typed badge command; an environment variable, so paths need no escaping.
$env:PYTTY_CLI = $Cli
# Visual bell (the default is sound); nothing else differs from the defaults.
$env:PYTTY_CONFIG = Join-Path ([IO.Path]::GetTempPath()) 'pytty-self-test.toml'
Set-Content $env:PYTTY_CONFIG "[notifications]`nbell = `"visual`""

& (Join-Path $PSScriptRoot 'run-logged.ps1') -Exe $Exe -Log (Join-Path $shots 'pytty.log')
