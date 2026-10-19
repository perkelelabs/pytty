//! Default keyboard shortcuts, as GTK accelerator strings. Pure data so it is testable anywhere.
//!
//! Linux convention (GNOME Console, Ptyxis, Ghostty): terminal shortcuts use Ctrl+Shift so plain
//! Ctrl+letter still reaches the shell. Interim table until `kukka-core` owns keybindings.

pub struct Binding {
    /// Detailed action name (`app.*` or `win.*`).
    pub action: &'static str,
    pub accels: &'static [&'static str],
    pub title: &'static str,
    pub section: Section,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Tabs,
    Panes,
    Terminal,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::General,
        Section::Tabs,
        Section::Panes,
        Section::Terminal,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Tabs => "Tabs",
            Section::Panes => "Split Panes",
            Section::Terminal => "Terminal",
        }
    }
}

const fn b(
    action: &'static str,
    accels: &'static [&'static str],
    title: &'static str,
    section: Section,
) -> Binding {
    Binding {
        action,
        accels,
        title,
        section,
    }
}

pub const BINDINGS: &[Binding] = &[
    b(
        "app.new-window",
        &["<Ctrl><Shift>n"],
        "New Window",
        Section::General,
    ),
    b(
        "app.preferences",
        &["<Ctrl>comma"],
        "Preferences",
        Section::General,
    ),
    b(
        "app.shortcuts",
        &["<Ctrl><Shift>question"],
        "Keyboard Shortcuts",
        Section::General,
    ),
    b("win.fullscreen", &["F11"], "Fullscreen", Section::General),
    b("app.quit", &["<Ctrl><Shift>q"], "Quit", Section::General),
    b("win.new-tab", &["<Ctrl><Shift>t"], "New Tab", Section::Tabs),
    b("win.close-tab", &[], "Close Tab", Section::Tabs),
    b(
        "win.tab-overview",
        &["<Ctrl><Shift>a"],
        "Show All Tabs",
        Section::Tabs,
    ),
    b(
        "win.split-right",
        &["<Ctrl><Shift>o"],
        "Split Right",
        Section::Panes,
    ),
    b(
        "win.split-down",
        &["<Ctrl><Shift>e"],
        "Split Down",
        Section::Panes,
    ),
    b(
        "win.close-pane",
        &["<Ctrl><Shift>w"],
        "Close Pane",
        Section::Panes,
    ),
    b(
        "win.zoom-pane",
        &["<Ctrl><Shift>Return"],
        "Zoom Pane",
        Section::Panes,
    ),
    b(
        "win.focus-pane('left')",
        &["<Ctrl><Alt>Left"],
        "Focus Pane Left",
        Section::Panes,
    ),
    b(
        "win.focus-pane('right')",
        &["<Ctrl><Alt>Right"],
        "Focus Pane Right",
        Section::Panes,
    ),
    b(
        "win.focus-pane('up')",
        &["<Ctrl><Alt>Up"],
        "Focus Pane Above",
        Section::Panes,
    ),
    b(
        "win.focus-pane('down')",
        &["<Ctrl><Alt>Down"],
        "Focus Pane Below",
        Section::Panes,
    ),
    b("win.copy", &["<Ctrl><Shift>c"], "Copy", Section::Terminal),
    b("win.paste", &["<Ctrl><Shift>v"], "Paste", Section::Terminal),
    b(
        "win.select-all",
        &["<Ctrl><Shift>s"],
        "Select All",
        Section::Terminal,
    ),
    b(
        "win.font-bigger",
        &["<Ctrl>plus", "<Ctrl>equal"],
        "Zoom In",
        Section::Terminal,
    ),
    b(
        "win.font-smaller",
        &["<Ctrl>minus"],
        "Zoom Out",
        Section::Terminal,
    ),
    b(
        "win.font-reset",
        &["<Ctrl>0"],
        "Reset Zoom",
        Section::Terminal,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_duplicate_accels() {
        let mut seen = std::collections::HashSet::new();
        for binding in BINDINGS {
            for accel in binding.accels {
                assert!(
                    seen.insert(accel.to_ascii_lowercase()),
                    "duplicate accel {accel}"
                );
            }
        }
    }

    #[test]
    fn terminal_keys_stay_free() {
        // Plain Ctrl+letter belongs to the shell (readline, vim, ...).
        for binding in BINDINGS {
            for accel in binding.accels {
                let plain_ctrl_letter = accel.starts_with("<Ctrl>")
                    && !accel.contains("<Shift>")
                    && !accel.contains("<Alt>")
                    && accel.trim_start_matches("<Ctrl>").len() == 1
                    && accel
                        .trim_start_matches("<Ctrl>")
                        .chars()
                        .all(|c| c.is_ascii_alphabetic());
                assert!(!plain_ctrl_letter, "{accel} would steal a shell key");
            }
        }
    }
}
