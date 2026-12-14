# Send-to-terminal keybindings and default word movement

Status: accepted. Extends ADR 0033.

By default, `ctrl+left` and `ctrl+right` send `ESC b` and `ESC f` on the primary screen while kitty keyboard flags are off, so word movement works over SSH without remote shell bindings. Custom send-to-terminal bindings use `send_escape:`, `send_text:`, and `send_hex:` (with an optional `primary:` prefix) in global `[keybindings]` and in per-profile `[profiles.<name>.keybindings]`.

## Decision

- `ctrl+left` defaults to `primary:send_escape:b` and `ctrl+right` defaults to `primary:send_escape:f` on Linux, Windows, and macOS.
- Three send action kinds match iTerm2:
  - `send_escape:<value>` sends `0x1b` followed by the literal UTF-8 bytes of `<value>` (no backslash unescaping).
  - `send_text:<value>` sends UTF-8 bytes after decoding `\n`, `\r`, `\t`, `\e`, `\0`, `\xHH`, and `\\`.
  - `send_hex:<value>` sends space-separated hex bytes (`1b 62` or `0x1b 0x62`).
- Prefixing any send kind with `primary:` restricts the binding to the primary screen while kitty keyboard flags are off (`!alt_screen && !kitty_keyboard_active`). Without `primary:`, a user send binding is always active (including on the alternate screen and inside remote `tmux`).
- Global `[keybindings]` accepts both built-in actions and send bindings on single chords and two-chord key sequences.
- Per-profile `[profiles.<name>.keybindings]` accepts single chords only, and only send bindings or `unbind`. Profile send bindings override global send bindings and built-in defaults (consistent with every other profile field in kukka), while global app actions still take priority over profile send bindings.
- When importing from iTerm2, if `GlobalKeyMap` and a profile's `Keyboard Map` bind the same chord differently, the importer drops the shadowed profile entry to preserve iTerm2's global-wins behaviour.

## Considered Options

- Always send `ESC b` and `ESC f` on `Ctrl+Left` and `Ctrl+Right`, including on the alternate screen. Rejected: full-screen TUI programs (`vim`, `neovim`, `nano`, `emacs -nw`, `btop`, `lazygit`) expect xterm `^[[1;5D` / `^[[1;5C` or kitty keyboard sequences.
- Keep `Ctrl+Left` and `Ctrl+Right` unbound by default and require shell configuration. Rejected: SSH sessions to remote hosts without custom `.zshrc` or `.inputrc` bindings then fail to move by word.
- Separate TOML sections or inline tables for send bindings and primary-screen scope. Rejected: keeping `[keybindings]` and `[profiles.<name>.keybindings]` as `BTreeMap<String, String>` avoids schema churn and keeps built-in defaults and user entries in one representation.
- Allow built-in app actions and two-chord key sequences in `[profiles.<name>.keybindings]`. Rejected: menu bar shortcuts and ADR 0029 key-sequence conflict rules stay global and unambiguous when per-profile tables hold only single-chord send bindings and `unbind`.

## Consequences

- `Ctrl+Left` and `Ctrl+Right` move by word in bash, zsh (Emacs mode), fish, Python REPL, and gdb over SSH with no remote setup.
- `zsh` vi-mode runs on the primary screen, so `ESC b` leaves insert mode unless the user unbinds `ctrl+left` globally or in a profile.
- Remote `tmux` uses the alternate screen, so the primary-screen default does not fire inside remote `tmux`; a user who wants `ESC b` / `ESC f` inside remote `tmux` can uncheck "Only on primary screen" in Settings (writing `"ctrl+left" = "send_escape:b"`).
- On macOS, Mission Control captures `Ctrl+Left` and `Ctrl+Right` at the OS level unless disabled in macOS System Settings -> Keyboard Shortcuts -> Mission Control.
- Frontends check `Workspace::key_is_bound_in(pane, event)` (`kukka_app_key_is_bound_in`) so OS input methods do not swallow active global or per-profile send bindings.
