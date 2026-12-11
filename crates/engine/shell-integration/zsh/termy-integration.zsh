# Termy shell integration for zsh: OSC 133 marks (A prompt, B input, C output, D;status done),
# OSC 7 working directory and window titles. It only adds hooks next to the user's own. The
# input mark ends PS1 once the prompt hook runs after the user's (it moves itself last); until
# then, and whenever a theme (p10k, starship, oh-my-zsh) rebuilt PS1 after it, zle-line-init
# sends it once the prompt is drawn.

builtin autoload -Uz add-zsh-hook add-zle-hook-widget

typeset -gi _termy_ran=0

_termy_osc7() {
    builtin emulate -L zsh -o no_multibyte
    local dir=$PWD out= c
    local -i i
    for (( i = 1; i <= $#dir; i++ )); do
        c=$dir[i]
        if [[ $c == [A-Za-z0-9/._~-] ]]; then
            out+=$c
        else
            out+=%${(l:2::0:)$(( [##16] #c ))}
        fi
    done
    builtin print -nr -- $'\e]7;file://'"${HOST}${out}"$'\a'
}

_termy_precmd() {
    local -i st=$?
    builtin emulate -L zsh
    if (( _termy_ran )); then
        builtin print -nr -- $'\e]133;D;'"$st"$'\a'
        _termy_ran=0
    fi
    [[ ${TERMY_SHELL_FEATURES-} == *cwd* ]] && _termy_osc7
    [[ ${TERMY_SHELL_FEATURES-} == *title* ]] && builtin print -nr -- $'\e]2;'"${(V)${(%):-%~}}"$'\a'
    builtin print -nr -- $'\e]133;A;cl=line\a'
    [[ $PS1 == *$'%{\e]133;B\a%}' ]] || PS1+=$'%{\e]133;B\a%}'
}

_termy_line_init() {
    [[ $PS1 == *$'%{\e]133;B\a%}' ]] || builtin print -nr -- $'\e]133;B\a'
}

# zle hooks can only be added once zle runs, after the user's files: on the first prompt.
_termy_deferred() {
    add-zsh-hook -d precmd _termy_deferred
    add-zle-hook-widget zle-line-init _termy_line_init
}

_termy_preexec() {
    builtin emulate -L zsh
    _termy_ran=1
    [[ ${TERMY_SHELL_FEATURES-} == *title* ]] && builtin print -nr -- $'\e]2;'"${(V)1[1,200]}"$'\a'
    builtin print -n -f '\e]133;C;cmdline=%q\a' -- "$1"
    # The prompt mark goes last, after anything the user's prompt hooks print.
    precmd_functions=(${precmd_functions:#_termy_precmd} _termy_precmd)
}

add-zsh-hook precmd _termy_precmd
add-zsh-hook preexec _termy_preexec
add-zsh-hook precmd _termy_deferred
