# kukka shell integration for fish, loaded from XDG_DATA_DIRS (vendor_conf.d). Reports
# prompts and commands (OSC 133; fish 4 does that itself), the directory (OSC 7, OSC 1337
# CurrentDir) and user@host (OSC 1337 RemoteHost), without changing the prompt's looks.

# Put XDG_DATA_DIRS back for programs started from this shell.
if set -q KUKKA_XDG_DATA_DIRS
    if test -n "$KUKKA_XDG_DATA_DIRS"
        set -gx XDG_DATA_DIRS "$KUKKA_XDG_DATA_DIRS"
    else
        set -e XDG_DATA_DIRS
    end
    set -e KUKKA_XDG_DATA_DIRS
end

if status is-interactive; and not set -q _kukka_features
    set -g _kukka_features ",marks,cwd,host,title,"
    set -q KUKKA_SHELL_FEATURES; and set -g _kukka_features ",$KUKKA_SHELL_FEATURES,"
    set -e KUKKA_SHELL_FEATURES
    set -e KUKKA_SHELL_INTEGRATION_DIR
    # Tells programs run from here (`kukka doctor`) that the integration is loaded.
    set -gx KUKKA_SHELL_INTEGRATION fish
    # fish 4 and newer emit OSC 133 themselves.
    if string match -qr '^[0-3]\.' -- $version
        set -g _kukka_marks 1
    end

    function _kukka_has
        string match -q -- "*,$argv[1],*" $_kukka_features
    end

    function _kukka_prompt --on-event fish_prompt
        if _kukka_has cwd
            printf '\e]7;file://%s%s\a\e]1337;CurrentDir=%s\a' $hostname (string escape --style=url -- $PWD) $PWD
        end
        if _kukka_has host
            printf '\e]1337;RemoteHost=%s@%s\a' $USER $hostname
        end
        if set -q _kukka_marks; and _kukka_has marks
            printf '\e]133;A\a'
        end
    end

    # At the first prompt, after config.fish set up the theme: mark the end of the prompt.
    function _kukka_wrap_prompt --on-event fish_prompt
        functions -e _kukka_wrap_prompt
        if set -q _kukka_marks; and _kukka_has marks; and functions -q fish_prompt
            functions -c fish_prompt _kukka_user_prompt
            function fish_prompt
                _kukka_user_prompt
                printf '\e]133;B\a'
            end
        end
        # A right prompt is marked so it is not read as part of the command line. (fish 4
        # draws the right prompt itself and drops escape sequences from it.)
        if set -q _kukka_marks; and _kukka_has marks; and functions -q fish_right_prompt
            functions -c fish_right_prompt _kukka_user_right_prompt
            function fish_right_prompt
                printf '\e]133;P;k=r\a'
                _kukka_user_right_prompt
            end
        end
    end

    function _kukka_preexec --on-event fish_preexec
        if set -q _kukka_marks; and _kukka_has marks
            printf '\e]133;C\a'
        end
    end

    function _kukka_postexec --on-event fish_postexec
        set -l code $status
        if set -q _kukka_marks; and _kukka_has marks
            printf '\e]133;D;%s\a' $code
        end
    end
end
