#!/usr/bin/env bash
# In the container: the simulator with the app of one watch, on a screen that a browser can show
# (port 6080).
watch=${1:-fenix847mm}
export DISPLAY=:1 HOME=/root
rm -f /tmp/.X1-lock
Xvnc :1 -geometry 700x900 -depth 24 -SecurityTypes None -localhost yes -rfbport 5901 >/tmp/xvnc.log 2>&1 &
for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.1; done
openbox >/dev/null 2>&1 &
websockify --web /usr/share/novnc 6080 127.0.0.1:5901 >/tmp/novnc.log 2>&1 &
# The pytty of the test has no certificate. A real watch asks for one.
printf 'UseHttpsRequirements=0\nLastUsedDevice=%s\n' "$watch" >/root/.Garmin/ConnectIQ/simulator.ini
simulator >/tmp/simulator.log 2>&1 &
for _ in $(seq 100); do xdotool search --name "CIQ Simulator" >/dev/null 2>&1 && break; sleep 0.2; done
for _ in $(seq 300); do curl -s -o /dev/null http://127.0.0.1:9090/ && break; sleep 0.5; done
while true; do
    monkeydo "/out/pytty-$watch.prg" "$watch" >>/tmp/app.log 2>&1
    sleep 2
done
