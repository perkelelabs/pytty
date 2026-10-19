//! Importing settings from other terminals into kukka's config file. The source files are
//! only read; the config is edited with `toml_edit`, keeping the user's comments.

pub mod iterm2;
