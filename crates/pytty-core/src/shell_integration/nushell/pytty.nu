# pytty shell integration for nushell, run with `nu --execute` after the user's config.
# Nushell emits OSC 133, OSC 7 and titles itself: turn them on and add user@host.
let pytty_features = ($env.PYTTY_SHELL_FEATURES? | default "marks,cwd,host,title" | split row ",")
hide-env -i PYTTY_SHELL_FEATURES PYTTY_SHELL_INTEGRATION_DIR
# Tells programs run from here (`pytty doctor`) that the integration is loaded.
$env.PYTTY_SHELL_INTEGRATION = "nu"
if "marks" in $pytty_features { $env.config.shell_integration.osc133 = true }
if "cwd" in $pytty_features { $env.config.shell_integration.osc7 = true }
if "title" in $pytty_features { $env.config.shell_integration.osc2 = true }
# A right prompt is marked so it is not read as part of the command line.
if "marks" in $pytty_features and ($env.PROMPT_COMMAND_RIGHT? | is-not-empty) {
    let pytty_right = $env.PROMPT_COMMAND_RIGHT
    $env.PROMPT_COMMAND_RIGHT = if ($pytty_right | describe) == "closure" {
        {|| $"\e]133;P;k=r\u{7}(do $pytty_right)" }
    } else {
        {|| $"\e]133;P;k=r\u{7}($pytty_right)" }
    }
}
if "host" in $pytty_features {
    let pytty_host = (try { sys host | get hostname } catch { "" })
    let pytty_user = ($env.USER? | default ($env.USERNAME? | default ""))
    let pytty_report = $"\e]1337;RemoteHost=($pytty_user)@($pytty_host)\u{7}"
    $env.config.hooks.pre_prompt = ($env.config.hooks.pre_prompt? | default [] | append {|| print -n $pytty_report })
}
