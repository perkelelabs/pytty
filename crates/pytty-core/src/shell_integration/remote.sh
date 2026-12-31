# Starts the shell of a session on another machine with pytty's integration. pytty runs this
# there with `/bin/sh`: the scripts come in the environment and are written to the state
# directory once. $1 is the shell (empty: the login shell), $2 is `login` for a login shell.
# Whatever fails here, the user still gets the shell.

if [ -n "${PYTTY_SI_CWD-}" ]; then
    # The directory can be gone, or on a machine that the user reached from this one.
    cd "$PYTTY_SI_CWD" 2>/dev/null || cd || :
fi

shell=
if [ -n "$1" ]; then shell=$(command -v "$1" 2>/dev/null); fi
if [ ! -x "$shell" ]; then shell=${SHELL-}; fi
if [ ! -x "$shell" ]; then shell=$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7); fi
if [ ! -x "$shell" ]; then shell=/bin/sh; fi

dir=${XDG_STATE_HOME:-$HOME/.local/state}/pytty/shell-integration/$PYTTY_SI_VERSION
# A file gets its name when it is complete, so another session never reads a part of it.
put() {
    [ -s "$dir/$1" ] || {
        mkdir -p "$dir/${1%/*}" && printf '%s' "$2" >"$dir/$1.$$" && mv -f "$dir/$1.$$" "$dir/$1"
    }
}
ready=
case ${shell##*/} in
    zsh)
        (
            umask 077
            put zsh/.zshenv "$PYTTY_SI_ZSHENV" && put zsh/pytty-integration.zsh "$PYTTY_SI_ZSH"
        ) 2>/dev/null && ready=zsh
        ;;
    bash)
        # The bash 3.2 of macOS is too old for the hooks. A startup file can start zsh, so the
        # files of zsh go too.
        "$shell" -c '((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404))' 2>/dev/null &&
            (
                umask 077
                put bash/pytty.bash "$PYTTY_SI_BASH" && put zsh/.zshenv "$PYTTY_SI_ZSHENV" &&
                    put zsh/pytty-integration.zsh "$PYTTY_SI_ZSH"
            ) 2>/dev/null && ready=bash
        ;;
esac
features=$PYTTY_SI_FEATURES
unset PYTTY_SI_START PYTTY_SI_CWD PYTTY_SI_VERSION PYTTY_SI_FEATURES
unset PYTTY_SI_ZSHENV PYTTY_SI_ZSH PYTTY_SI_BASH

if [ -n "$ready" ]; then
    export PYTTY_SHELL_INTEGRATION_DIR="$dir" PYTTY_SHELL_FEATURES="$features"
fi
case $ready in
    zsh)
        if [ -n "${ZDOTDIR+set}" ]; then export PYTTY_ZSH_ZDOTDIR="$ZDOTDIR"; fi
        export ZDOTDIR="$dir/zsh"
        ;;
    bash)
        export ENV="$dir/bash/pytty.bash" PYTTY_BASH_INJECT="${2:-1}"
        # POSIX mode would default HISTFILE to ~/.sh_history.
        if [ -z "${HISTFILE+set}" ]; then
            export HISTFILE="$HOME/.bash_history" PYTTY_BASH_UNEXPORT_HISTFILE=1
        fi
        exec "$shell" --posix
        ;;
esac
if [ -n "$2" ]; then exec "$shell" -l; fi
exec "$shell"
