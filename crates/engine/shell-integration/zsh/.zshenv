# Termy shell integration bootstrap for zsh. Termy points ZDOTDIR here; this file restores the
# user's ZDOTDIR, runs their .zshenv, and loads the integration into interactive shells. zsh
# then reads the user's .zprofile, .zshrc and .zlogin from their own ZDOTDIR as usual.

if [[ -n "${TERMY_ZDOTDIR+X}" ]]; then
    builtin export ZDOTDIR="$TERMY_ZDOTDIR"
    builtin unset TERMY_ZDOTDIR
else
    builtin unset ZDOTDIR
fi

typeset -g _termy_integration="${${(%):-%x}:A:h}/termy-integration.zsh"
{
    [[ -r "${ZDOTDIR-$HOME}/.zshenv" ]] && builtin source "${ZDOTDIR-$HOME}/.zshenv"
} always {
    if [[ -o interactive && -r "$_termy_integration" ]]; then
        builtin source "$_termy_integration"
    fi
    builtin unset _termy_integration
}
