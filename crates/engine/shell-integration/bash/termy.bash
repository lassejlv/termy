# Termy shell integration for bash 3.2+: OSC 133 marks (A prompt, B input, C output, D;status
# done), OSC 7 working directory and window titles.
#
# Termy starts bash with --posix and ENV pointing here, the one file an interactive bash reads
# without touching the user's dotfiles. It first restores normal startup: posix mode off, then
# the files bash itself would have read (login: /etc/profile and the first of ~/.bash_profile,
# ~/.bash_login, ~/.profile; otherwise /etc/bash.bashrc and ~/.bashrc). The hooks go after the
# user's PROMPT_COMMAND, which keeps working, and read the exit status before it runs.

if [ -n "${TERMY_BASH_INJECT-}" ]; then
    builtin set +o posix
    __termy_inject=$TERMY_BASH_INJECT
    builtin unset TERMY_BASH_INJECT ENV
    if [[ $__termy_inject == *login* ]]; then
        [ -r /etc/profile ] && builtin source /etc/profile
        for __termy_rc in ~/.bash_profile ~/.bash_login ~/.profile; do
            if [ -r "$__termy_rc" ]; then
                builtin source "$__termy_rc"
                break
            fi
        done
    else
        [ -r /etc/bash.bashrc ] && builtin source /etc/bash.bashrc
        [ -r ~/.bashrc ] && builtin source ~/.bashrc
    fi
    builtin unset __termy_inject __termy_rc
fi

if [[ $- == *i* && -z ${__termy_installed-} ]]; then
    __termy_installed=1
    __termy_ran=0
    __termy_status=0
    __termy_ps1=

    __termy_save_status() {
        __termy_status=$?
        __termy_at_prompt=0
        return $__termy_status
    }

    __termy_osc7() {
        local LC_ALL=C dir=$PWD out= c n i
        for (( i = 0; i < ${#dir}; i++ )); do
            c=${dir:i:1}
            case $c in
                [A-Za-z0-9/._~-]) out+=$c ;;
                *)
                    builtin printf -v n '%d' "'$c"
                    (( n < 0 )) && (( n += 256 ))
                    builtin printf -v c '%%%02X' "$n"
                    out+=$c
                    ;;
            esac
        done
        builtin printf '\e]7;file://%s%s\a' "${HOSTNAME-}" "$out"
    }

    __termy_precmd() {
        local st=$__termy_status tilde='~'
        if [[ $__termy_ran == 1 ]]; then
            builtin printf '\e]133;D;%s\a' "$st"
        fi
        __termy_ran=0
        [[ ${TERMY_SHELL_FEATURES-} == *cwd* ]] && __termy_osc7
        [[ ${TERMY_SHELL_FEATURES-} == *title* ]] && builtin printf '\e]2;%s\a' "${PWD/#$HOME/$tilde}"
        # Wrap PS1 in the prompt marks, again whenever the user's prompt code rebuilt it.
        if [[ $PS1 != "$__termy_ps1" ]]; then
            PS1='\[\e]133;A;redraw=last;cl=line\a\]'$PS1'\[\e]133;B\a\]'
            __termy_ps1=$PS1
        fi
        __termy_at_prompt=1
        return $st
    }

    # TERMY_BASH_PREEXEC=debug picks the bash < 4.4 path on newer bash, for tests.
    if [[ ${TERMY_BASH_PREEXEC-} != debug ]] &&
        (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
        # PS0 is expanded after a command is read; the subscript assigns without printing.
        PS0=${PS0-}'${__termy_ps0[__termy_ran=1]}\e]133;C\a'
    elif [[ -z $(builtin trap -p DEBUG) ]]; then
        __termy_debug() {
            [[ ${__termy_at_prompt-} == 1 ]] || return 0
            case $BASH_COMMAND in __termy_*) return 0 ;; esac
            __termy_at_prompt=0
            __termy_ran=1
            builtin printf '\e]133;C\a'
        }
        builtin trap '__termy_debug' DEBUG
    fi
    builtin unset TERMY_BASH_PREEXEC

    if [[ $(builtin declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
        PROMPT_COMMAND=(__termy_save_status "${PROMPT_COMMAND[@]}" __termy_precmd)
    else
        PROMPT_COMMAND=$'__termy_save_status\n'"${PROMPT_COMMAND-}"$'\n__termy_precmd'
    fi
fi
