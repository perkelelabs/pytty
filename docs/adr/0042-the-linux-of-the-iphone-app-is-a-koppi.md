# The Linux of the iPhone app is a koppi

Status: accepted. Changes ADR 0040 for the system in the guest: it has systemd.

The Linux in the app was a Debian made only for the app, so the phone had other tools, another user
and other paths than the other machines of the user. Now it starts the same image as they do: a
koppi, Ubuntu with systemd from the recipe of the user.

## Decision

- The app has the kernel, a first process and a small read-only disk with drivers and helpers
  (`host.img`). The system is a disk that the user downloads, and the home directory is another one.
- The first process mounts the disks and runs the systemd of the image with `container=podman`, as a
  container manager does. The image is not changed for the phone. What only the phone needs comes from
  `host.img` through `/run`.
- A new system replaces the disk of the old one. The home disk stays.

## Considered Options

Time until the terminals answer, with 2 GB and 4 processors in emulation on an Apple M5, and the
memory of QEMU then:

| | JIT | Interpreter | Memory |
|---|---|---|---|
| Debian with a script as process 1 (before) | 2.3 s | 18 s | 370 MB |
| The koppi started directly | 5.6 s | 45 to 49 s | 540 MB |
| The koppi in podman in a Debian | 8.2 s | 59 s | 760 MB |

- podman in the guest. Rejected: slower, and it stores the image a second time. The user sees no
  difference.
- The layers of the image as the download. Rejected: to unpack several GB in emulation takes minutes and
  twice the space. A finished disk starts at once.
- The system in the app. Rejected: it has the name of the user and the tools of the user in it, and
  each update of the app would be larger by more than 1 GB.

## Consequences

- Without a download there is no Linux. The other machines work without it.
- `podman` in the Linux runs in the Linux itself, at the socket where a server has that of its host.
- The home of the image must be in `/home`, and its user has the id 1000.
