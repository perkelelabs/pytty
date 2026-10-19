//! Everything that touches Win32. See docs/windows.md for the design.

mod app;
mod clipboard;
mod compositor;
mod dragdrop;
mod frame;
mod ime;
mod input;
mod paint;
mod render;
mod theme;
mod util;
mod window;

pub use app::{fatal, run};
