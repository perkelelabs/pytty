# kukka shell integration: zsh reads this file because kukka pointed ZDOTDIR here. Put
# ZDOTDIR back, run the user's own .zshenv, then (interactive shells only) load kukka's
# hooks. zsh goes on to read .zprofile, .zshrc and .zlogin from the user's ZDOTDIR.

if [[ -n "${KUKKA_ZSH_ZDOTDIR+set}" ]]; then
    builtin export ZDOTDIR="$KUKKA_ZSH_ZDOTDIR"
    builtin unset KUKKA_ZSH_ZDOTDIR
else
    builtin unset ZDOTDIR
fi

{
    builtin typeset _kukka_file="${ZDOTDIR-$HOME}/.zshenv"
    [[ ! -r "$_kukka_file" ]] || builtin source -- "$_kukka_file"
} always {
    if [[ -o interactive && -n "$KUKKA_SHELL_INTEGRATION_DIR" ]]; then
        _kukka_file="$KUKKA_SHELL_INTEGRATION_DIR/zsh/kukka-integration.zsh"
        [[ ! -r "$_kukka_file" ]] || builtin source -- "$_kukka_file"
    fi
    builtin unset _kukka_file
}
