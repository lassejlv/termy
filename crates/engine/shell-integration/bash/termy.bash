# Termy shell integration for bash 3.2+: OSC 133 marks (A prompt, B input, C output with the
# command line, D;status done), OSC 7 working directory and window titles.
#
# Termy starts interactive bash with --rcfile pointing here, including on Apple Bash 3.2.
# Restore normal startup by sourcing
# the files bash itself would have read (login: /etc/profile and the first of ~/.bash_profile,
# ~/.bash_login, ~/.profile; otherwise /etc/bash.bashrc and ~/.bashrc). The hooks go after the
# user's PROMPT_COMMAND, which keeps working, and read the exit status before it runs.

if [ -n "${TERMY_BASH_INJECT-}" ]; then
    __termy_inject=$TERMY_BASH_INJECT
    builtin unset TERMY_BASH_INJECT
    if [[ $__termy_inject == *login* ]]; then
        [ -r /etc/profile ] && builtin source /etc/profile
        for __termy_rc in ~/.bash_profile ~/.bash_login ~/.profile; do
            if [ -r "$__termy_rc" ]; then
                builtin source "$__termy_rc"
                break
            fi
        done
    else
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

    # The C mark, with the command about to run as its cmdline and, when asked for, the title.
    # Bash has no preexec argument: the command is the newest history entry, as kitty's and
    # Ghostty's integrations read it (a command history leaves out shows the one before it).
    __termy_output() {
        local cmd
        cmd=$(HISTTIMEFORMAT= builtin history 1)
        cmd=${cmd#*[[:digit:]]*[[:space:]]}
        cmd=${cmd#"${cmd%%[![:space:]]*}"}
        if [[ -z $cmd ]]; then
            builtin printf '\e]133;C\a'
            return 0
        fi
        if [[ ${TERMY_SHELL_FEATURES-} == *title* ]]; then
            local title=${cmd//[[:cntrl:]]/ }
            builtin printf '\e]2;%s\a' "${title:0:200}"
        fi
        builtin printf '\e]133;C;cmdline=%q\a' "$cmd"
    }

    __termy_precmd() {
        local st=$__termy_status tilde='~'
        if [[ $__termy_ran == 1 ]]; then
            builtin printf '\e]133;D;%s\a' "$st"
        fi
        __termy_ran=0
        [[ ${TERMY_SHELL_FEATURES-} == *cwd* ]] && __termy_osc7
        if [[ ${TERMY_SHELL_FEATURES-} == *title* ]]; then
            local title=${PWD/#"$HOME"/$tilde}
            builtin printf '\e]2;%s\a' "${title//[[:cntrl:]]/}"
        fi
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
        PS0=${PS0-}'${__termy_ps0[__termy_ran=1]}$(__termy_output)'
    else
        __termy_debug() {
            [[ ${__termy_at_prompt-} == 1 ]] || return 0
            case $BASH_COMMAND in __termy_*) return 0 ;; esac
            __termy_at_prompt=0
            __termy_ran=1
            __termy_output
        }
        # Preserve a theme's DEBUG handler, including its access to $_.
        # trap -p prints a shell-quoted declaration produced by bash itself.
        builtin eval "__termy_trap=($(builtin trap -p DEBUG))"
        builtin trap "${__termy_trap[2]-}"$'\n__termy_debug' DEBUG
        builtin unset __termy_trap
    fi
    builtin unset TERMY_BASH_PREEXEC

    if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )) &&
        [[ $(builtin declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
        PROMPT_COMMAND=(__termy_save_status "${PROMPT_COMMAND[@]}" __termy_precmd)
    else
        PROMPT_COMMAND=$'__termy_save_status\n'"${PROMPT_COMMAND-}"$'\n__termy_precmd'
    fi
fi
