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
  The web page gets the login from the header `Tailscale-User-Login`.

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
