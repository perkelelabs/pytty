# kukka shell integration for PowerShell (pwsh 7 and Windows PowerShell 5.1), dot-sourced
# after the user's profile. Reports prompts and commands (OSC 133), the directory (OSC 7,
# OSC 1337 CurrentDir), user@host (OSC 1337 RemoteHost) and a title, wrapping the
# existing prompt without changing what it shows.

if ($Global:__KukkaIntegration) { return }
$Global:__KukkaIntegration = @{
    Features = ",$(if ($null -ne $env:KUKKA_SHELL_FEATURES) { $env:KUKKA_SHELL_FEATURES } else { 'marks,cwd,host,title' }),"
    Prompt = $function:prompt
    Running = $false
    Host = [System.Net.Dns]::GetHostName()
    User = if ($env:USER) { $env:USER } else { $env:USERNAME }
}
Remove-Item Env:KUKKA_SHELL_FEATURES, Env:KUKKA_SHELL_INTEGRATION_DIR -ErrorAction SilentlyContinue
# Tells programs run from here (`kukka doctor`) that the integration is loaded.
$env:KUKKA_SHELL_INTEGRATION = 'pwsh'

function Global:__KukkaHas([string]$Feature) {
    $Global:__KukkaIntegration.Features -like "*,$Feature,*"
}

function Global:prompt {
    # Read the status first; anything else would change it.
    $succeeded = $?
    $exitCode = $Global:LASTEXITCODE
    $state = $Global:__KukkaIntegration
    $esc = [char]27
    $bel = [char]7
    $out = ''
    if ($state.Running) {
        $state.Running = $false
        if (__KukkaHas 'marks') {
            $code = if ($succeeded) { 0 } elseif ($exitCode) { $exitCode } else { 1 }
            $out += "$esc]133;D;$code$bel"
        }
    }
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ((__KukkaHas 'cwd') -and $location.Provider.Name -eq 'FileSystem') {
        $path = $location.ProviderPath
        $url = ([System.Uri]::new($path)).AbsolutePath
        $out += "$esc]7;file://$($state.Host)$url$bel$esc]1337;CurrentDir=$path$bel"
    }
    if (__KukkaHas 'host') { $out += "$esc]1337;RemoteHost=$($state.User)@$($state.Host)$bel" }
    if (__KukkaHas 'title') { $out += "$esc]2;$location$bel" }
    if (__KukkaHas 'marks') { $out += "$esc]133;A$bel" }
    $Global:LASTEXITCODE = $exitCode
    $prompt = if ($state.Prompt) { & $state.Prompt } else { "PS $location> " }
    $Global:LASTEXITCODE = $exitCode
    if (__KukkaHas 'marks') { $prompt = "$prompt$esc]133;B$bel" }
    $out + $prompt
}

# PSReadLine reads each command line through PSConsoleHostReadLine: mark where output starts.
if (Test-Path Function:\PSConsoleHostReadLine) {
    $Global:__KukkaIntegration.ReadLine = $function:PSConsoleHostReadLine
    function Global:PSConsoleHostReadLine {
        $line = & $Global:__KukkaIntegration.ReadLine
        $Global:__KukkaIntegration.Running = $true
        if (__KukkaHas 'marks') { [Console]::Write("$([char]27)]133;C$([char]7)") }
        if ((__KukkaHas 'title') -and $line) { [Console]::Write("$([char]27)]2;$($line -replace '[\x00-\x1f]', '')$([char]7)") }
        $line
    }
}
