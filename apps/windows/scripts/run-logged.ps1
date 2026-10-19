<#
.SYNOPSIS
Runs kukka.exe (with KUKKA_DEBUG_SCRIPT already set), saves its log and fails on a non-zero exit.

.DESCRIPTION
Works for the debug build (a console app) and the release build (a GUI app, which a shell
would not wait for): the process is started with stderr redirected to the log file, which a
GUI process writes to through its inherited handle, and waited for with a timeout.

.PARAMETER Arguments
Extra arguments for kukka.exe, such as --cwd.
#>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Log,
    [string[]] $Arguments = @(),
    [int] $TimeoutSeconds = 240
)
$ErrorActionPreference = 'Stop'

$start = @{
    FilePath               = $Exe
    PassThru               = $true
    NoNewWindow            = $true
    RedirectStandardError  = $Log
    RedirectStandardOutput = "$Log.stdout"
}
if ($Arguments) { $start.ArgumentList = $Arguments }
$process = Start-Process @start
# Without touching Handle first, ExitCode stays empty after the process exits.
$null = $process.Handle
$finished = $process.WaitForExit($TimeoutSeconds * 1000)
if (-not $finished) { $process.Kill($true) }
Get-Content $Log
if (-not $finished) { throw "kukka did not finish within $TimeoutSeconds s" }
if ($process.ExitCode -ne 0) { throw "kukka exited with $($process.ExitCode)" }
