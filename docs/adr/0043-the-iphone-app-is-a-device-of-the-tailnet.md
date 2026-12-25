# The iPhone app is a device of the tailnet itself

Status: accepted.

The app connects to the other computers of the user through Tailscale. iOS allows one VPN at a time,
and StikDebug, which makes the Linux in the app fast, needs that place for its own (ADR 0040). So the app
cannot rely on the Tailscale app.

## Decision

- The app has Tailscale in its process: `tsnet`, the library of Tailscale in Go, with the network
  stack in user space. It is a device of its own, with a name, a login and keys.
- The binding to C is ours (`apps/ios/tailnet`), about ten functions. A connection is one end of a
  socket pair, so the core and the Linux see an ordinary file descriptor.
- An incoming connection must come from a device of the same user, without tags. The library asks
  Tailscale who it is, for each connection.
- The version of Tailscale and of Go is pinned, and the build downloads Go with a checksum.

## Considered Options

- The Tailscale app. Rejected: it and StikDebug take turns in the VPN settings by hand.
- `libtailscale` with `TailscaleKit`, the binding of Tailscale. Rejected: it gives no login page, no logout and no
  user of a caller without an HTTP server on a local port.
- The Tailscale in the Linux of the app. Rejected: the Linux must run before any other machine
  can show its terminals, and it is slow in emulation.

## Consequences

- The app is about 18 MB larger, and uses about 20 MB more memory after the login.
- Other programs on the phone, and those in the Linux, do not see the tailnet of the app.
- An update of Tailscale needs a new build of the app.
