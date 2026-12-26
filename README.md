# pytty

PyTTY ("Pyjama TTY", and Finnish for bucket/tub) is a terminal emulator with iTerm2's essential features on macOS, Windows and
Linux: tabs and splits, a hotkey window, profiles that switch automatically, shell
integration, search across panes, smart selection, inline images, tmux `-CC` integration
and scripting from the command line.

One shared Rust core does everything that is not platform UI (terminal emulation, PTYs,
configuration, layout, actions, search, shell integration), so every platform behaves the
same. Each platform gets a fully native frontend: AppKit on macOS, Win32 on Windows,
GTK 4 and libadwaita on Linux. Text is drawn by a shared GPU renderer with the platform's
own font rasterizer.

**Status: pre-release.** It is under active development, there are no published releases
yet, and the configuration format may still change. The build scripts can already produce a
macOS app bundle, Linux packages and a Flatpak (see the building docs).

## Highlights

- Configuration is one TOML file, reloaded when saved and edited by small native settings
  windows that keep your comments. No binary settings, no secrets in the config.
- Shell integration loads automatically into zsh, bash, fish, nushell and PowerShell:
  nothing to install.
- `pytty import iterm2` brings over iTerm2 profiles, colours, triggers and the hotkey
  window; `pytty import windows-terminal` brings over Windows Terminal profiles, schemes,
  key bindings and the quake window.
- A web page shows the same terminals in a browser, also on a phone, and `pytty-headless` is
  pytty for a computer without a screen ([docs/web.md](docs/web.md)).
- Scrollback has a memory budget: no unbounded memory growth.
- No built-in AI, now or later: pytty is a terminal, not an AI-enabled one. It has no assistant
  or chatbot of its own and sends nothing to a model. Coding agents such as Claude Code run in
  it like any other program.

## Building

Development happens on macOS: the macOS app builds natively, Windows is cross-compiled with
`cargo xwin`, and Linux builds and tests in a Docker image. See
[docs/building.md](docs/building.md) for prerequisites and commands, and the per-platform
notes in [docs/macos.md](docs/macos.md), [docs/windows.md](docs/windows.md) and
[docs/linux.md](docs/linux.md). To set up a Linux dev machine, see
[Linux dev machine](docs/building.md#linux-dev-machine).

## Documentation

| Document | What is in it |
|---|---|
| [User guide](docs/user-guide.md) | Using pytty: shortcuts, profiles, shell integration, search, scripting, migrating |
| [Configuration reference](docs/config.md) | Every option, generated from the schema |
| [Scripting](docs/scripting.md) | The `pytty` command line and its socket protocol |
| [Features and scope](docs/features.md) | What pytty covers of iTerm2, and what it leaves out |
| [Architecture](docs/architecture.md) | How the core, renderer and frontends fit together |
| [Core API](docs/core-api.md) | How a frontend drives the core |
| [Rendering](docs/rendering.md) | The GPU renderer and text pipeline |
| [Roadmap](docs/roadmap.md) | Milestones |
| [Licenses](docs/licenses.md) | Third-party licences shipped with pytty |

## License

Copyright (c) 2026 Perkele Labs. Licensed under the GNU General Public License v2.0 or later (`GPL-2.0-or-later`). See [LICENSE](LICENSE).
