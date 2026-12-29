# Watch app

`apps/wear` is pytty for a watch with Wear OS 4 or later. It shows the terminals, agents, spaces and
machines of a pytty that has its [web page](web.md) on, and it is one more view of it, as a phone is.

**It is not ready for daily use:** a real watch cannot log in yet (below).

## What it does

- The list has the agents first, then the other terminals, spaces and machines.
- An agent opens as a conversation. The button with a prompt shows its terminal.
- The microphone starts the speech recognizer of the watch. The app shows the words, and sends them
  after OK. **Settings > Speech** has the language, which can differ from that of the watch.
- The app can say the answers of an agent aloud, with the voice of the watch (**Settings**).
- The crown and a finger scroll. A double tap on a terminal changes the size of its text.
- The keyboard button has Esc, Tab, arrows and Ctrl keys.

- A command of yours can correct the words first: `dictation` in `[web]` ([config.md](config.md)). The
  heard text shows at once, and the new text takes its place when the command is ready.

pytty calls no model for this. The recognizer belongs to the watch, and the one of Google sends the
sound to Google, unless the watch has a language pack. There is none for Finnish (December 2026), so
Finnish needs a network.

## How it works

The app speaks the WebSocket protocol of the page (`crates/pytty-web`). `apps/wear/client` is a small
Rust library behind JNI: it decodes the frames with `pytty-frame` and draws them with `pytty-render`
(wgpu on Vulkan, or OpenGL ES), so a terminal looks the same as in the other apps. All else is Kotlin
with Compose for Wear OS. The connection ends when the screen of the watch goes off.

## Login

The page lets in only what comes through `tailscale serve` ([web.md](web.md#turn-it-on)), and Wear OS
has no Tailscale app. A watch therefore needs one of these, and neither exists:

- the app as a device of the tailnet, as on the iPhone (ADR 0043)
- a key for each device that pytty can revoke, over HTTPS

Do not get around this with `--anyone` or a public address: the page is a shell on the computer.

There are no notifications either, because the app has no connection in the background.

## Build and test

```sh
just wear build                       # -> build/wear/pytty-wear.apk (debug)
PYTTY_WEAR_ABIS=x86_64 just wear build   # only for the emulator, faster
just web build && just wear test      # terminal: list, dictated text, crown, finger, keys
PYTTY_TEST_TYTTYY=<static tyttyy> just wear test read   # conversation with a false agent
```

The test runs Wear OS 7.1 with the screen of a 45 mm Pixel Watch (456x456) in a container and needs
`/dev/kvm`. It gives the app text as if it was dictated. It cannot show how well the microphone hears, or
battery life, mobile network and speed of drawing. Screenshots and the log go to `build/wear/test/`.

`just wear test speech` sends a recording through the recognizer and compares the words. It needs the
internet and a folder in `PYTTY_WEAR_SOUND` with `sound.pcm` (16 bits, 16 kHz, one channel) and
`words.txt`; `PYTTY_WEAR_LANGUAGE` is `fi-FI` if not set.

A debug build takes the address of a server from `adb`:

```sh
adb install build/wear/pytty-wear.apk
adb reverse tcp:9090 tcp:9090
adb shell am start -n dev.pytty.wear/.MainActivity --es server http://127.0.0.1:9090
```
