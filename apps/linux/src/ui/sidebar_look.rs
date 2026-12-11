//! The look of the sidebar from the core (`Workspace::sidebar_look`): the colours of the
//! terminal, the colour of each state symbol and the terminal font, in one CSS provider for
//! the class `kukka-sidebar`. The layout of the rows does not change with the config, so it
//! is in `KukkaApplication::load_css`.
//!
//! The font is a CSS font, not a Pango attribute list on each label: GTK makes the same
//! Pango font description from it, and a reload of the provider changes all labels of all
//! sidebars, also the headings and the placeholder.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use adw::prelude::*;
use gtk::gdk;
use kukka_core::frame_types::Rgb;
use kukka_core::{AgentPaneState, SidebarLook};
use pango::prelude::FontMapExt;

use super::app::with_ws;

/// Each state, for its colour rule.
const STATES: [AgentPaneState; 6] = [
    AgentPaneState::Blocked,
    AgentPaneState::Error,
    AgentPaneState::Done,
    AgentPaneState::Working,
    AgentPaneState::Idle,
    AgentPaneState::Unknown,
];

/// The CSS class of the symbol of `state`: it gives the colour of the state.
pub fn state_class(state: AgentPaneState) -> String {
    format!("kukka-state-{}", state.id())
}

/// The CSS provider of the look, on the display while this value lives.
pub struct SidebarStyle {
    provider: gtk::CssProvider,
    /// The `[font] files` that Pango knows already.
    font_files: RefCell<HashSet<PathBuf>>,
}

impl SidebarStyle {
    pub fn new() -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        Self {
            provider,
            font_files: RefCell::default(),
        }
    }

    /// Loads the look of the config and the appearance of now. Call it again after a config
    /// reload and a change of the appearance.
    pub fn load(&self) {
        let (look, opacity, files) = with_ws(|ws| {
            let config = ws.config();
            let files = config.font_config(config.font.size).font_files;
            (ws.sidebar_look(), config.window.opacity, files)
        });
        self.add_font_files(&files);
        self.provider.load_from_string(&css(&look, opacity));
    }

    /// Gives Pango the font files that only kukka loads (`[font] files`), so that the
    /// sidebar finds a family that is in such a file. Pango keeps the fonts that it found
    /// for a family before: a family that the sidebar used before its file came keeps the
    /// fallback font until kukka starts again.
    fn add_font_files(&self, paths: &[PathBuf]) {
        let Some(font_map) = gtk::Label::default().pango_context().font_map() else {
            return;
        };
        let mut known = self.font_files.borrow_mut();
        for path in paths {
            if known.insert(path.clone()) {
                add_font_path(&font_map, path);
            }
        }
    }
}

/// Adds the font file `path` to `font_map`, or each font file in the directory `path`.
fn add_font_path(font_map: &pango::FontMap, path: &Path) {
    match std::fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.flatten() {
                add_font_path(font_map, &entry.path());
            }
        }
        // Pango refuses a file that is not a font: kukka does not use it either.
        Err(_) => {
            if let Err(err) = font_map.add_font_file(path) {
                log::debug!("sidebar font file {}: {err}", path.display());
            }
        }
    }
}

/// The CSS of `look`; the background has the opacity of the window, as the panes have.
fn css(look: &SidebarLook, opacity: f32) -> String {
    let Rgb { r, g, b } = look.background;
    let family = look
        .font_family
        .as_deref()
        .map_or_else(String::new, |family| format!("{}, ", css_string(family)));
    let mut css = format!(
        ".kukka-sidebar {{ background-color: rgba({r}, {g}, {b}, {opacity}); color: {}; \
         font-family: {family}monospace; font-size: {}pt; }}\n\
         .kukka-sidebar .kukka-dim {{ color: {}; }}\n\
         .kukka-sidebar row:selected {{ background-color: {}; color: {}; }}\n\
         .kukka-sidebar row:selected .kukka-dim {{ color: inherit; }}\n",
        look.foreground.to_hex(),
        look.font_size,
        look.dim.to_hex(),
        look.selected.to_hex(),
        look.selected_foreground.to_hex(),
    );
    for state in STATES {
        let _ = writeln!(
            css,
            ".kukka-sidebar .{} {{ color: {}; }}",
            state_class(state),
            look.state_color(state).to_hex()
        );
    }
    css
}

/// `text` as a CSS string. A control character is a CSS escape (a line end is `\a `), so
/// that it cannot end the string and the rule.
fn css_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' | '"' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                let _ = write!(out, "\\{:x} ", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(family: Option<&str>) -> SidebarLook {
        let color = |v| Rgb { r: v, g: v, b: v };
        SidebarLook {
            background: Rgb { r: 1, g: 2, b: 3 },
            foreground: color(200),
            dim: color(100),
            selected: color(50),
            selected_foreground: color(250),
            blocked: Rgb { r: 255, g: 0, b: 0 },
            error: Rgb { r: 255, g: 0, b: 0 },
            done: Rgb {
                r: 255,
                g: 255,
                b: 0,
            },
            working: color(200),
            idle: Rgb { r: 0, g: 0, b: 255 },
            unknown: color(100),
            font_family: family.map(str::to_owned),
            font_size: 11.5,
        }
    }

    #[test]
    fn the_css_has_the_colours_the_font_and_the_opacity_of_the_window() {
        let css = css(&look(Some("MesloLGS NF")), 0.9);
        assert!(css.contains(
            ".kukka-sidebar { background-color: rgba(1, 2, 3, 0.9); color: #c8c8c8; \
             font-family: \"MesloLGS NF\", monospace; font-size: 11.5pt; }"
        ));
        assert!(css.contains(".kukka-sidebar .kukka-dim { color: #646464; }"));
        assert!(css.contains("row:selected { background-color: #323232; color: #fafafa; }"));
        assert!(css.contains(".kukka-sidebar .kukka-state-idle { color: #0000ff; }"));
        assert!(css.contains(".kukka-sidebar .kukka-state-done { color: #ffff00; }"));
        assert_eq!(css.matches(".kukka-state-").count(), STATES.len());
    }

    #[test]
    fn a_family_is_a_css_string_and_no_family_is_the_monospace_font() {
        let quoted = css(&look(Some(r#"My "Mono" \ Font"#)), 1.0);
        assert!(quoted.contains(r#"font-family: "My \"Mono\" \\ Font", monospace;"#));
        // A line end in the family must not end the string and add a rule for the app.
        let line_end = css(&look(Some("Mono\n} * { color: red; }\r")), 1.0);
        let first = line_end.lines().next().unwrap_or_default();
        assert!(first.contains(r#"font-family: "Mono\a } * { color: red; }\d ", monospace;"#));
        let none = css(&look(None), 1.0);
        assert!(none.contains("font-family: monospace;"));
    }
}
