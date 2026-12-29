# Garmin watch app

`apps/garmin` is a small app for Garmin watches with a microphone for apps (Connect IQ API 6.0.3:
Fenix 8, Fenix 9, Fenix E). It is for the coding agents that run in pytty: see which one waits, read
what it says, answer it, and dictate the next message. It has no picture of the terminal, only its
text.

It is tested in the simulator of Garmin, with the Fenix 8 47 mm.

## Use

| Where | START | UP / DOWN | UP held | BACK |
|---|---|---|---|---|
| Agents | opens it | moves | | ends the app |
| Conversation | dictates, or shows the answers when the agent asks | scrolls | more: write, ready texts, Esc, terminal, history | agents |
| Dictation | ends it, then sends the words | DOWN: again | | throws it away |

A finger does the same: tap, drag, and hold for more.

- The agents that wait are first. The colours are orange (asks), green (is ready), red (has a
  problem), blue (works).
- The watch vibrates when an agent begins to wait while the app is open.
- With the app closed, the watch looks every five minutes, the shortest time that Garmin allows, and
  shows a notification for what is new. The answers of a question are buttons in it. **Notifications**
  at the end of the list turns this off.
- The glance shows how many agents wait or work.

## Install

1. Turn the web page of pytty on, with `tailscale serve` ([web.md](web.md#turn-it-on)).
2. `just garmin build https://<computer>.<tailnet>.ts.net fenix847mm`. The address becomes a part of
   the app, because Garmin Connect has no settings for an app that is not from its store.
3. Connect the watch with its cable, choose MTP when it asks, and copy
   `build/garmin/pytty-fenix847mm.prg` to `GARMIN/Apps` of the watch.

Without a cable that carries data, a beta app of the Connect IQ store does the same. Only your own
Garmin account sees it:

1. `just garmin build https://<computer>.<tailnet>.ts.net store` makes `build/garmin/pytty.iq`.
2. Upload it on the developer page of Connect IQ, with **Beta App** on.
3. Open the page of the app with the same account on the phone, and install it.

The address is then in the package that Garmin has.

The requests of the watch go through Garmin Connect on the phone. So the phone needs Tailscale on, and
it must be a device that may open the page. Without the phone the app does not work.

## Dictation

The watch only records (Ogg Opus, or WAV). pytty gives the recording to a command of yours: `speech` in
`[web]` ([config.md](config.md)). It gets the sound on stdin and writes the words to stdout.
`dictation` can correct them after that. The watch shows the words, and START sends them.

```toml
[web]
speech = "~/bin/recognize"
```

pytty has no recognizer and sends the sound nowhere itself. Without `speech` the app has only the
keyboard of the watch.

## How it works

Connect IQ has no WebSocket, so the server has a small HTTP interface for it, `/wrist/`
(`crates/pytty-web/src/wrist.rs`). A question waits on the server until there is news, so a change
shows at once. The same check as for the page decides who may ask, and each request needs the header
`X-Pytty: wrist`, which a page of another site cannot send. The server keeps the conversations that a
watch reads, and sends only the end of them, with signs that the fonts of the watch have.

A watch is not a view as a browser is: it does not become the active one, and changes no sizes.

## Test

`just garmin test` uses the app in the simulator, with the pytty of `just web build` and a false agent.
It needs `PYTTY_TEST_TYTTYY`, a static tyttyy. Screenshots are in `build/garmin/test/`.
`just garmin show` shows the simulator in a browser.

The key that signs the app is in `~/.local/share/pytty-garmin`. Keep it: a watch takes an update only
with the same key.
