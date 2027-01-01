# pytty shell integration for bash 4.4 and newer. pytty starts bash in POSIX mode with ENV
# pointing here, because POSIX mode reads only $ENV: this script leaves POSIX mode, runs
# the startup files bash would have run, then installs its hooks. It reports prompts and
# commands (OSC 133), the directory (OSC 7, OSC 1337 CurrentDir), user@host (OSC 1337
# RemoteHost) and a title, without changing what the prompt shows.

if [[ -n "${PYTTY_BASH_INJECT-}" ]]; then
    builtin declare _pytty_inject="$PYTTY_BASH_INJECT"
    builtin unset PYTTY_BASH_INJECT ENV
    builtin set +o posix
    if [[ -n "${PYTTY_BASH_UNEXPORT_HISTFILE-}" ]]; then
        builtin export -n HISTFILE
        builtin unset PYTTY_BASH_UNEXPORT_HISTFILE
    fi
    # The login shell can be bash only because the user cannot change it: a startup file then
    # starts zsh. Point ZDOTDIR at pytty's .zshenv while these files run, so that this zsh
    # loads the integration and puts ZDOTDIR back. Without that file, zsh would read no
    # startup file at all.
    builtin declare _pytty_zdotdir="$PYTTY_SHELL_INTEGRATION_DIR/zsh"
    if [[ -r "$_pytty_zdotdir/.zshenv" ]]; then
        if [[ -n "${ZDOTDIR+set}" ]]; then builtin export PYTTY_ZSH_ZDOTDIR="$ZDOTDIR"; fi
        builtin export ZDOTDIR="$_pytty_zdotdir"
    fi
    if [[ $_pytty_inject == *login* ]]; then
        if [[ -r /etc/profile ]]; then builtin source /etc/profile; fi
        for _pytty_rc in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
            if [[ -r $_pytty_rc ]]; then
                builtin source "$_pytty_rc"
                break
            fi
        done
    else
        if [[ -r /etc/bash.bashrc ]]; then builtin source /etc/bash.bashrc; fi
        if [[ -r $HOME/.bashrc ]]; then builtin source "$HOME/.bashrc"; fi
    fi
    # bash stays: put ZDOTDIR back, unless a startup file set its own.
    if [[ "${ZDOTDIR-}" == "$_pytty_zdotdir" ]]; then
        if [[ -n "${PYTTY_ZSH_ZDOTDIR+set}" ]]; then
            ZDOTDIR="$PYTTY_ZSH_ZDOTDIR"
        else
            builtin unset ZDOTDIR
        fi
    fi
    builtin unset _pytty_inject _pytty_rc _pytty_zdotdir PYTTY_ZSH_ZDOTDIR
fi

if [[ $- == *i* && -z "${_pytty_features-}" ]] &&
    (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then

_pytty_features=",${PYTTY_SHELL_FEATURES-marks,cwd,host,title},"
_pytty_status=0
_pytty_running=
builtin unset PYTTY_SHELL_FEATURES PYTTY_SHELL_INTEGRATION_DIR
# Tells programs run from here (`pytty doctor`) that the integration is loaded.
builtin export PYTTY_SHELL_INTEGRATION=bash

_pytty_has() { [[ $_pytty_features == *,$1,* ]]; }

# Percent-encode a path for a file:// URL (bytewise, so UTF-8 survives).
_pytty_urlencode() {
    builtin local LC_ALL=C s=$1 c i
    REPLY=
    for (( i = 0; i < ${#s}; i++ )); do
        c=${s:i:1}
        case $c in
            [A-Za-z0-9/._~-]) REPLY+=$c ;;
            *) builtin printf -v c '%%%02X' "'$c"; REPLY+=${c: -3} ;;
        esac
    done
}

# First PROMPT_COMMAND: the finished command's status and where we are. Keeps $? for the
# prompt commands after it.
_pytty_prompt_start() {
    _pytty_status=$?
    if [[ -n $_pytty_running ]]; then
        _pytty_running=
        _pytty_has marks && builtin printf '\e]133;D;%s\a' "$_pytty_status"
    fi
    if _pytty_has cwd; then
        _pytty_urlencode "$PWD"
        builtin printf '\e]7;file://%s%s\a\e]1337;CurrentDir=%s\a' "${HOSTNAME-}" "$REPLY" "$PWD"
    fi
    _pytty_has host && builtin printf '\e]1337;RemoteHost=%s@%s\a' "${USER-}" "${HOSTNAME-}"
    _pytty_has title && builtin printf '\e]2;%s\a' "${PWD/#${HOME-}/\~}"
    return "$_pytty_status"
}

# Last PROMPT_COMMAND: mark the prompt. Themes that rebuild PS1 every time (starship) did
# so before this runs.
_pytty_prompt_end() {
    if _pytty_has marks; then
        builtin printf '\e]133;A\a'
        [[ ${PS1-} == *'\e]133;B\a'* ]] || PS1=${PS1-}'\[\e]133;B\a\]'
        # PS0 is printed when a command starts; the subscript sets the running flag
        # without printing anything.
        [[ ${PS0-} == *_pytty_running* ]] || PS0=${PS0-}'${_pytty_ps0[_pytty_running=1]-}\e]133;C\a'
    fi
    return "$_pytty_status"
}

if [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=(_pytty_prompt_start "${PROMPT_COMMAND[@]}" _pytty_prompt_end)
else
    PROMPT_COMMAND=$'_pytty_prompt_start\n'"${PROMPT_COMMAND-}"$'\n_pytty_prompt_end'
fi

fi
