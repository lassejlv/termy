# Termy shell integration for fish, loaded from XDG_DATA_DIRS (vendor_conf.d). fish 4 emits the
# OSC 133 prompt, output and exit marks and OSC 7 itself; this adds the input mark (OSC 133;B)
# and, on fish 3, the rest. Titles are fish's own (fish_title).

# Children see the user's XDG_DATA_DIRS.
if set -q TERMY_XDG_DATA_DIRS
    set -gx XDG_DATA_DIRS $TERMY_XDG_DATA_DIRS
    set -e TERMY_XDG_DATA_DIRS
else
    set -e XDG_DATA_DIRS
end

status is-interactive; or exit 0

function __termy_setup --on-event fish_prompt
    functions -e __termy_setup

    if test (string split -f1 . -- $FISH_VERSION) -lt 4
        function __termy_mark_output --on-event fish_preexec
            printf '\e]133;C\a'
        end
        function __termy_mark_done --on-event fish_postexec
            printf '\e]133;D;%s\a' $status
        end
        function __termy_mark_prompt --on-event fish_prompt
            if string match -q '*cwd*' -- "$TERMY_SHELL_FEATURES"
                printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD)
            end
            printf '\e]133;A;cl=line\a'
        end
        __termy_mark_prompt
    end

    # The input mark ends the prompt: wrap whatever fish_prompt the user's config defined.
    functions -c fish_prompt __termy_fish_prompt
    function fish_prompt
        __termy_fish_prompt
        printf '\e]133;B\a'
    end
end
