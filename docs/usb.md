# USB devices of the machines

[ubik](https://github.com/perkelelabs/ubik) brings a USB device that is plugged into one computer to another one, as a real
device in `/dev`. pytty shows where each device is, and moves it. An agent in a koppi sees only the device in `/dev`:
neither the koppi nor its rights know of ubik.

- The core asks each connected machine with a short command in a session of `tyttyy` (`TyttyyConnection::run`) that no list
  shows: `ubik ls --plain`. A machine without `ubik` is left out. `pytty_core::usb` merges the answers.
- To a machine: `ubik take <name> --for anyone` there, after a `release` at the machine that had it. Each project can take over
  a device of `anyone`. Home: `ubik release <name>`.
- A computer that sleeps has its devices with it: they show, but cannot move.
- `pytty_app_usb_devices` gives JSON: `machines` (those that can use a device from afar), `problem`, and `devices` with `name`,
  `what`, `home` (the computer where it is plugged in, when it answers itself), `at` (the machine that uses it, or null at
  home), `who` (the project there), `path`, `plugged` and `ready` (it can move).

The iPhone app has it in *Machines*, *USB Devices*. A device that a project uses moves only after a question.
