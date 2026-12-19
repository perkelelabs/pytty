//! The version that pytty shows to people: `1.2.3` for a release, `git-4ec246b4f4` for the
//! build of another commit (docs/building.md#version). Only the crates that show it depend on
//! this one, because each new commit builds it again. Programs and package formats read the
//! workspace version instead (`CARGO_PKG_VERSION`).

/// What `pytty --version` prints.
pub const VERSION: &str = env!("PYTTY_VERSION");

#[cfg(test)]
mod rule;
