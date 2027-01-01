// The app as a device of a tailnet, without the VPN of iOS (tailnet.go, docs/ios.md).
// Strings are UTF-8. The caller frees each `char *` that a function returns.
#pragma once
#include <stdint.h>

/// Runs on any thread: something in `tailnet_status` changed.
typedef void (*tailnet_changed_fn)(void);
/// Runs on any thread, and can wait: 0 when the user does not let this device of theirs in. `again` is 1
/// for a connection that is open.
typedef int (*tailnet_allowed_fn)(const char *name, const char *id, int again);
/// Runs on any thread for each connection that a device of the same user opened. Takes `fd`.
/// `address` (ip:port), the full `name` in the tailnet and the stable `id` of the device are valid
/// during the call.
typedef void (*tailnet_accept_fn)(int fd, const char *address, const char *name, const char *id);

/// Joins with the state in the folder `dir`, which the function makes. `control` is empty for the
/// server of Tailscale, `log` is a file or empty. Returns at once; later calls do nothing.
void tailnet_start(const char *dir, const char *name, const char *control, const char *log,
                   tailnet_changed_fn changed);
/// JSON: {"state", "login_url", "error", "name", "address", "login", "devices": [{"name", "full_name",
/// "id", "address", "online", "mine", "os"}]}, `id` is the stable one. `state` is that of Tailscale ("NeedsLogin", "Running", ...).
char *tailnet_status(void);
/// Asks for a `login_url`.
void tailnet_login(void);
void tailnet_logout(void);
void tailnet_set_name(const char *name);
/// Connects to "host:port" and returns a socket, or -1 and the reason in `error` (can be NULL). Blocks.
int tailnet_dial(const char *address, int timeout_ms, char **error);
/// Accepts connections to `port` from the other devices of the same user, also after a new login.
/// Asks `allowed` for each one, and then every 20 s, and ends the connection when it says no.
/// An error goes to the status.
void tailnet_listen(uint16_t port, tailnet_allowed_fn allowed, tailnet_accept_fn accept);
/// The app is in the foreground again: iOS can have ended the sockets while it slept. After a long
/// sleep it then also ends the connections that it had, so that their owners make new ones.
void tailnet_wake(int slept_long);
/// The network changed; `interface` is the one that has it now ("en0"). iOS does not tell the library.
void tailnet_network(const char *interface);
/// The port on 127.0.0.1 of a SOCKS5 server that connects through the tailnet, with the user "pytty"
/// and `password`. 0 before the login.
int tailnet_proxy(char **password);
