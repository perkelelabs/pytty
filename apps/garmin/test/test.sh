#!/usr/bin/env bash
# In the container of the simulator: uses the app as a finger and the buttons do, and asks pytty
# whether it worked. Screenshots -> /out/test/.
set -euo pipefail
export DISPLAY=:1
shots=/out/test
rm -f "$shots"/*.png

ask() { curl -s -m 30 -H 'X-Pytty: wrist' "http://127.0.0.1:9090/wrist/$1"; }
act() { curl -s -m 30 -H 'X-Pytty: wrist' -d "$1" http://127.0.0.1:9090/wrist/do >/dev/null; }

fail() {
    import -window root "$shots/failed.png" || true
    echo "FAILED: $1" >&2
    cat /tmp/app.log >&2
    exit 1
}

# Waits until the answer to a question has a text.
until_has() {
    for _ in $(seq 40); do
        [[ "$(ask "$1")" == *"$2"* ]] && { echo "ok: $3"; return; }
        sleep 0.5
    done
    fail "$3"
}

# A press at a place of the simulator, for a time.
press() {
    xdotool mousemove "$1" "$2" mousedown 1
    sleep "${3:-0.1}"
    xdotool mouseup 1
    sleep 0.7
}

# The places are those of the Fenix 8 47 mm. The other watches of a series have the same picture.
start() { press 662 322; }
down() { press 75 660; }
back() { press 640 660; }
menu() { press 34 497 2.2; }
shot() { import -window root -crop 560x560+82+215 +repage "$shots/$1.png"; }

# The bytes that the screen does not have in common with the empty one: something shows.
drawn() { import -window root -crop 454x454+136+270 +repage -format '%[fx:int(mean*10000)]' info:-; }

for _ in $(seq 120); do curl -s -o /dev/null http://127.0.0.1:9090/ && break; sleep 1; done
act '{"do":"new"}'
until_has agents '[2,' "a new agent"
# A message from before the agent reads its keys is lost.
until_has 'read?pane=2' 'Watering' "its conversation"
act '{"do":"say","pane":2,"text":"ask"}'
until_has 'read?pane=2' 'Do you want to proceed' "the agent asks"

for _ in $(seq 60); do [[ "$(drawn)" -gt 50 ]] && break; sleep 1; done
sleep 6
shot 01-glance
press 336 330
sleep 4
shot 02-agents
start
sleep 3
shot 03-question
start
down
shot 04-answers
start
until_has 'read?pane=2' 'You chose: Yes, and do not ask again' "an answer with the buttons"
shot 05-answered

sleep 3
start
sleep 3
shot 06-listens
start
sleep 5
shot 07-heard
start
until_has 'read?pane=2' 'You said: laita se commit' "dictation: the sound, the words and the correction"
sleep 3
shot 08-answer

menu
down
down
shot 09-more
start
until_has 'read?pane=2' 'You said: Continue' "a ready text of the menu"

back
sleep 2
shot 10-list
grep -q "app crash" /tmp/app.log && fail "the app crashed"
echo "passed"
