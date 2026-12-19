# pytty shell integration: zsh reads this file because pytty pointed ZDOTDIR here. Put
# ZDOTDIR back, run the user's own .zshenv, then (interactive shells only) load pytty's
# hooks. zsh goes on to read .zprofile, .zshrc and .zlogin from the user's ZDOTDIR.

if [[ -n "${PYTTY_ZSH_ZDOTDIR+set}" ]]; then
    builtin export ZDOTDIR="$PYTTY_ZSH_ZDOTDIR"
    builtin unset PYTTY_ZSH_ZDOTDIR
else
    builtin unset ZDOTDIR
fi

{
    builtin typeset _pytty_file="${ZDOTDIR-$HOME}/.zshenv"
    [[ ! -r "$_pytty_file" ]] || builtin source -- "$_pytty_file"
} always {
    if [[ -o interactive && -n "$PYTTY_SHELL_INTEGRATION_DIR" ]]; then
        _pytty_file="$PYTTY_SHELL_INTEGRATION_DIR/zsh/pytty-integration.zsh"
        [[ ! -r "$_pytty_file" ]] || builtin source -- "$_pytty_file"
    fi
    builtin unset _pytty_file
}
