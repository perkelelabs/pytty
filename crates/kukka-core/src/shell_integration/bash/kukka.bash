# kukka shell integration for bash 4.4 and newer. kukka starts bash in POSIX mode with ENV
# pointing here, because POSIX mode reads only $ENV: this script leaves POSIX mode, runs
# the startup files bash would have run, then installs its hooks. It reports prompts and
# commands (OSC 133), the directory (OSC 7, OSC 1337 CurrentDir), user@host (OSC 1337
# RemoteHost) and a title, without changing what the prompt shows.

if [[ -n "${KUKKA_BASH_INJECT-}" ]]; then
    builtin declare _kukka_inject="$KUKKA_BASH_INJECT"
    builtin unset KUKKA_BASH_INJECT ENV
    builtin set +o posix
    if [[ -n "${KUKKA_BASH_UNEXPORT_HISTFILE-}" ]]; then
        builtin export -n HISTFILE
        builtin unset KUKKA_BASH_UNEXPORT_HISTFILE
    fi
    if [[ $_kukka_inject == *login* ]]; then
        if [[ -r /etc/profile ]]; then builtin source /etc/profile; fi
        for _kukka_rc in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
            if [[ -r $_kukka_rc ]]; then
                builtin source "$_kukka_rc"
                break
            fi
        done
    else
        if [[ -r /etc/bash.bashrc ]]; then builtin source /etc/bash.bashrc; fi
        if [[ -r $HOME/.bashrc ]]; then builtin source "$HOME/.bashrc"; fi
    fi
    builtin unset _kukka_inject _kukka_rc
fi

if [[ $- == *i* && -z "${_kukka_features-}" ]] &&
    (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then

_kukka_features=",${KUKKA_SHELL_FEATURES-marks,cwd,host,title},"
_kukka_status=0
_kukka_running=
builtin unset KUKKA_SHELL_FEATURES KUKKA_SHELL_INTEGRATION_DIR
# Tells programs run from here (`kukka doctor`) that the integration is loaded.
builtin export KUKKA_SHELL_INTEGRATION=bash

_kukka_has() { [[ $_kukka_features == *,$1,* ]]; }

# Percent-encode a path for a file:// URL (bytewise, so UTF-8 survives).
_kukka_urlencode() {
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
_kukka_prompt_start() {
    _kukka_status=$?
    if [[ -n $_kukka_running ]]; then
        _kukka_running=
        _kukka_has marks && builtin printf '\e]133;D;%s\a' "$_kukka_status"
    fi
    if _kukka_has cwd; then
        _kukka_urlencode "$PWD"
        builtin printf '\e]7;file://%s%s\a\e]1337;CurrentDir=%s\a' "${HOSTNAME-}" "$REPLY" "$PWD"
    fi
    _kukka_has host && builtin printf '\e]1337;RemoteHost=%s@%s\a' "${USER-}" "${HOSTNAME-}"
    _kukka_has title && builtin printf '\e]2;%s\a' "${PWD/#${HOME-}/\~}"
    return "$_kukka_status"
}

# Last PROMPT_COMMAND: mark the prompt. Themes that rebuild PS1 every time (starship) did
# so before this runs.
_kukka_prompt_end() {
    if _kukka_has marks; then
        builtin printf '\e]133;A\a'
        [[ ${PS1-} == *'\e]133;B\a'* ]] || PS1=${PS1-}'\[\e]133;B\a\]'
        # PS0 is printed when a command starts; the subscript sets the running flag
        # without printing anything.
        [[ ${PS0-} == *_kukka_running* ]] || PS0=${PS0-}'${_kukka_ps0[_kukka_running=1]-}\e]133;C\a'
    fi
    return "$_kukka_status"
}

if [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=(_kukka_prompt_start "${PROMPT_COMMAND[@]}" _kukka_prompt_end)
else
    PROMPT_COMMAND=$'_kukka_prompt_start\n'"${PROMPT_COMMAND-}"$'\n_kukka_prompt_end'
fi

fi
