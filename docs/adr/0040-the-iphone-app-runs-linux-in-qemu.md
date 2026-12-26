# The iPhone app runs Linux in QEMU inside its own process

Status: accepted. Changes ADR 0039, which rejected an app for iOS. ADR 0042 changes the system in the guest.

A coding agent must work on the phone itself, without another computer. iOS gives apps no processes
and no hypervisor, so the app loads QEMU as a library and runs Debian in it. The app is for users who
sign it themselves, because the App Store does not allow what makes it fast.

## Decision

- QEMU comes as frameworks from a pinned release of UTM. One compiles the code of the guest and needs
  a debugger that attaches at the start (StikDebug). The other interprets and runs always.
- The core sees the guest as a machine that runs `tyttyy`, over a Unix socket that QEMU connects to a
  virtio serial port.
- The guest has a script as process 1, not systemd, because emulation makes the boot slow.

## Considered Options

- Emulation of the system calls (iSH, a-Shell). Rejected: many programs, also Node, do not run.
- SSH or a TCP port to the guest. Rejected: every app on the phone can connect to a local port.
- `pytty-ptyd` in the guest. Rejected: it passes file descriptors, which do not leave the guest.
- A QEMU build of our own. Rejected for now: UTM keeps the patches for iOS, and its build is large.

## Consequences

- The app contains GPL software. Who gives the app to others must give its sources too.
- When iOS ends the app, the programs in the guest end.
