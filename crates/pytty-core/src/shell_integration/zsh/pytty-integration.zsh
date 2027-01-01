# pytty shell integration for zsh: reports prompts and commands (OSC 133), the working
# directory (OSC 7, OSC 1337 CurrentDir), user@host (OSC 1337 RemoteHost) and a title.
# It never changes what the prompt shows: the marks are zero-width.

[[ -o interactive ]] || builtin return 0
(( ${+_pytty_features} )) && builtin return 0

builtin typeset -g _pytty_features=",${PYTTY_SHELL_FEATURES-marks,cwd,host,title},"
builtin typeset -g _pytty_status=0 _pytty_running=""
builtin unset PYTTY_SHELL_FEATURES PYTTY_SHELL_INTEGRATION_DIR
# Tells programs run from here (`pytty doctor`) that the integration is loaded.
builtin export PYTTY_SHELL_INTEGRATION=zsh

_pytty_has() { [[ $_pytty_features == *,$1,* ]] }

# Percent-encode a path for a file:// URL (bytewise, so UTF-8 survives).
_pytty_urlencode() {
    builtin emulate -L zsh
    builtin setopt extendedglob
    builtin local LC_ALL=C
    REPLY=${1//(#b)([^A-Za-z0-9\/._~-])/%${(l:2::0:)$(( [##16] #match ))}}
}

# First precmd hook: remember the command's exit status before other hooks change it.
_pytty_save_status() { _pytty_status=$? }

# Last precmd hook: report the finished command and where we are, then mark the prompt.
_pytty_precmd() {
    builtin emulate -L zsh
    if [[ -n $_pytty_running ]]; then
        _pytty_running=""
        _pytty_has marks && builtin print -rn -- $'\e]133;D;'$_pytty_status$'\a'
    fi
    if _pytty_has cwd; then
        _pytty_urlencode "$PWD"
        builtin print -rn -- $'\e]7;file://'$HOST$REPLY$'\a\e]1337;CurrentDir='$PWD$'\a'
    fi
    _pytty_has host && builtin print -rn -- $'\e]1337;RemoteHost='$USER@$HOST$'\a'
    _pytty_has title && builtin print -rn -- $'\e]2;'${(%):-%~}$'\a'
    if _pytty_has marks; then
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

# The title of a command line: the typed line ($1), or the command of the job that it resumes
# (`fg`, `fg %1`, `%1`). $2 is the line with its aliases expanded.
_pytty_command_title() {
    builtin emulate -L zsh
    REPLY=$1
    builtin local spec=
    builtin local -a words
    words=(${(z)2})
    if [[ $words[1] == fg ]]; then
        words[1]=()
        spec=${words[1]:-%+}
    elif [[ $words[1] == %* ]]; then
        spec=$words[1]
    fi
    if [[ $spec == %* ]] && (( $#words < 2 )); then
        builtin zmodload zsh/parameter 2>/dev/null
        { REPLY=${jobtexts[$spec]:-$1} } 2>/dev/null
    fi
}

_pytty_preexec() {
    builtin emulate -L zsh
    _pytty_running=1
    # Report the command line: a theme that redraws the prompt on Enter (powerlevel10k's
    # transient prompt) moves it away from where the screen reader looks for it.
    if _pytty_has marks; then
        _pytty_urlencode "$1"
        builtin print -rn -- $'\e]133;C;cmdline_url='$REPLY$'\a'
    fi
    if _pytty_has title; then
        _pytty_command_title "$1" "$2"
        builtin print -rn -- $'\e]2;'${REPLY//[[:cntrl:]]/}$'\a'
    fi
}

# Install the hooks at the first prompt, after .zshrc, so they run around every theme's
# own hooks: saving the status first, marking the prompt last.
_pytty_install() {
    precmd_functions=(_pytty_save_status ${precmd_functions:#(_pytty_install|_pytty_save_status|_pytty_precmd)} _pytty_precmd)
    preexec_functions=(${preexec_functions:#_pytty_preexec} _pytty_preexec)
    _pytty_precmd
}
builtin typeset -ga precmd_functions preexec_functions
precmd_functions+=(_pytty_install)
