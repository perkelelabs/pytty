# libghostty-vt is pinned and only pytty-vt uses it

Status: accepted.

pytty needs an engine with inline images, grapheme clusters (mode 2027), notifications,
progress, a key encoder for the kitty keyboard protocol and positions that follow their
text. libghostty-vt has all of these and `alacritty_terminal` has none of them, so the
engine is libghostty-vt at a pinned Ghostty commit. Its API is not stable and its build
needs Zig, so only `pytty-vt` uses it, behind our own `Vt` API, and the -sys crate is a
vendored fork in `third_party/` so that the Windows MSVC build cross-compiles.

## Considered Options

- `alacritty_terminal` 0.26: pure Rust, no Zig, on crates.io, Apache-2.0. It has no
  kitty graphics and no sixel (its parser drops APC strings), no mode 2027, no OSC 7, 9,
  777, 9;4 and 133, no positions that follow text, no snapshot of the terminal and no
  scrollback compression. Its key encoder is in the Alacritty app, not in the crate. It
  stays the fallback if the pin cannot be kept: text, colours, reflow, damage,
  hyperlinks and synchronized output would stay, the rest would be our own code or lost.
- The libghostty-vt release on crates.io: it pins an older Ghostty without
  notifications, progress, render hold and dirty-row iteration.

## Consequences

- Each build needs Zig 0.16.
- A change of the pin can change the API. `pytty-vt` takes the change, no other crate.
- The scrollback snapshot on disk has the format of the engine. A change of the pin can
  make old snapshots unreadable (`Vt::restore` then starts empty).
- No measurement compares the speed of the two engines. Both projects say they are
  close.
