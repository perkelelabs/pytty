# pytty

- Cross-platform terminal: iTerm2's essential features, shared Rust core, fully native frontends
- Detail lives in `docs/`: [architecture](docs/architecture.md), [features](docs/features.md), [roadmap](docs/roadmap.md), [building](docs/building.md), [core API](docs/core-api.md), [config](docs/config.md), [scripting](docs/scripting.md), [rendering](docs/rendering.md), [macOS](docs/macos.md), [Windows](docs/windows.md), [Linux](docs/linux.md), [iOS](docs/ios.md), [web](docs/web.md)
- Everything that is not platform UI belongs in `crates/` (core); frontends in `apps/` stay thin
- `pytty-frame` is the core <-> renderer contract; change it deliberately, update both sides
- Frontends: macOS = Swift 6 + AppKit via `pytty-ffi` C ABI; iOS = Swift 6 + UIKit via the same C ABI, with a Linux in QEMU (ADR 0040); Windows = Rust + windows-rs; Linux = Rust + gtk4-rs/libadwaita; web = `apps/web` (a server with the core, the renderer as WebAssembly, plain JavaScript)
- Platform parity: when you implement a feature on only some frontends (for example, Linux only), open a GitHub issue for the remaining frontends where the feature applies. Name the missing frontends, state what is already done (core, FFI, completed frontends), and list the remaining work. Check open issues first and update a matching issue instead of opening a duplicate
- Several agents share one working tree: it must compile at every save. Land cross-crate changes in one compiling step (add new API first, switch callers, then remove old)
- No async runtime in the core; never block the UI thread on a PTY
- On macOS, never `fork()` from the (multithreaded) app: spawn with `posix_spawn` (macOS can kill a fork child before `exec` while another thread initialises a system library; ADR 0015). Code that runs only on Linux can fork
- Config is one TOML file, hot-reloaded; no binary settings, no secrets in config. State that is not a setting (a one-time "declined" flag, the state of a menu item) can be in the store of the platform or in the state directory
- A basic user must be able to do each settings task in the settings window. To edit the config file is for power users: do not make the file the only way to do a task
- No AI features: pytty itself is not, and will not become, an AI-enabled terminal. Do not add or propose an assistant, a chatbot, AI suggestions or any call to a model, not even as an opt-in. The rule is about what pytty does, not about what runs in it: support for the coding agents that the user runs in a pane (such as the agents list, ADR 0031) is not an AI feature, if pytty sends nothing to a model and makes no text with one. The scope is in [features](docs/features.md), "Deliberately out"
- Never send the user's email/identity to external services (User-Agent: `pytty-dev (https://github.com/perkelelabs/pytty)`)
- Every installer/package ships `docs/licenses.md` (bundled Symbols Nerd Font: MIT/OFL/Apache/CC BY attribution)
- GUI runs happen in the Tart VM (`apps/macos/scripts/vm.sh`); host GUI runs only with `PYTTY_ALLOW_HOST_GUI=1` and the user's OK
- GUI test runs must never take focus on the host: accessory activation policy, no `activate()`, scripted input only. Exception: keyboard runs (`PYTTY_SMOKE_KEYBOARD=1`) may activate the app and click through the window server, because they run only inside the Tart VM. The app and `smoke.sh` check `kern.hv_vmm_present`; never weaken that check
- Verify every platform before calling work done: macOS native, Windows via `just windows`, Linux via Docker `fedora:44`
- Pin libghostty-vt (Ghostty commit) and wrap it in `pytty-vt`; nothing else touches it. Its -sys crate is vendored in `third_party/` (pin + MSVC cross-build patch, see its README)
- Keep docs/ accurate when behaviour or commands change
- Run tasks with `just` recipes (`just` lists them), not with the commands behind them. If a task you do more than once has no recipe, add one to the `justfile`. A new recipe of one platform goes to the module of that platform (`linux.just`, `macos.just`, `ios.just`, `windows.just`, `web.just`)
- All Rust code uses the default rustfmt style (no `rustfmt.toml`). Run `just fmt` before each commit: the lint workflow fails on unformatted files, and `just fmt-check` lists them
- Use conventional commits, because the release changelog is generated from them. Types: `feat`, `fix`, `docs`, `chore`. After the type, start with a capitalized verb in present tense (`feat: Remove X from Y`, `fix: Prevent X from doing Y`). Title at most 72 characters, body lines at most 80. A commit that changes only tests is `chore`. For a breaking change, use `feat!` or `fix!` and start the body with `BREAKING CHANGE: <what breaks and why>`
- Keep the human who submits the change as the author of commits and pull requests. Do not add AI attribution (`Co-Authored-By: Claude`, "Generated with ...", or similar)

## Writing style

- Write all documentation, commit messages and plan files using ASD-STE100 Simplified Technical English
- Do not use em dashes, en dashes or semicolons in prose
- Use literal words and specific facts: no metaphors, inflated words ("robust", "leverage") or filler
- Refer to a SHA, version, path or issue number, not to "the current head" or "the latest release"

## Architecture decision records

`docs/adr/` records the decisions that later agents must know, with the reason for each. Read the ADRs before you change the architecture.

Write an ADR only when the decision has all three properties:

1. It is hard to reverse.
2. A reader of the code finds it surprising without the context.
3. It is the result of a real trade-off between alternatives.

A decision that a later change can easily reverse does not get an ADR.

### Format

File name: `docs/adr/NNNN-slug.md`. `NNNN` is the highest number in `docs/adr/` plus one.

```md
# Short title of the decision

Status: accepted.

One to three sentences: the context, the decision and the reason.
```

Add these sections only when they give the reader information that the code does not give:

- `## Decision`: a list, when the decision has several parts.
- `## Considered Options`: the rejected alternatives and the reason for each rejection.
- `## Consequences`: effects of the decision that are not obvious.

### Change a decision

Write a new ADR. Do not change the decision text of the old ADR. Write the relation in the `Status` line of the two ADRs:

- New ADR: `Status: accepted. Supersedes ADR-0009 for the storage form.` Use `Extends` or `Changes` when the old decision stays partly true.
- Old ADR: `Status: superseded by ADR-0013 for the storage form.` Or, when the old decision stays true: `Status: accepted. ADR 0019 moves the cycle sizes to gsettings.`

When a README or code comment depends on a decision, refer to it as `ADR NNNN`.
