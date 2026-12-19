# pytty shell integration for PowerShell (pwsh 7 and Windows PowerShell 5.1), dot-sourced
# after the user's profile. Reports prompts and commands (OSC 133), the directory (OSC 7,
# OSC 1337 CurrentDir), user@host (OSC 1337 RemoteHost) and a title, wrapping the
# existing prompt without changing what it shows.

if ($Global:__PyTTYIntegration) { return }
$Global:__PyTTYIntegration = @{
    Features = ",$(if ($null -ne $env:PYTTY_SHELL_FEATURES) { $env:PYTTY_SHELL_FEATURES } else { 'marks,cwd,host,title' }),"
    Prompt = $function:prompt
    Running = $false
    Host = [System.Net.Dns]::GetHostName()
    User = if ($env:USER) { $env:USER } else { $env:USERNAME }
}
Remove-Item Env:PYTTY_SHELL_FEATURES, Env:PYTTY_SHELL_INTEGRATION_DIR -ErrorAction SilentlyContinue
# Tells programs run from here (`pytty doctor`) that the integration is loaded.
$env:PYTTY_SHELL_INTEGRATION = 'pwsh'

function Global:__PyTTYHas([string]$Feature) {
    $Global:__PyTTYIntegration.Features -like "*,$Feature,*"
}

function Global:prompt {
    # Read the status first; anything else would change it.
    $succeeded = $?
    $exitCode = $Global:LASTEXITCODE
    $state = $Global:__PyTTYIntegration
    $esc = [char]27
    $bel = [char]7
    $out = ''
    if ($state.Running) {
        $state.Running = $false
        if (__PyTTYHas 'marks') {
            $code = if ($succeeded) { 0 } elseif ($exitCode) { $exitCode } else { 1 }
            $out += "$esc]133;D;$code$bel"
        }
    }
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ((__PyTTYHas 'cwd') -and $location.Provider.Name -eq 'FileSystem') {
        $path = $location.ProviderPath
        $url = ([System.Uri]::new($path)).AbsolutePath
        $out += "$esc]7;file://$($state.Host)$url$bel$esc]1337;CurrentDir=$path$bel"
    }
    if (__PyTTYHas 'host') { $out += "$esc]1337;RemoteHost=$($state.User)@$($state.Host)$bel" }
    if (__PyTTYHas 'title') { $out += "$esc]2;$location$bel" }
    if (__PyTTYHas 'marks') { $out += "$esc]133;A$bel" }
    $Global:LASTEXITCODE = $exitCode
    $prompt = if ($state.Prompt) { & $state.Prompt } else { "PS $location> " }
    $Global:LASTEXITCODE = $exitCode
    if (__PyTTYHas 'marks') { $prompt = "$prompt$esc]133;B$bel" }
    $out + $prompt
}

# PSReadLine reads each command line through PSConsoleHostReadLine: mark where output starts.
if (Test-Path Function:\PSConsoleHostReadLine) {
    $Global:__PyTTYIntegration.ReadLine = $function:PSConsoleHostReadLine
    function Global:PSConsoleHostReadLine {
        $line = & $Global:__PyTTYIntegration.ReadLine
        $Global:__PyTTYIntegration.Running = $true
        if (__PyTTYHas 'marks') { [Console]::Write("$([char]27)]133;C$([char]7)") }
        if ((__PyTTYHas 'title') -and $line) { [Console]::Write("$([char]27)]2;$($line -replace '[\x00-\x1f]', '')$([char]7)") }
        $line
    }
}
