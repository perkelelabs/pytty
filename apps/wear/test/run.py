#!/usr/bin/env python3
"""Uses the watch app in an emulator as a user does, and asks the server what came of it.
scripts/wear.sh runs it in its container, in the network of the server. Screenshots go to
build/wear/test/."""
import base64
import json
import os
import re
import socket
import struct
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

TEST = sys.argv[1]
OUT = f"build/wear/test/{TEST}"
APP = "dev.pytty.wear"
# The Pixel Watch 5 of 45 mm.
SIDE, DENSITY = 456, 320
failed = 0


def sh(*command, **options):
    return subprocess.run(command, capture_output=True, text=True, **options).stdout


def adb(*command):
    return sh("adb", "shell", *command, timeout=60)


class Server:
    """Another client of the server, which only reads."""

    def __init__(self):
        self.number = 0
        self.connect()

    def connect(self):
        for _ in range(600):
            try:
                self.socket = socket.create_connection(("127.0.0.1", 9090), 5)
                break
            except OSError:
                time.sleep(0.5)
        self.data = b""
        self.state = {}
        key = base64.b64encode(os.urandom(16)).decode()
        self.socket.sendall((
            f"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:9090\r\nOrigin: http://127.0.0.1:9090\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n").encode())
        while b"\r\n\r\n" not in self.data:
            self.data += self.socket.recv(4096)
        self.data = self.data.split(b"\r\n\r\n", 1)[1]

    def take(self, count):
        while len(self.data) < count:
            more = self.socket.recv(65536)
            if not more:
                raise OSError("the server ended the connection")
            self.data += more
        taken, self.data = self.data[:count], self.data[count:]
        return taken

    def message(self):
        first, length = self.take(2)
        if length == 126:
            length = struct.unpack(">H", self.take(2))[0]
        elif length == 127:
            length = struct.unpack(">Q", self.take(8))[0]
        data = self.take(length)
        if first & 15 != 1:
            return {}
        message = json.loads(data)
        if message["t"] == "state":
            self.state.update(message["state"])
        return message

    def ask(self, kind, **parts):
        try:
            return self.asks(kind, **parts)
        except OSError:
            # The server ends a connection that is silent for long, as while the watch starts.
            self.connect()
            return self.asks(kind, **parts)

    def asks(self, kind, **parts):
        self.number += 1
        data = json.dumps({"t": kind, "n": self.number, **parts}).encode()
        head = bytes([0x81]) + (bytes([0x80 | len(data)]) if len(data) < 126 else b"\xfe" + struct.pack(">H", len(data)))
        self.socket.sendall(head + bytes(4) + data)
        while True:
            message = self.message()
            if message.get("t") == "reply" and message.get("n") == self.number:
                return message["value"]

    def panes(self):
        self.ask("text")
        return [place["pane"] for place in self.state.get("row", [])]

    def text(self, pane):
        return self.ask("text", pane=pane) or ""


def nodes():
    adb("uiautomator", "dump", "/sdcard/ui.xml")
    try:
        root = ET.fromstring(adb("cat", "/sdcard/ui.xml"))
    except ET.ParseError:
        return []
    found = []
    for node in root.iter("node"):
        box = [int(v) for v in re.findall(r"-?\d+", node.get("bounds", ""))]
        found.append((node.get("text") or "", node.get("content-desc") or "", box))
    return found


def find(name):
    for text, about, box in nodes():
        if name in (text, about) or (name.endswith("*") and (text.startswith(name[:-1]) or about.startswith(name[:-1]))):
            if box[2] > box[0] and box[3] > box[1]:
                return (box[0] + box[2]) // 2, (box[1] + box[3]) // 2
    return None


def swipe(way):
    y = [330, 130] if way > 0 else [130, 330]
    adb("input", "swipe", "228", str(y[0]), "228", str(y[1]), "250")
    time.sleep(0.6)


def tap(name, way=1):
    """Scrolls to a thing and taps it."""
    for _ in range(14):
        place = find(name)
        if place and 40 < place[1] < 425:
            adb("input", "tap", *map(str, place))
            time.sleep(0.8)
            return True
        swipe(way)
    print(f"     no {name!r} in {[n[:2] for n in nodes() if n[0] or n[1]]}")
    return False


def check(what, test, wait=15):
    global failed
    start = time.time()
    error = ""
    while time.time() - start < wait:
        try:
            if test():
                print(f"ok   {what} ({time.time() - start:.1f} s)", flush=True)
                return True
        except (OSError, KeyError, IndexError) as caught:
            error = f": {caught!r}"
        time.sleep(0.4)
    failed += 1
    print(f"FAIL {what}{error}", flush=True)
    shot(f"failed-{failed}")
    return False


def picture():
    return subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True).stdout


def shot(name):
    time.sleep(0.7)
    with open(f"{OUT}/{name}.png", "wb") as file:
        file.write(picture())


def boot():
    """Starts the emulator, or takes the one that runs in this container (for the next try)."""
    if sh("adb", "shell", "getprop", "sys.boot_completed").strip() == "1":
        return None
    # A new one each time: one that was killed keeps its locks.
    home = os.environ["ANDROID_AVD_HOME"] = "/tmp/avd"
    os.makedirs(home, exist_ok=True)
    image = "system-images;android-37.2;android-wear-signed;x86_64"
    subprocess.run(["avdmanager", "create", "avd", "-n", "watch", "-k", image, "-d", "wearos_large_round", "--force"],
                   input="no\n", text=True, check=True, stdout=subprocess.DEVNULL)
    path = f"{home}/watch.avd/config.ini"
    with open(path) as file:
        config = dict(line.strip().replace(" = ", "=").split("=", 1) for line in file if "=" in line)
    config.update({
        "hw.lcd.width": str(SIDE), "hw.lcd.height": str(SIDE), "hw.lcd.density": str(DENSITY),
        "hw.lcd.circular": "yes", "hw.ramSize": "2048", "hw.keyboard": "yes", "hw.initialOrientation": "portrait",
        "showDeviceFrame": "no", "hw.gpu.enabled": "yes", "hw.rotaryInput": "yes", "disk.dataPartition.size": "4G",
    })
    for key in ["skin.name", "skin.path"]:
        config[key] = f"{SIDE}x{SIDE}"
    with open(path, "w") as file:
        file.writelines(f"{key}={value}\n" for key, value in config.items())
    # The other renderer without a GPU, SwiftShader, crashes in a container.
    log = open(f"{OUT}/emulator.log", "w")
    emulator = subprocess.Popen(
        ["emulator", "-avd", "watch", "-no-window", "-no-audio", "-no-boot-anim", "-no-snapshot", "-no-metrics",
         "-gpu", "lavapipe"], stdout=log, stderr=log)
    start = time.time()
    while sh("adb", "shell", "getprop", "sys.boot_completed").strip() != "1":
        if emulator.poll() is not None or time.time() - start > 420:
            print(open(f"{OUT}/emulator.log").read()[-3000:])
            sys.exit(f"the emulator did not start: {emulator.poll()}")
        time.sleep(2)
    print(f"     Wear OS runs after {time.time() - start:.0f} s: Android {adb('getprop', 'ro.build.version.release').strip()}, "
          f"{adb('wm', 'size').strip()}, {adb('wm', 'density').strip()}", flush=True)
    adb("settings", "put", "global", "device_provisioned", "1")
    adb("settings", "put", "system", "screen_off_timeout", "1800000")
    # A watch on its charger shows that over each app.
    adb("dumpsys", "battery", "unplug")
    return emulator


def page(server):
    before = len(server.panes())
    check("the list has the terminal of the server", lambda: find("New Terminal") or swipe(1), 40)
    shot("list")
    tap("New Terminal")
    check("a new terminal opens", lambda: len(server.panes()) > before)
    pane = server.panes()[-1]
    check("it shows", lambda: find("Keys"))
    check("it has a prompt", lambda: "$" in server.text(pane))
    shot("terminal")
    adb("am", "start", "-n", f"{APP}/.MainActivity", "--es", "heard",
        base64.b64encode("stty size; ls --color -la /etc | head -40".encode()).decode())
    check("dictated text asks first", lambda: find("OK"))
    shot("heard")
    tap("OK")
    check("the command ran", lambda: "root root" in server.text(pane))
    shot("output")
    before = picture()
    adb("input", "rotaryencoder", "scroll", "--axis", "SCROLL,2")  # up
    check("the crown scrolls", lambda: picture() != before, 5)
    shot("scrolled")
    before = picture()
    adb("input", "swipe", "228", "150", "228", "280", "300")
    check("a finger scrolls", lambda: picture() != before, 5)
    shot("dragged")
    adb("am", "start", "-n", f"{APP}/.MainActivity", "--es", "heard", base64.b64encode(b"echo comic").decode())
    check("the command of the server tidies dictated text", lambda: find("echo commit"))
    shot("tidied")
    tap("OK")
    check("the tidied text goes to the terminal", lambda: "$ echo commit" in server.text(pane))
    tap("Keys")
    shot("keys")
    tap("⌃C")
    check("Ctrl+C arrives", lambda: "^C" in server.text(pane))


def read(server):
    check("the terminal is in the list", lambda: find("New Agent") or swipe(1), 40)
    tap("New Agent")
    check("the agent runs", lambda: any("pane" in agent for agent in server.panes() and server.state["agents"]), 30)
    check("the conversation shows", lambda: find("Write"), 30)
    shot("conversation")
    adb("am", "start", "-n", f"{APP}/.MainActivity", "--es", "heard",
        base64.b64encode("Kuinka usein kastelen tomaatit?".encode()).decode())
    check("dictated text asks first", lambda: find("OK"))
    tap("OK")
    agent = next(a["pane"] for a in server.state["agents"] if "pane" in a)
    check("the message reaches the agent", lambda: "tomaatit" in server.text(agent))
    check("the answer of the agent shows", lambda: find("Watering*") or swipe(-1), 30)
    shot("answer")
    for _ in range(4):
        swipe(1)
    shot("end")
    tap("Terminal")
    check("its terminal shows", lambda: find("Conversation"))
    shot("agent-terminal")
    adb("input", "keyevent", "KEYCODE_BACK")
    time.sleep(1)
    for _ in range(4):
        swipe(-1)
    shot("agents")


def speech(server):
    """Sound through the recognizer of Google, which needs the internet: `sound.pcm` and `words.txt` in PYTTY_WEAR_SOUND."""
    folder = os.environ["PYTTY_WEAR_SOUND"]
    adb("mkdir", "-p", f"/sdcard/Android/data/{APP}/files")
    sh("adb", "push", f"{folder}/sound.pcm", f"/sdcard/Android/data/{APP}/files/sound.pcm")
    check("the list shows", lambda: find("New Terminal") or swipe(1), 40)
    adb("am", "start", "-n", f"{APP}/.MainActivity", "--es", "language", os.environ.get("PYTTY_WEAR_LANGUAGE", "fi-FI"),
        "--es", "sound", "sound.pcm")
    with open(f"{folder}/words.txt") as file:
        words = file.read().strip()
    check("the watch listens", lambda: find("Done"))
    check(f"it understands: {words}", lambda: find("OK") and any(" ".join(text.split()) == words for text, _, _ in nodes()), 40)
    shot("heard")


os.makedirs(OUT, exist_ok=True)
emulator = boot()
server = Server()
try:
    done = subprocess.run(["adb", "install", "-r", "-g", "build/wear/pytty-wear.apk"], capture_output=True, text=True)
    print("     " + (done.stdout + done.stderr).strip().replace("\n", " "), flush=True)
    adb("dumpsys", "battery", "unplug")
    adb("input", "keyevent", "KEYCODE_WAKEUP")
    adb("input", "keyevent", "KEYCODE_HOME")
    sh("adb", "reverse", "tcp:9090", "tcp:9090")
    sh("adb", "logcat", "-c")
    start = adb("am", "start", "-W", "-n", f"{APP}/.MainActivity", "--es", "server", "http://127.0.0.1:9090")
    print("     start:", re.findall(r"TotalTime: (\d+)", start), "ms", flush=True)
    {"page": page, "read": read, "speech": speech}[TEST](server)
    check("the app did not crash", lambda: adb("pidof", APP).strip() and "FATAL EXCEPTION" not in sh("adb", "logcat", "-d"))
    print("     " + " ".join(re.findall(r"TOTAL PSS: +\d+", adb("dumpsys", "meminfo", APP))))
finally:
    with open(f"{OUT}/logcat.txt", "w") as file:
        file.write(sh("adb", "logcat", "-d"))
    print("\n".join(re.findall(r".* pytty *: .*", open(f"{OUT}/logcat.txt").read())[-25:]))
    if emulator:
        emulator.terminate()
        emulator.wait(30)
sys.exit(1 if failed else 0)
