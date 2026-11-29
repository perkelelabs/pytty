# kukka

- Cross-platform terminal: iTerm2's essential features, shared Rust core, fully native frontends
- Detail lives in `docs/`: [architecture](docs/architecture.md), [features](docs/features.md), [roadmap](docs/roadmap.md), [building](docs/building.md), [core API](docs/core-api.md), [config](docs/config.md), [scripting](docs/scripting.md), [rendering](docs/rendering.md), [macOS](docs/macos.md), [Windows](docs/windows.md), [Linux](docs/linux.md)
- Everything that is not platform UI belongs in `crates/` (core); frontends in `apps/` stay thin
- `kukka-frame` is the core <-> renderer contract; change it deliberately, update both sides
- Frontends: macOS = Swift 6 + AppKit via `kukka-ffi` C ABI; Windows = Rust + windows-rs; Linux = Rust + gtk4-rs/libadwaita
- Several agents share one working tree: it must compile at every save. Land cross-crate changes in one compiling step (add new API first, switch callers, then remove old)
- No async runtime in the core; never block the UI thread on a PTY
- Never `fork()` from the (multithreaded) app: spawn with `posix_spawn` (macOS kills fork children mid-libnotify init)
- With `restore.processes` the pty daemon (`kukka-ptyd`) owns the PTYs and outlives the app; an older daemon serves a newer app, so its protocol (`kukka-pty` `remote.rs`) only grows within a major version ([architecture](docs/architecture.md#the-pty-daemon))
- Config is one TOML file, hot-reloaded; no binary settings, no secrets in config
- No AI features
- Never send the user's email/identity to external services (User-Agent: `kukka-dev (https://github.com/matti/kukka)`)
- Every installer/package ships `docs/licenses.md` (bundled Symbols Nerd Font: MIT/OFL/Apache/CC BY attribution)
- GUI runs happen in the Tart VM (`apps/macos/scripts/vm.sh`); host GUI runs only with `KUKKA_ALLOW_HOST_GUI=1` and the user's OK
- GUI test runs must never activate/steal focus: accessory activation policy, no `activate()`, scripted input only
- Verify every platform before calling work done: macOS native, Windows via `cargo xwin`, Linux via Docker `fedora:44`
- Pin libghostty-vt (Ghostty commit) and wrap it in `kukka-vt`; nothing else touches it. Its -sys crate is vendored in `third_party/` (pin + MSVC cross-build patch, see its README)
- Keep docs/ accurate when behaviour or commands change
