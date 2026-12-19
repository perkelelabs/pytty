#!/usr/bin/env bash
# The frame of the quick terminal as the display server has it (COMPOSITOR=x11 or gnome, see
# session.sh): the newest visible pytty window that is not the Preferences window.
#   quick-frame.sh <stem> <name> <pattern>  prints "<stem>-check <name>: ok|FAIL (<frame>)":
#                                           ok when the frame matches the bash pattern
#                                           within 3 s (a compositor can take a while)
#   quick-frame.sh --shot <png>             captures the whole screen
#   quick-frame.sh --pointer <x> <y>        moves the pointer
#   quick-frame.sh --activate               gives the quick terminal the focus (GNOME Shell 50
#                                           gives a new window without an activation token
#                                           the focus only now and then)
#   quick-frame.sh --flags <stem> <name> <pattern>
#                                           the same check for "above=<bool> sticky=<bool>"
#                                           (GNOME: above other windows, on all workspaces)
#   quick-frame.sh --main <js>              runs <js> in GNOME Shell with `w`, the first pytty
#                                           window (`w.move_to_monitor(1)`)
#   quick-frame.sh --shell-log <stem>       prints "<stem>-check shell-log: ok|FAIL": the log of
#                                           GNOME Shell has no "JS ERROR" and no line of
#                                           pytty's extension
#   quick-frame.sh --watch-effects          GNOME: records the animations of pytty windows
#   quick-frame.sh --effects <stem> <name> <pattern>
#                                           the same check for the last show and hide:
#                                           "map=<animated|instant> map: <look>; first
#                                           frame: <look> close=<animated|instant> (<ms>
#                                           ms)", <look>: "opacity=<0-255> scale=<x>x<y>
#                                           <frame>"
#   quick-frame.sh --monitors <stem> <name> <pattern>
#                                           GNOME: the same check for the monitors from the
#                                           left: "<x>,<y> <w>x<h>@<scale>[ primary] ..."
#   quick-frame.sh --watch-frames           GNOME: records each frame of each new pytty window
#   quick-frame.sh --frames <stem> <name> <monitor> [<pattern>]
#                                           GNOME: "<stem>-check <name>: ok|FAIL": ok when
#                                           the newest pytty window showed in frames, in no
#                                           frame on a monitor other than <monitor> (its
#                                           index), and the summary of pyttyFrames
#                                           (gnome-shell-test.js) matches the bash pattern;
#                                           then "<stem>-frames <name>: <each frame>"
#   quick-frame.sh --frames-at <stem> <name> '<x>,<y> <w>x<h>'
#                                           GNOME: the same, ok when each frame that showed
#                                           the newest pytty window showed it with this
#                                           frame rectangle (pyttyFramesAt)
#   quick-frame.sh --value <js>             GNOME: prints the value of <js> in GNOME Shell
#   quick-frame.sh --check <stem> <name> <js> <pattern>
#                                           GNOME: "<stem>-check <name>: ok|FAIL (<value>)":
#                                           ok when the value of <js> in GNOME Shell matches
#                                           the bash pattern within 5 s
#                                           (`pyttyLayoutResult()` ok after a pyttyLayout)
# The frame is "x,y wxh", then on GNOME " fullscreen" for a full-screen window, on X11
# " skip-taskbar" and " all-desktops" for those window manager hints.
set -uo pipefail

# Runs JavaScript in the test shell (gnome-shell-test.js turns on unsafe mode).
shell_eval() {
    DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" gdbus call --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1"
}

if [[ "$1" == --pointer ]]; then
    case "$COMPOSITOR" in
        gnome) shell_eval "pyttyPointerTo($2, $3)" > /dev/null ;;
        x11) xdotool mousemove "$2" "$3" ;;
    esac
    exit
fi
if [[ "$1" == --shot ]]; then
    case "$COMPOSITOR" in
        gnome) DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" gdbus call --session \
            --dest org.gnome.Shell --object-path /org/gnome/Shell/Screenshot \
            --method org.gnome.Shell.Screenshot.Screenshot false false "$2" > /dev/null ;;
        x11) xwd -root -silent | magick xwd:- "png:$2" ;;
    esac
    exit
fi

quick='global.get_window_actors().map(a => a.meta_window)
    .filter(w => w.get_wm_class() === "com.perkelelabs.PyTTY" && w.get_title() !== "Preferences")
    .sort((a, b) => b.get_stable_sequence() - a.get_stable_sequence())[0]'
x11_quick() {
    comm -23 <(xdotool search --onlyvisible --class pytty | sort) \
        <(xdotool search --onlyvisible --name '^Preferences$' | sort) | sort -n | tail -1
}

if [[ "$1" == --activate ]]; then
    case "$COMPOSITOR" in
        gnome) shell_eval "Main.activateWindow($quick)" > /dev/null ;;
        x11) xdotool windowactivate "$(x11_quick)" ;;
    esac
    exit
fi

if [[ "$1" == --main ]]; then
    shell_eval "const w = global.get_window_actors().map(a => a.meta_window)
        .filter(w => w.get_wm_class() === 'com.perkelelabs.PyTTY' && w.get_title() !== 'Preferences')
        .sort((a, b) => a.get_stable_sequence() - b.get_stable_sequence())[0]; $2" > /dev/null
    exit
fi
if [[ "$1" == --shell-log ]]; then
    found=$(grep -E "JS ERROR|@pytty.dev" "$XDG_RUNTIME_DIR/compositor.log")
    if [[ -z "$found" ]]; then
        echo "$2-check shell-log: ok"
    else
        echo "$2-check shell-log: FAIL"
        echo "$found"
    fi
    exit
fi

if [[ "$1" == --watch-effects ]]; then
    shell_eval "pyttyWatchEffects()" > /dev/null
    exit
fi
if [[ "$1" == --watch-frames ]]; then
    shell_eval "pyttyWatchFrames()" > /dev/null
    exit
fi
unquote() { sed -E "s/^\(true, '\"?//; s/\"?'\)$//"; }
if [[ "$1" == --monitors ]]; then
    for _ in $(seq 30); do
        monitors=$(shell_eval "Main.layoutManager.monitors
            .map((m, i) => [m.x, \`\${m.x},\${m.y} \${m.width}x\${m.height}@\${m.geometry_scale}\${
                i === Main.layoutManager.primaryIndex ? ' primary' : ''}\`])
            .sort((a, b) => a[0] - b[0]).map(m => m[1]).join(' ')" | unquote)
        # shellcheck disable=SC2053 # the expected monitors are a pattern
        [[ "$monitors" == $4 ]] && { echo "$2-check $3: ok ($monitors)"; exit; }
        sleep 0.1
    done
    echo "$2-check $3: FAIL ($monitors, expected $4)"
    exit
fi
if [[ "$1" == --value ]]; then
    shell_eval "$2" | unquote
    exit
fi
if [[ "$1" == --check ]]; then
    for _ in $(seq 50); do
        value=$(shell_eval "$4" | unquote)
        # shellcheck disable=SC2053 # the expected value is a pattern
        [[ "$value" == $5 ]] && { echo "$2-check $3: ok ($value)"; exit; }
        sleep 0.1
    done
    echo "$2-check $3: FAIL ($value, expected $5)"
    exit
fi
if [[ "$1" == --frames-at ]]; then
    for _ in $(seq 30); do
        summary=$(shell_eval "pyttyFramesAt('$4')" | unquote)
        [[ "$summary" != pending ]] && break
        sleep 0.1
    done
    result=FAIL
    [[ "$summary" == ok* ]] && result=ok
    echo "$2-check $3: $result ($summary, expected each frame at $4)"
    echo "$2-frames $3: $(shell_eval 'pyttyFrameLog()' | unquote)"
    exit
fi
if [[ "$1" == --frames ]]; then
    for _ in $(seq 30); do
        summary=$(shell_eval "pyttyFrames($4)" | unquote)
        [[ "$summary" != pending ]] && break
        sleep 0.1
    done
    # shellcheck disable=SC2053 # the expected summary is a pattern
    if [[ "$summary" == shown=[1-9]*' wrong=0 '* && "$summary" == ${5:-*} ]]; then
        echo "$2-check $3: ok ($summary)"
    else
        echo "$2-check $3: FAIL ($summary, expected no frame off monitor $4 and ${5:-*})"
    fi
    echo "$2-frames $3: $(shell_eval 'pyttyFrameLog()' | unquote)"
    exit
fi

flags='' effects=''
if [[ "$1" == --flags ]]; then
    flags=1
    shift
fi
if [[ "$1" == --effects ]]; then
    effects=1
    shift
fi

# The frame as the display server has it now (with --flags: the flags).
frame() {
    case "$COMPOSITOR" in
        gnome)
            if [[ -n "$effects" ]]; then
                shell_eval "pyttyEffects()"
            elif [[ -n "$flags" ]]; then
                shell_eval "const w = $quick;
                    w ? \`above=\${w.is_above()} sticky=\${w.is_on_all_workspaces()}\` : 'none'"
            else
                shell_eval "const w = $quick;
                    const r = w?.get_frame_rect();
                    w ? \`\${r.x},\${r.y} \${r.width}x\${r.height}\${w.is_fullscreen() ? ' fullscreen' : ''}\` : 'none'"
            fi | sed -E "s/^\(true, '\"?//; s/\"?'\)$//"
            ;;
        x11)
            local window X Y WIDTH HEIGHT frame
            window=$(x11_quick)
            eval "$(xdotool getwindowgeometry --shell "$window")"
            frame="$X,$Y ${WIDTH}x$HEIGHT"
            xprop -id "$window" _NET_WM_STATE | grep -q SKIP_TASKBAR && frame+=" skip-taskbar"
            xprop -id "$window" _NET_WM_DESKTOP | grep -q 4294967295 && frame+=" all-desktops"
            echo "$frame"
            ;;
    esac
}

for _ in $(seq 30); do
    frame=$(frame)
    # shellcheck disable=SC2053 # the expected frame is a pattern
    [[ "$frame" == $3 ]] && { echo "$1-check $2: ok ($frame)"; exit; }
    sleep 0.1
done
echo "$1-check $2: FAIL ($frame, expected $3)"
