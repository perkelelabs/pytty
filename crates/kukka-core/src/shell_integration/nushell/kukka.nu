# kukka shell integration for nushell, run with `nu --execute` after the user's config.
# Nushell emits OSC 133, OSC 7 and titles itself: turn them on and add user@host.
let kukka_features = ($env.KUKKA_SHELL_FEATURES? | default "marks,cwd,host,title" | split row ",")
hide-env -i KUKKA_SHELL_FEATURES KUKKA_SHELL_INTEGRATION_DIR
# Tells programs run from here (`kukka doctor`) that the integration is loaded.
$env.KUKKA_SHELL_INTEGRATION = "nu"
if "marks" in $kukka_features { $env.config.shell_integration.osc133 = true }
if "cwd" in $kukka_features { $env.config.shell_integration.osc7 = true }
if "title" in $kukka_features { $env.config.shell_integration.osc2 = true }
if "host" in $kukka_features {
    let kukka_host = (try { sys host | get hostname } catch { "" })
    let kukka_user = ($env.USER? | default ($env.USERNAME? | default ""))
    let kukka_report = $"\e]1337;RemoteHost=($kukka_user)@($kukka_host)\u{7}"
    $env.config.hooks.pre_prompt = ($env.config.hooks.pre_prompt? | default [] | append {|| print -n $kukka_report })
}
