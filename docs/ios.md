# iPhone app

`apps/ios` is pytty for the phone. It shows the terminals of the other computers of the user, which it
reaches as a device of the tailnet, and it has a computer of its own: a Linux that runs inside the app,
so a coding agent works on the phone. The Linux is a [koppi](https://github.com/perkelelabs/koppi), the same Ubuntu as on the
servers of the user ([ADR 0042](adr/0042-the-linux-of-the-iphone-app-is-a-koppi.md)).
The app is not for the App Store. Each user signs it with their own developer account ([ADR 0040](adr/0040-the-iphone-app-runs-linux-in-qemu.md)). [The web version](web.md)
needs no app.

## Parts

| Part | What it does |
|---|---|
| `Sources/VM/Qemu.c` | Loads QEMU from a framework and runs its main loop on a thread. An iPhone app cannot start processes |
| `Sources/VM/VirtualMachine.swift` | Start and stop, disks, the arguments of QEMU, StikDebug |
| `Sources/VM/SystemImage.swift` | Downloads the system, and replaces it |
| `Sources/VM/KeepAlive.swift` | Plays silence, so that iOS lets the app run in the background |
| `tailnet/` | Tailscale as a library in Go (`tsnet`), with the C functions of `tailnet.h` |
| `Sources/Tailnet` | The app as a device of the tailnet: login, devices, connections, the terminals of the Linux for the others |
| `Sources/Terminal` | The view of a terminal, keys, touches, the key bar |
| `Sources/App` | Machines, spaces, tabs, settings, the start screen |
| `guest/` | What the app has of the Linux, and the script that makes the system |
| `scripts/` | `fetch-qemu.sh` (QEMU from a pinned release of UTM), `build-tailnet.sh` (with a pinned Go, which it downloads), `build.sh` |

The Linux is a machine like any other to the core ([config.md](config.md#other-machines)), with
`transport = ["unix", "tmp/pytty.sock"]`. QEMU connects that socket to a virtio serial port, where
`guest/terminal` starts `tyttyy serve` for each connection. There is no TCP port for the terminals, because every app on the phone could connect to it.
Eight more ports of this kind are for the other devices of the user: `VirtualMachine.dialTerminal()`
gives a connection to a free one, and `hangUp` returns it. The sockets have their names only while Linux answers.

A second serial port (`ports.sock`) carries the list of the ports that the Linux listens on
(`guest/ports`) to the app and the wish to shut down to the Linux, and `Sources/VM/Ports.swift` opens them with the monitor of QEMU (`monitor.sock`).

## Machines, spaces and tabs

The core has the machines, the spaces and the tabs, as in the desktop apps. The button at the left of the
tabs shows all of them. With *Show Agents Above Machines* in the settings (off by default), a list of the
agents of all machines is above them, in the order that the user chose for the tabs.
The terminals are pages that follow the finger. Only the page where it stops
takes the keyboard and gives its size to the program. The magnifying glass (Command+Shift+P
on a keyboard) finds an open tab of any machine by its title, space, machine or folder, and some commands, such as
*Undo Close*: it is the [command palette](core-api.md#command-palette) of the core. *New Agent* runs the
command from the settings in a new tab. With *Close Keyboard After Return* in the settings, a Return without
Control or Option closes the keyboard of iOS. A finger that pulls the row of keys, the message bar or the text above them
down closes the keyboard too, also with a quick flick on the row. Without a keyboard, a finger that pulls up from the lower
edge of the terminal or from the message bar opens it. iOS gives an app no touches on its own keys.
A new terminal shows at once, before its machine answers, and what the user types meanwhile goes to it.

Each space lists its tabs. A tap on the row of a space shows or hides them, and only a tap on a tab goes to a terminal. A tab with an agent has the state of the agent, what it works on, and below that the number and
the name of the tab. With the order *Priority* (the button with the arrows, on without a choice) the tabs with an agent
come first, in the order of the [agents list](core-api.md#agents-list) of the core; *Tab Order* is that of the tab bar.

Hold a tab and drag it to change its place, also into another space of the same machine; below the row of a closed space
it goes to the end of that space. The list then shows the *Tab Order*. A space is dragged the same way. To another
machine a tab goes with its menu.

*Add to Favorites* in the menu of a tab, or a swipe to the right on its row, puts the tab in *Favorites* at the top of the
list, with its machine and its space. The mark is part of the shared tab ([cluster.md](cluster.md)): it is the same on all
computers, and Linux shows it as a star.

A tap on another tab in the tab bar shows it. A tap on the tab that shows opens a list of the tabs of the space, with
the state of each agent, and a search above them. With text in it the list shows what the command palette finds: the tabs
of all machines, and commands. Return goes to the first one.

iOS ends the app without a word. It opens again with the terminal that showed last, by its session (`lastSession` in the
user defaults), and each session keeps the choice between the conversation and the terminal. When the machine of that
terminal does not tell of it in 20 seconds, or the user goes elsewhere first, the app stays where it is.

The phone shows one pane at a time. Each pane of a split tab is a page and a tab of its own in the bar and in the lists,
next to the others of its tab, with its own title and agent. *Close Pane* closes only that pane. *Rename*, *Move* and
*Add to Favorites* are for the whole tab.

Hold a tab to rename it, to move it in the bar or to another space, or to move it to another machine. The phone cannot run
a move command, so another pytty of the cluster does it ([cluster.md](cluster.md#moves)).

The Linux of the app is an entry in `[[hosts]]` too, but the app has no other local machine. So the app
tells the core that this entry is its own machine (`pytty_app_set_own_machine`), and gives it the name of the phone.
The app starts the Linux only for a terminal on it, and only then asks StikDebug.

The app is a member of the cluster ([cluster.md](cluster.md)) with the name from the settings: it shows the
spaces and tabs of the other pyttys, and they show those of the phone. The members are the other
devices of the user that are online. The terminals of the phone are offline there while the Linux is off.

## The tailnet

The app joins the tailnet itself, in the process, so the one VPN that iOS allows stays free. *Log In to
Tailscale* opens the login page. The keys of the device are in Application Support, not in the backups. The name in the
settings is the name of the device.

- Outgoing: the core asks the app for each `["tcp", "host:port"]` connection
  (`pytty_set_dialer`), and gets one end of a socket pair. The names of the tailnet work as hosts.
- Incoming: the library accepts only devices of the same user, without tags, and then the
  [list of devices](cluster.md#the-list-of-devices) decides. At first nobody is in it: *Devices That Can
  Connect* in the settings has a switch for each device. The file is
  `Library/Application Support/tyttyy/devices` in the container of the app. Without a device in the list the tabs are
  shared all the same, because the app connects to the others, but nobody can use the terminals of the phone. Port 9091 is for the other
  pyttys. Port 9092 is `tyttyy` in the Linux, as on the other machines, and answers only while the
  Linux runs.
- `URLSession` goes through a SOCKS5 server on `127.0.0.1` with a password of each start.
- A link to `localhost` or `127.0.0.1` in a terminal of another machine is a server there. The app opens the port on its own
  loopback, sends each connection through `tyttyy` to the machine, and shows the page in the app: behind Safari, iOS would
  stop the app and the port with it. *Open in Safari* is in the page for the rest.
- When the network changes (Wi-Fi, mobile), the app tells the library, which iOS does not do. The connections stay.
- iOS ends the sockets of an app that sleeps. After more than 15 s the app ends the connections that it had when it
  wakes, after it made new sockets, and the core connects again.

The app and the Tailscale in the Linux (below) are two devices.

## The Linux

The kernel mounts three disks (`guest/initramfs-init`) and starts the systemd of the system:

| Disk | What | Who replaces it |
|---|---|---|
| `host.img`, in the app | Drivers, Tailscale, helpers and their units, at `/run/pytty` | An update of the app |
| `koppi.qcow2` | The system: Ubuntu, all tools, `tyttyy` | A download in the app |
| `home.qcow2` | `/home` | Nobody |

- `systemctl`, `apt` and `sudo` work as on a server. Changes outside the home stay until the next download.
- `podman` runs containers in the Linux, without root.
- No KVM and no GPU. Programs for x86 do not run.
- The network goes out through the app. A TCP port from 1024 up that a program in the Linux listens
  on is open on the phone too: Safari shows a development server at `http://localhost:3000`, and the
  globe above the terminal lists the servers. Other apps on the phone can connect to these ports,
  other computers cannot. Port 9092 (`tyttyy listen`) is left out.
- `/run/pytty` exists only on the phone. A unit of the image that is only for servers has
  `ConditionPathExists=!/run/pytty`.
- `VirtualMachine.start()` starts it on demand. After `stop()` QEMU waits for the next start and keeps its
  memory until the app ends.

### The system

The app does not have it, because it has the name and the tools of the user in it. Make it from a koppi image
for arm64, and put both files into one folder of an HTTP server that knows ranges, such as one in the
tailnet:

```sh
koppi image export koppi-arm64.tar.zst --arch arm64
apps/ios/guest/system-image.sh koppi-arm64.tar.zst <folder>   # needs docker or podman
```

The user name and the home path come from the image, so the app has no setting for them.
In the app write the address of the `.json`, or choose the `.qcow2` in the Files app. The download goes on
after a pause or a restart of the app, and its checksum must be right. The new system is in use from the next
start of the app on. When it does not start, the app goes back to the one before.

The image needs a user with the id 1000 and a home in `/home`, `/usr/local/bin/tyttyy`, and no files
in the home: a new home disk is empty.

### From the Debian of earlier versions

The home disk stays. At the first start `/home/dev` gets the name of the new user (`guest/home`), with a link at the
old path, and the conversations of Claude Code move with it. The old `system.qcow2` stays until the user
deletes it in the settings.

## The conversation of an agent

The terminal of an agent is hard to read on a phone. A terminal with Claude Code, Codex or Antigravity shows its
conversation first ([docs/read.md](read.md)), and the button with the speech bubble changes between the two. The choice
stays for the session (its machine and its id in `tyttyy`).

- `ReadView` lies over the `TerminalView`, beside it and not in it, so that the pages, the size of the session and the focus stay the same. In it are
  the page `read.html` of `apps/web/page` and a native composer bar with attach, paste, the message field, send, and a hide-keyboard button while the keyboard is open. Terminal mode keeps its own `KeyBar` with terminal keys only.
- The attach button also has the commands of the agent, from `[agent_commands]` in the config of the phone. "Edit Commands…"
  changes them; the list of the web page of a computer is another one. The page sends one back to the app only when the agent asks nothing: the Enter would be the answer.
- `PageFiles` gives the page only the files of the app (`pytty-page:`). The page has no network and no navigation: its links
  and paths go to the app as messages. A link then opens as one of the terminal does.
- The terminal of the user and those next to it have a live reader (`pytty_app_read_open`), so that a swipe shows a
  conversation at once. Those next to it read their screen only when it is quiet. Until the first answer the page has a
  spinner.
- *Reply* in the menu of a selected text puts the text into the message as a quote (`>`).
- When it is not certain which conversation the terminal has, the terminal shows. The button then tells why. The conversation
  comes by itself when it is certain.
- The keyboard opens with the conversation. After the user closed it, it stays closed in the other tabs too, until a tap on the
  field or on the button with the speech bubble. Paste, photos and files go into the field.
- A swipe to the side on the text turns the page. A table or code that is wider than the screen goes to the side itself.

### Talk

The button with the wave starts `Talk`: it reads aloud what comes from then on, and what the user says goes to the agent
after a silence of 1.8 seconds.

- It reads the answers of the agent without code, tables as text, errors, and the questions with their numbered choices.
  Of the steps between it reads one at a time, and only when nothing else waits. *Skip* ends what it reads.
- A question takes only the number or the whole text of a choice. It asks again after anything else, because a message
  would answer the question in the terminal with the choice that is marked there. For the same reason it sends nothing
  while the agent waits for something that the page does not understand. A koppi that asks for access
  is only announced: the answer needs a tap.
- `Hearing` is the dictation of iOS (`DictationTranscriber`) and works on the device. iOS gets the language when the
  device does not have it. *Spoken Language* in the settings is the language of the phone without a choice.
- The voice is the best one that the phone has for the language of the text. Better ones than the usual one are in the
  settings of iOS.
- It does not listen while it speaks, so that it does not hear itself. It ends when the button is tapped, on another page,
  in the background and at a phone call. What the user said until then stays in the field.
- The simulator has no dictation. The step `heard:<text>` says something there.

## Tailscale in the Linux

The programs in the Linux do not see the tailnet of the app. For them, such as SSH to a server that has no
`tyttyy`, the Linux has Tailscale of its own. It runs only when somebody logged in. `ts`
(`guest/ts`) needs little typing:

| Command | Does |
|---|---|
| `ts me@box:2222` | Connects with SSH, and remembers the user and the port |
| `ts box`, `ts` | Connects again, `ts` to the last machine |
| `ts ls` | The machines that are online |
| `ts key` | Shows the public key |

The first time it also logs in to Tailscale (the link goes to the clipboard of the phone) and makes
an SSH key. Every machine of the tailnet can read the public key at `http://iphone/key`, so that a
machine can add it without a password.

The login is on the home disk (`/home/.tailscale`), so a new system keeps it.

## Fast and slow

QEMU compiles the code of the guest (JIT), which iOS allows only to an app that a debugger
attached to. [StikDebug](https://github.com/StikDebug/StikDebug) does that on the phone: the app
opens it at each start and waits. StikDebug is not in the App Store: sign its `.ipa` yourself. It
needs a pairing file and a loopback VPN, both set up in its settings. Without it (or with *Use StikDebug* off) the app uses an
interpreter, which is many times slower.

## Background

With *Run in the Background* on, agents go on while the phone is locked. When iOS needs the memory
it ends the app, and with it the Linux and its programs. The disks stay.

## Build

Needs a Mac with Xcode 26, XcodeGen, cbindgen and Docker on arm64.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
just ios guest                   # the part of the Linux in the app, once
just ios build                   # for the simulator
just ios build check             # for a phone, not signed: only to see that it builds
just ios install <phone>         # signed, on a phone
```

To sign, write the team into `apps/ios/Config/Local.xcconfig` (not in git):

```
DEVELOPMENT_TEAM = ABCDE12345
```

`PYTTY_ENTITLEMENTS = PyTTY.entitlements` in the same file asks for more memory. The provisioning
profile must have these entitlements.

## TestFlight (remote/Tailnet-only build)

The `PyTTYStore` target builds the app without QEMU, StikDebug, the embedded Linux, or the silent
audio background mode so it can be distributed through External TestFlight and the App Store. It
connects to other computers in the user's tailnet that have `[cluster]` enabled.

```sh
just ios store-check   # unsigned device build + bundle checks (no QEMU, no UIBackgroundModes, PrivacyInfo.xcprivacy)
just ios archive       # signed Release archive -> apps/ios/build/PyTTYStore.xcarchive
just ios testflight    # archive + upload to App Store Connect / TestFlight
```

Set `BUILD_NUMBER`, `PYTTY_TEAM_ID`, and `PYTTY_BUNDLE_ID` as needed. For non-interactive signing and
upload, set `ASC_KEY_PATH`, `ASC_KEY_ID`, and `ASC_ISSUER_ID` to an App Store Connect API team key.
Over ssh the login keychain is locked: `PYTTY_APP_PROFILE` (the name of an App Store profile), `PYTTY_KEYCHAIN` and
`PYTTY_KEYCHAIN_PASSWORD_FILE` sign with the distribution certificate in a keychain of its own instead.

## Test in the simulator

The simulator needs no window: `xcrun simctl` starts the app and takes the screenshots. Debug
builds read these variables (`SIMCTL_CHILD_` in front, for `simctl launch`):

| Variable | Effect |
|---|---|
| `PYTTY_STEPS` | Input, one step a line: `type:<text>`, `enter`, `ctrl:<letter>`, `shift-tab`, `new-tab`, `new-tab:<machine>`, `new-agent`, `new-space:<machine>`, `machine:<name>`, `space:<name>`, `tab:<index or last>`, `close-tab`, `move-tab:<machine>`, `favorite`, `talk`, `heard:<text>`, `quote:<text>`, `keyboard:<on or off>`, `rotate:<landscape or portrait>`, `machines`, `search`, `search:<text>` (goes to the first result), `settings`, `devices`, `allow:<device>`, `forbid:<device>`, `login`, `logout`, `vm-stop`, `vm-start`, `vm-download:<url>`, `wait:<seconds>` |
| `PYTTY_SYSTEM` | The address of a system, downloaded when there is none |
| `PYTTY_SLOW=1` | The interpreter |
| `PYTTY_SETTINGS=1`, `PYTTY_MACHINES=1` | The settings or the machines are open at the start |
| `PYTTY_KERNEL`, `PYTTY_CPU`, `PYTTY_ACCEL` | Replace these arguments of QEMU |
| `PYTTY_PEERS` | Without a tailnet: the other pyttys as `127.0.0.1:<port>`, with a comma between them. All connections go to ports of the Mac |
| `PYTTY_TAILNET_SERVER` | The control server instead of that of Tailscale, such as a Headscale for tests |
| `PYTTY_TAILNET_PROBE` | `<host>:<port>` of an echo server: `probe.log` gets the time, the memory and the speed |

The library sends to the control server from the physical network of the Mac. A server that the Mac reaches
through its own VPN needs a tunnel to `127.0.0.1`.

`tailnet.log` (Debug builds), `console.log` (Linux) and `qemu.log` (QEMU and the core) are in the caches directory of the app.

The simulator maps the compiled code once (`split-wx=off`), because Linux does not start there with
two mappings. A phone needs two, so test each change of QEMU on a phone too.

`just ios ui-test` uses the app as a user does (`UITests/`), with real touches and the keyboard of iOS: a shell, an agent,
`vim`, `less` and `htop` on another machine, held keys, paste, links, pages, rotation and the background. Run it before
each build for a phone, and look at the pictures that it leaves. It needs no window, and:

- A simulator (`PYTTY_UI_SIMULATOR`, `pytty-ui` without it) where the app is logged in to a test tailnet
  (`PYTTY_TAILNET_SERVER`; the step `login` of `PYTTY_STEPS`).
- A machine there (`PYTTY_UI_MACHINE`, `desk` without it) with a pytty of the cluster, the phone in its list of devices,
  these programs, `python3`, and `~/work/long.txt` with the lines `line 1` to `line 400`. `claude` starts without a login
  when `ANTHROPIC_API_KEY` has any value and `~/.claude.json` has it as approved. Instead of the pytty of the cluster
  the machine can be in `[[hosts]]` of the app.
- `tyttyy` 1.5 there, and `apps/web/test/agents.py` as `~/agents/claude`, `~/agents/codex` and `~/agents/agy`: false agents
  with conversations that they make up, for the tests with `Conversation` in the name.
- `PYTTY_UI_SHOTS`: the folder for the pictures. `PYTTY_UI_SLEEP`: seconds in the background, 90 without it. `PYTTY_UI_APPEARANCE=dark`.

`just ios ui-test testPages testPaste` runs only these. `MachinesTests` (`just ios ui-test MachinesTests/testPriorityAndMove`)
needs no tailnet, but the machines of the test `machines_for_a_phone` of `pytty-core`, on the Mac or through
`ssh -R 9091:127.0.0.1:19091 -R 9092:127.0.0.1:19092 -R 9093:127.0.0.1:19093`, and `main` in `[[hosts]]` of the app with
`transport = ["tcp", "127.0.0.1:9093"]`. `PYTTY_UI_BUNDLE` is the identifier of the app.

`just ios test` runs the tests of `tailnet/` on the Mac.
