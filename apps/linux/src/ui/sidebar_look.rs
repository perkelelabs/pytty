//! The look of the sidebar from the core (`Workspace::sidebar_look`): the colours of the
//! terminal, the colour of each state symbol and the terminal font, in one CSS provider for
//! the class `pytty-sidebar`. The layout of the rows does not change with the config, so it
//! is in `PyTTYApplication::load_css`.
//!
//! The font is a CSS font, not a Pango attribute list on each label: GTK makes the same
//! Pango font description from it, and a reload of the provider changes all labels of all
//! sidebars, also the headings and the placeholder.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use adw::prelude::*;
use gtk::gdk;
use pango::prelude::FontMapExt;
use pytty_core::frame_types::Rgb;
use pytty_core::{AgentIcon, AgentPaneState, SidebarLook};
use pytty_text::PX_PER_PT;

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
    format!("pytty-state-{}", state.id())
}

/// The CSS class of `icon`: it gives the colour of the agent program.
pub fn icon_class(icon: AgentIcon) -> String {
    format!("pytty-agent-icon-{}", icon.id())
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

    /// Gives Pango the font files that only pytty loads (`[font] files`), so that the
    /// sidebar finds a family that is in such a file. Pango keeps the fonts that it found
    /// for a family before: a family that the sidebar used before its file came keeps the
    /// fallback font until pytty starts again.
    fn add_font_files(&self, paths: &[PathBuf]) {
        let Some(font_map) = gtk::Label::default().pango_context().font_map() else {
            return;
        };
        let mut known = self.font_files.borrow_mut();
        for file in pytty_text::font_files(paths) {
            // Pango refuses a file that is not a font: pytty does not use it either.
            if known.insert(file.clone())
                && let Err(err) = font_map.add_font_file(&file)
            {
                log::debug!("sidebar font file {}: {err}", file.display());
            }
        }
    }
}

/// The CSS of `look`; the background has the opacity of the window, as the panes have. The
/// font size is in pixels, as the terminal has it: a size in points follows the text scale
/// of the desktop, and the terminal text does not.
fn css(look: &SidebarLook, opacity: f32) -> String {
    let Rgb { r, g, b } = look.background;
    let family = look
        .font_family
        .as_deref()
        .map_or_else(String::new, |family| format!("{}, ", css_string(family)));
    let mut css = format!(
        ".pytty-sidebar {{ background-color: rgba({r}, {g}, {b}, {opacity}); color: {}; \
         font-family: {family}monospace; font-size: {:.2}px; }}\n\
         .pytty-sidebar .pytty-dim {{ color: {}; }}\n\
         .pytty-sidebar row:selected {{ background-color: {}; color: {}; }}\n\
         .pytty-sidebar row:selected .pytty-dim {{ color: inherit; }}\n",
        look.foreground.to_hex(),
        look.font_size * PX_PER_PT,
        look.dim.to_hex(),
        look.selected.to_hex(),
        look.selected_foreground.to_hex(),
    );
    for state in STATES {
        let _ = writeln!(
            css,
            ".pytty-sidebar .{} {{ color: {}; }}",
            state_class(state),
            look.state_color(state).to_hex()
        );
    }
    for icon in AgentIcon::ALL {
        let _ = writeln!(
            css,
            ".pytty-sidebar .{} {{ color: {}; }}",
            icon_class(icon),
            look.agent_icon_color(icon).to_hex()
        );
    }
    // An icon with no colour of its own has the colour of the text also in a selected row.
    let _ = writeln!(
        css,
        ".pytty-sidebar row:selected image {{ color: {}; }}",
        look.selected_foreground.to_hex()
    );
    // While the user drags something over the sidebar, only the row that takes the drop has a
    // strong colour: the selected rows keep a trace of theirs.
    let _ = write!(
        css,
        ".pytty-sidebar .pytty-dragging row:selected {{ \
         background-color: color-mix(in srgb, {} 20%, transparent); color: {}; }}\n\
         .pytty-sidebar .pytty-dragging row:selected image {{ color: inherit; }}\n\
         .pytty-sidebar .pytty-dragging row:selected .pytty-dim {{ color: {}; }}\n\
         .pytty-sidebar .pytty-dragging row.pytty-drop-into {{ \
         background-color: var(--accent-bg-color); color: var(--accent-fg-color); \
         font-weight: bold; }}\n\
         .pytty-sidebar .pytty-dragging row.pytty-drop-into > box > * {{ color: inherit; }}\n",
        look.selected.to_hex(),
        look.foreground.to_hex(),
        look.dim.to_hex(),
    );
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
            agent_icons: AgentIcon::ALL.map(|_| color(200)),
            font_family: family.map(str::to_owned),
            font_size: 11.5,
        }
    }

    #[test]
    fn the_css_has_the_colours_the_font_and_the_opacity_of_the_window() {
        let css = css(&look(Some("MesloLGS NF")), 0.9);
        assert!(css.contains(
            ".pytty-sidebar { background-color: rgba(1, 2, 3, 0.9); color: #c8c8c8; \
             font-family: \"MesloLGS NF\", monospace; font-size: 15.33px; }"
        ));
        assert!(css.contains(".pytty-sidebar .pytty-dim { color: #646464; }"));
        assert!(css.contains("row:selected { background-color: #323232; color: #fafafa; }"));
        assert!(css.contains(".pytty-sidebar .pytty-state-idle { color: #0000ff; }"));
        assert!(css.contains(".pytty-sidebar .pytty-state-done { color: #ffff00; }"));
        assert_eq!(css.matches(".pytty-state-").count(), STATES.len());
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
