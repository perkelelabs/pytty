# Swift uses a hand-made C ABI, not UniFFI

Status: accepted.

The macOS frontend is Swift and the core is Rust. Swift calls the core through the C ABI
of `kukka-ffi`, with a header from cbindgen in an XCFramework, as Ghostty does. UniFFI
was rejected because its Swift 6 support was partial. The Rust frontends use the Rust
API of the core.

## Consequences

- Each new core feature for macOS needs a function in `kukka-ffi` and in the Swift
  wrapper. A feature can be on Linux and Windows and not on macOS until that work is
  done.
