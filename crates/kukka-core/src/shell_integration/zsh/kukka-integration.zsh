# kukka shell integration for zsh: reports prompts and commands (OSC 133), the working
# directory (OSC 7, OSC 1337 CurrentDir), user@host (OSC 1337 RemoteHost) and a title.
# It never changes what the prompt shows: the marks are zero-width.

[[ -o interactive ]] || builtin return 0
(( ${+_kukka_features} )) && builtin return 0

builtin typeset -g _kukka_features=",${KUKKA_SHELL_FEATURES-marks,cwd,host,title},"
builtin typeset -g _kukka_status=0 _kukka_running=""
builtin unset KUKKA_SHELL_FEATURES KUKKA_SHELL_INTEGRATION_DIR
# Tells programs run from here (`kukka doctor`) that the integration is loaded.
builtin export KUKKA_SHELL_INTEGRATION=zsh

_kukka_has() { [[ $_kukka_features == *,$1,* ]] }

# Percent-encode a path for a file:// URL (bytewise, so UTF-8 survives).
_kukka_urlencode() {
    builtin emulate -L zsh
    builtin setopt extendedglob
    builtin local LC_ALL=C
    REPLY=${1//(#b)([^A-Za-z0-9\/._~-])/%${(l:2::0:)$(( [##16] #match ))}}
}

# First precmd hook: remember the command's exit status before other hooks change it.
_kukka_save_status() { _kukka_status=$? }

# Last precmd hook: report the finished command and where we are, then mark the prompt.
_kukka_precmd() {
    builtin emulate -L zsh
    if [[ -n $_kukka_running ]]; then
        _kukka_running=""
        _kukka_has marks && builtin print -rn -- $'\e]133;D;'$_kukka_status$'\a'
    fi
    if _kukka_has cwd; then
        _kukka_urlencode "$PWD"
        builtin print -rn -- $'\e]7;file://'$HOST$REPLY$'\a\e]1337;CurrentDir='$PWD$'\a'
    fi
    _kukka_has host && builtin print -rn -- $'\e]1337;RemoteHost='$USER@$HOST$'\a'
    _kukka_has title && builtin print -rn -- $'\e]2;'${(%):-%~}$'\a'
    if _kukka_has marks; then
        builtin print -rn -- $'\e]133;A\a'
        # The end of the prompt is where the command starts. Themes that rebuild PS1 on
        # every prompt (powerlevel10k, starship) did so in earlier hooks.
        [[ $PS1 == *$'\e]133;B\a'* ]] || PS1=$PS1$'%{\e]133;B\a%}'
        # A right prompt is marked so it is not read as part of the command line.
        if [[ -n $RPROMPT && $RPROMPT != *$'\e]133;P;k=r\a'* ]]; then
            RPROMPT=$'%{\e]133;P;k=r\a%}'$RPROMPT
        fi
    fi
}

_kukka_preexec() {
    builtin emulate -L zsh
    _kukka_running=1
    # Report the command line: a theme that redraws the prompt on Enter (powerlevel10k's
    # transient prompt) moves it away from where the screen reader looks for it.
    if _kukka_has marks; then
        _kukka_urlencode "$1"
        builtin print -rn -- $'\e]133;C;cmdline_url='$REPLY$'\a'
    fi
    _kukka_has title && builtin print -rn -- $'\e]2;'${1//[[:cntrl:]]/}$'\a'
}

# Install the hooks at the first prompt, after .zshrc, so they run around every theme's
# own hooks: saving the status first, marking the prompt last.
_kukka_install() {
    precmd_functions=(_kukka_save_status ${precmd_functions:#(_kukka_install|_kukka_save_status|_kukka_precmd)} _kukka_precmd)
    preexec_functions=(${preexec_functions:#_kukka_preexec} _kukka_preexec)
    _kukka_precmd
}
builtin typeset -ga precmd_functions preexec_functions
precmd_functions+=(_kukka_install)
