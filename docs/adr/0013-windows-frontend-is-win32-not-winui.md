# The Windows frontend is Win32, not WinUI 3

Status: accepted.

The development host is macOS. WinUI 3 cannot be built from Rust on macOS, and Win32
through `windows-rs` can be checked there with `cargo xwin`. The Windows frontend is
Win32 with DWM Mica and DirectComposition, and it draws its own tab strip.

## Consequences

- The tab strip and parts of the settings window are drawn by kukka. This is an
  exception to "no custom-drawn fake widgets" in `docs/architecture.md`.
