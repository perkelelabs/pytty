# iPhone app

`apps/ios` is pytty with a computer of its own: a Debian Linux that runs inside the app, so a
coding agent works on the phone. It is not for the App Store. Each user signs it with their own
developer account ([ADR 0040](adr/0040-the-iphone-app-runs-linux-in-qemu.md)). To use the
terminals of another computer from a phone, use [the web version](web.md).

## Parts

| Part | What it does |
|---|---|
| `Sources/VM/Qemu.c` | Loads QEMU from a framework and runs its main loop on a thread. An iPhone app cannot start processes |
| `Sources/VM/VirtualMachine.swift` | Disks, the arguments of QEMU, StikDebug |
| `Sources/VM/KeepAlive.swift` | Plays silence, so that iOS lets the app run in the background |
| `tailnet/` | Tailscale as a library in Go (`tsnet`), with the C functions of `tailnet.h` |
| `Sources/Tailnet` | The app as a device of the tailnet: login, devices, connections |
| `Sources/Terminal` | The view of a terminal, keys, touches, the key bar |
| `Sources/App` | Tabs, settings, the start screen |
| `guest/` | The Linux: a Dockerfile, process 1 and the two disks |
| `scripts/` | `fetch-qemu.sh` (QEMU from a pinned release of UTM), `build-tailnet.sh` (with a pinned Go, which it downloads), `build.sh` |

The Linux is a machine like any other to the core ([config.md](config.md#other-machines)), with
`transport = ["unix", "tmp/pytty.sock"]`. QEMU connects that socket to a virtio serial port, where
`tyttyy serve` answers. There is no TCP port for the terminals, because every app on the phone could connect to it.

A second serial port (`ports.sock`) carries the list of the ports that the Linux listens on
(`guest/ports`), and `Sources/VM/Ports.swift` opens them with the monitor of QEMU (`monitor.sock`).

## The Linux

- Debian 13 for arm64 with the kernel of Debian. `apt` works, and the user `dev` has `sudo`.
  Claude Code is in the home directory, so it can update itself.
- Process 1 is a small script (`guest/init`). There is no systemd, so `systemctl` does not work and
  services do not start by themselves.
- No KVM and no GPU. Programs for x86 do not run.
- Two disks in Application Support: `system.qcow2` and `home.qcow2`. An update of the app does not
  replace them. *Reset System* in the settings makes a new system disk and keeps the home directory.
- The network goes out through the app. A TCP port from 1024 up that a program in the Linux listens
  on is open on the phone too: Safari shows a development server at `http://localhost:3000`, and the
  globe above the terminal lists the servers. Other apps on the phone can connect to these ports,
  other computers cannot.

## Tailscale

The Linux has Tailscale of its own, next to the one VPN that iOS allows. `ts` (`guest/ts`) needs
little typing:

| Command | Does |
|---|---|
| `ts me@box:2222` | Connects with SSH, and remembers the user and the port |
| `ts box`, `ts` | Connects again, `ts` to the last machine |
| `ts ls` | The machines that are online |
| `ts key` | Shows the public key |

The first time it also logs in to Tailscale (the link goes to the clipboard of the phone) and makes
an SSH key. Every machine of the tailnet can read the public key at `http://iphone/key`, so that a
machine can add it without a password.

The login is on the home disk (`/home/.tailscale`), so *Reset System* keeps it. An update of the app
brings a new `ts` only with *Reset System*.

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

Needs a Mac with Xcode 26, XcodeGen, cbindgen, Docker on arm64 and the sources of `tyttyy`.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
just ios guest ~/dev/tyttyy      # the Linux, once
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

## Test in the simulator

The simulator needs no window: `xcrun simctl` starts the app and takes the screenshots. Debug
builds read these variables (`SIMCTL_CHILD_` in front, for `simctl launch`):

| Variable | Effect |
|---|---|
| `PYTTY_STEPS` | Input, one step a line: `type:<text>`, `enter`, `ctrl:<letter>`, `shift-tab`, `new-tab`, `wait:<seconds>` |
| `PYTTY_SLOW=1` | The interpreter |
| `PYTTY_SETTINGS=1` | The settings are open at the start |
| `PYTTY_KERNEL`, `PYTTY_CPU`, `PYTTY_ACCEL` | Replace these arguments of QEMU |
| `PYTTY_TAILNET_SERVER` | The control server instead of that of Tailscale, such as a Headscale for tests |
| `PYTTY_TAILNET_PROBE` | `<host>:<port>` of an echo server: `probe.log` gets the time, the memory and the speed |

The library sends to the control server from the physical network of the Mac. A server that the Mac reaches
through its own VPN needs a tunnel to `127.0.0.1`.

`tailnet.log` (Debug builds), `console.log` (Linux) and `qemu.log` (QEMU and the core) are in the caches directory of the app.

The simulator maps the compiled code once (`split-wx=off`), because Linux does not start there with
two mappings. A phone needs two, so test each change of QEMU on a phone too.
