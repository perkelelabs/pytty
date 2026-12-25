# Several pyttys

Each pytty of a user shows the same machines, spaces and tabs (ADR 0041). This page is the contract
between the parts.

## Names and ports

| Port | Who answers | What |
|---|---|---|
| 9090 | pytty with `[web]` | the web page, HTTPS |
| 9091 | pytty with `[cluster]` | the members |
| 9092 | `tyttyy listen` | the sessions of the machine |

- A member and its machine have one name, such as `x` or `main`: `[cluster] name`, else the host name
  up to the first dot. The core keeps `None` for the machine of this computer. Everything that goes to
  another member has the name.
- Each server listens on 127.0.0.1. `tailscale serve` brings it to the tailnet, so that no firewall
  rule is necessary. For 9091 and 9092 it is
  `tailscale serve --bg --tcp=<port> --proxy-protocol=2 tcp://127.0.0.1:<port>`: the first bytes
  of a connection are then a PROXY protocol v2 header with the address of the other device.
- **Who gets in:** the server asks the LocalAPI of Tailscale who the address is (`GET
  /localapi/v0/whois?addr=<ip:port>` on the socket of `tailscaled`). The login must be `owner`, and a
  node with tags has no login. No header, no answer or another login: close, without a reason.
  The web page gets the login from the header `Tailscale-User-Login`, and asks `whois` about the
  address in `X-Forwarded-For` for the list of devices. `tailscale serve` sets both itself. A request without
  exactly one address there is refused.
- **Which devices:** one login can have many servers, and each would get a shell on every machine. So a
  computer has a list of the devices that get in, in `~/.config/tyttyy/devices`
  (`$XDG_CONFIG_HOME/tyttyy/devices`, on Windows `%APPDATA%\tyttyy\devices`). `tyttyy listen` and pytty
  read the same file, for all three ports. See [The list of devices](#the-list-of-devices).
- On Linux a server also refuses a connection that another user of the same machine made: he could write any
  address in the header. The sender must be root, the user of `tailscaled` or the own user
  (`/proc/net/tcp` has the user of each connection).

## The list of devices

One device in each line, a `#` starts a comment:

```
nAbCdEf123CNTRL    # phone
laptop
```

- An entry is the stable id of the device, its MagicDNS name (`laptop.<tailnet>.ts.net`) or the first part
  of that name. They come from the whois answer (`Node.StableID`, `Node.Name`), never from the host name
  that the device reports. The id is the safest: another device of the owner can get a name that became free.
- Each server reads the file again for each new connection (the web page for each request), and for each
  open one at least every 20 s, with the ping. A device that leaves the list loses its open connections,
  also a WebSocket. Only the connection ends: the sessions and what runs in them go on.
- No file: all devices of the owner get in, and the log says so at the start. An empty file, one that cannot be
  read, or one that goes away while the server runs: nobody gets in, and open
  connections end. A file that is gone for less than a second does nothing: some editors write it that way.
- A Flatpak needs `--filesystem=xdg-config/tyttyy:ro`. When it cannot see the folder, nobody gets in,
  because there can be a list. Create the folder when there is none.
- It is only about devices that connect to this computer. A connection that pytty itself makes needs an address
  in the tailnet and the same owner, not the list: a laptop can use a server that gets no shell on the
  laptop. Then the laptop must connect to that server, because the server cannot connect to the laptop.
- A refusal closes the connection without a reason. The log has the name and the id of the device.

In the code it is `pytty_pty::devices::check(name, id)`, after the check of the owner and the tags, `check_again(name, id)`
at each ping of an open connection (it can wait a second, so not on a UI thread), and `describe()` for the log at the start.

## The sessions (9092)

`tyttyy listen` speaks the client protocol of `tyttyy serve` ([protocol](https://github.com/perkelelabs/tyttyy/blob/main/docs/protocol.md),
[setup](https://github.com/perkelelabs/tyttyy/blob/main/docs/listen.md)). The core connects to it with the
transport `["tcp", "<address>:9092"]`. It sends a ping every 20 s, and 60 s of silence end the connection on
both sides.

Version 1.3 has streams inside this one connection, for the links of programs on another machine.
`TyttyyConnection` in `pytty-pty` (`tyttyy/streams.rs`) has them as calls that wait, so they are not for the UI
thread:

| Call | Gives |
|---|---|
| `supports_streams()` | Whether the machine has version 1.3. On an older one the calls give `Unsupported` |
| `open_port(port)` | A `RemoteStream` to a port on the loopback of the machine, for the link of a program there |
| `put_file_from(name, data, size)` | Writes a new file there. Works with each version |

A `RemoteStream` is like a `TcpStream`: `Read` and `Write` (also of a `&RemoteStream`), `try_clone`,
`shutdown_write`, `close`, `set_read_timeout`. It ends with an error when the connection does: open it
again after that. All streams of a connection together bring at most about 512 KiB ahead of what
the terminals show, so a download does not stop the typing.

## Configuration

```toml
[cluster]
enabled = false
name = "x"                    # default: the host name
owner = "me@example.com"      # default: the login of this device in Tailscale
peers = ["main"]              # tailnet names; one is enough, the rest is learnt

[web]
enabled = false
port = 9090
```

Each member that is known is a machine in the sidebar, with the transport
`["tcp", "<address>:9092"]`. An entry in `[[hosts]]` with the same name wins.

## The protocol of the members (9091)

One TCP connection for each pair, kept open. Each message is a frame: `u32` little-endian length,
then JSON, at most 16 MiB. Unknown keys and message types are ignored.

- `hello`: `{"t":"hello","proto":1,"id","name","members":[{"id","name","address","seen"}]}`. Both send it
  first. `id` is random, made once, in the state directory. `address` is a tailnet name or IP.
- `state`: `{"t":"state","state":{...}}` the full state, after `hello` and after a reconnect.
- `change`: `{"t":"change","state":{...}}` only what changed. A member passes on what was new to it.
- `ping` every 20 s; no message for 60 s ends the connection.

The state is a set of records (spaces, tabs) that merges without a history of the pairs: each
field has a stamp (a logical clock and the id of the member), the higher stamp wins, and a removed
record stays as a tombstone for 30 days. To merge is commutative, associative and idempotent. A session
without a tab gets one with an id made from the machine and the session, so that two members that find
it make the same tab.

## The windows of one pytty

The windows of a pytty and its browsers show one set of spaces. Each has its own space, tab, focus and
zoom. A session has one size: that of the view that the user used last.
