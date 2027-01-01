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
  computer has a list of the devices that get in, and without the list nobody does. It is in `~/.config/tyttyy/devices`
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
- Nobody gets in, and open connections end, when there is no file, when it is empty, when it cannot be read,
  or when an entry has not the form of a name or an id. The log says so at the start. A file that is
  gone for less than a second does nothing: some editors write it that way.
- A Flatpak needs `--filesystem=xdg-config/tyttyy:ro`. When it cannot see the folder, nobody gets in,
  and the log says that the sandbox is the reason. Create the folder when there is none.
- It is only about devices that connect to this computer. A connection that pytty itself makes needs an address
  in the tailnet and the same owner, not the list: a laptop can use a server that gets no shell on the
  laptop. Then the laptop must connect to that server, because the server cannot connect to the laptop.
- A refusal closes the connection without a reason. The log has the name and the id of the device, the file, and
  the line that lets the device in:

  ```
  phone.tail1.ts.net (id nAbCdEf123CNTRL): no device is listed in /home/me/.config/tyttyy/devices, so nobody gets
  in. To let it in, add the line: nAbCdEf123CNTRL    # phone.tail1.ts.net
  ```

In the code it is `pytty_pty::devices::check(name, id)`, after the check of the owner and the tags, `check_again(name, id)`
at each ping of an open connection (it can wait a second, so not on a UI thread), and `describe()` for the log at the start.
`is_listed` and `set_listed` are for a switch in the settings of an app.

## The sessions (9092)

`tyttyy listen` speaks the client protocol of `tyttyy serve` ([protocol](https://github.com/perkelelabs/tyttyy/blob/main/docs/protocol.md),
[setup](https://github.com/perkelelabs/tyttyy/blob/main/docs/listen.md)). The core connects to it with the
transport `["tcp", "<address>:9092"]`. It sends a ping every 20 s, and 60 s of silence end the connection on
both sides.

A session has one size, that of the client that sent one last, and nobody hears of the change of another client. So the
first input after a pause of a second sends the size of its view again: the program follows the pytty that the user
types in. A client whose view gave the session no size (a preview, a pytty without a window, a terminal that was made
before its machine answered) sends none, and draws the terminal in the size that the session has.

Version 1.3 has streams inside this one connection, for the links of programs on another machine.
`TyttyyConnection` in `pytty-pty` (`tyttyy/streams.rs`) has them as calls that wait, so they are not for the UI
thread:

| Call | Gives |
|---|---|
| `supports_streams()` | Whether the machine has version 1.3. On an older one the calls give `Unsupported` |
| `open_port(port)` | A `RemoteStream` to a port on the loopback of the machine, for the link of a program there |
| `put_file_from(name, data, size)` | Writes a new file there. Works with each version |

`PortForward::start(connection, port)` listens on the loopback here, on the same port when it is free, and sends each
connection through `open_port`. `Workspace::open_machine_port(pane, port)` keeps one for each port of a machine until
the last pane that asked for it closes.

A link to `localhost`, `127.0.0.1`, `0.0.0.0` or `[::1]` in a pane of another machine uses it. On Linux, macOS and
Windows (`Workspace::set_opens_machine_ports`) the core opens the port and gives the browser the address on this
computer. When another server here has the port, the link gets a free one. The rules of `[[links.open]]` see the address
with the port here. The iPhone app and the web page handle such links themselves ([ios.md](ios.md), [web.md](web.md)).

A `RemoteStream` is like a `TcpStream`: `Read` and `Write` (also of a `&RemoteStream`), `try_clone`,
`shutdown_write`, `close`, `set_read_timeout`. It ends with an error when the connection does: open it
again after that. All streams of a connection together bring at most about 512 KiB ahead of what
the terminals show, so a download does not stop the typing.

Version 1.4 gives a program one answer although several computers show its terminal. Each pytty sends what its
terminal says by itself (`InputSource::Terminal`: replies to queries, focus reports, the clipboard for OSC 52)
apart from what the user does (`InputSource::User`: keys, pastes, mouse reports, the text of triggers).
`tyttyy` passes on the first kind only from the pytty that was used last: the one that typed, got the focus or
changed the size of the terminal. With several versions:

| | |
|---|---|
| A session that started before the update of `tyttyy` | The program gets all answers until the session ends. vim can take the second one as keys |
| A pytty or a `tyttyy` server before 1.4, and `tyttyy attach` | Its answers always reach the program |

Version 1.5 finds and reads the log of the agent in a session, for [read.md](read.md). `tyttyy` decides on
its own machine which file that is and reads no other one; pytty never gives it a path.

Version 1.7 carries one line to the control socket of the program in a session, for the koppi of an agent ([read.md](read.md)).

| Call | Gives |
|---|---|
| `agent_log(session, hint, known, wait)` | An `AgentLog`: how certain it is, the agent, its conversation, the file and its size, and what the agent says of itself. Waits until it is not `known` any more |
| `read_log(session, file, from, len)` | A `RemoteStream` with a part of the `file` of an `AgentLog` |

On an older machine both give `Unsupported`.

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
`["tcp", "<address>:9092"]`. An entry in `[[hosts]]` with the same name wins. Its name must be that of
the member: with another name the machine shows two times.

pytty asks Tailscale through the socket of `tailscaled`:

| System | How |
|---|---|
| Linux | `/run/tailscale/tailscaled.sock`. The answers to `whois` and `status` need no root |
| Flatpak | the same, with `--filesystem=/run/tailscale` and `--share=network`, and `--filesystem=xdg-config/tyttyy:ro` for the list of the devices |
| macOS, `tailscaled` of Homebrew | `/var/run/tailscaled.socket` |
| macOS, the Tailscale app (App Store or standalone) | no socket that others can use: the program inside `/Applications/Tailscale.app` answers |
| Windows | `C:\Program Files\Tailscale\tailscale.exe` answers |
| iPhone | the app is a device of the tailnet itself, and has its own check (`Gate`) |

Without access to Tailscale nobody gets in. pytty can still connect to others, but only to addresses of a
tailnet, and `owner` must be set.

## The protocol of the members (9091)

One TCP connection for each pair, kept open. Each message is a frame: `u32` little-endian length,
then JSON, at most 16 MiB. Unknown keys and message types are ignored.

- `hello`: `{"t":"hello","proto":1,"id","name","members":[{"id","name","address","seen"}]}`. Both send it
  first. `id` is random, made once, in the state directory. `address` is a tailnet name or IP.
- `state`: `{"t":"state","state":{...}}` the full state, after `hello` and after a reconnect.
- `change`: `{"t":"change","state":{...}}` only what changed. A member passes on what was new to it.
- `members`: `{"t":"members","members":[...]}`, entries as in `hello`: a member that became known after the
  `hello`.
- `movers`: `{"t":"movers","machines":["main"]}`, the machines with a move command in the config of the sender. After the
  `hello`, when there are any, and when they change.
- `move` and `moved`: see [Moves](#moves).
- `ping` every 20 s; no message for 60 s ends the connection.

### Moves

A member without a move command, such as a phone, asks another one to move a tab with programs (ADR 0044). It asks the member
of the machine of the tab, else any other that has a command for the target, or for the machine of the tab when the
target is that member itself.

- `move`: `{"t":"move","number":1,"tab":"<shared id>","machine":"main","space":"<shared id>"}`. Without `space` the tab goes
  to the space with the name of its own.
- `moved`: `{"t":"moved","number":1,"space":"<shared id>"}` when it is done, or `{"t":"moved","number":1,"failed":"<reason>"}`.

The member that is asked runs its command as for its own user, and never asks a third one. The tab itself comes to all with
`change`. When the connection ends before the answer, the user hears that, and the move can still finish.

`address` of the own member in `hello` is the first IP of the device in Tailscale. When two members connect
to each other at the same time, both keep the connection that the member with the smaller `id` made. Of
two connections from the same side the newer one stays. A lost member is called again after 1 s, and then
after twice the time each time, up to 60 s. A device that the app only found in the tailnet, and that never
answered as a member, can have no pytty: there the time goes up to 15 min. It gets an attempt at once when it comes
online, when the network changes, and when the app opens or shows its machines.

The state is `{"spaces","tabs","sessions"}`. A session is `"<machine>/<id>"`, and each value that can change is
`{"at":[<ms>,"<member id>"],"is":...}`:

| Record | Fields |
|---|---|
| space | `place` (`machine`, `order`), `name` |
| tab | `place` (`space`, `order`), `title`, `favorite`, `nodes`: the split tree, each split before its two parts |
| session | `fate`: `open`, `ended` (its program ended), `closed` (a user closed it), `aside` (it has its own window on one computer, such as the hotkey window); `title`: dynamic reported pane title (`Option<String>`) |

A tab is shown while one of its sessions is not gone. So the `sessions` are the tombstones, and a tab that a
member changed without a network while another closed it stays closed. `order` is a text between those of the
neighbours. The clock is the time in ms, but always later than each stamp that the member has seen.

The state is a set of records that merges without a history of the pairs: each
field has a stamp (a logical clock and the id of the member), the higher stamp wins, and the record of
what is gone stays for 30 days. To merge is commutative, associative and idempotent. A session
without a tab gets one with an id made from the machine and the session, so that two members that find
it make the same tab: the id of the tab is that of the session, and its stamps are 0. It waits one second
before that, because the member that started the session says where it belongs.

- Each member keeps the state in `cluster.json` in its state directory, with the other members.
- A member that closes a tab ends its sessions, or does so when their machine answers again. Another one only
  takes the tab away.
- When a computer starts again, its programs are gone. Its pytty starts new ones, and they take the places of the
  old sessions in the tabs. A tab that another member closed meanwhile does not come back.
- Quitting pytty ends no session. Only **Quit and End Programs** ends those of this computer.
- Only sessions of `tyttyy` are shared. A tab of tmux or without `tyttyy` stays in its own pytty, and so do
  pinned panes. The order of the machines is also that of each pytty.

## The windows of one pytty

The windows of a pytty and its browsers show one set of spaces. Each has its own space, tab, focus and
zoom. A session has one size: that of the view that the user used last. After a restart one window comes
back; the others opened later show the same tabs.
