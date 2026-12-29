//! The icon of an agent program, so that the user sees which program runs in an agent pane
//! without reading its name. The icons are in `icons/agents` (`docs/licenses.md`).

use pytty_frame::Rgb;

use super::AgentPane;

/// The icon of an agent program ([`AgentPane::icon`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AgentIcon {
    Antigravity,
    Claude,
    Codex,
    Copilot,
    Cursor,
    Gemini,
    OpenCode,
    Pi,
    /// A program that pytty has no icon for: a terminal with a prompt.
    Other,
}

impl AgentIcon {
    pub const ALL: [Self; 9] = [
        Self::Antigravity,
        Self::Claude,
        Self::Codex,
        Self::Copilot,
        Self::Cursor,
        Self::Gemini,
        Self::OpenCode,
        Self::Pi,
        Self::Other,
    ];

    /// The icon of the program with the name `name`: of its file, or as it reports itself
    /// (the `app` of OSC 7501).
    pub fn of(name: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "agy" | "antigravity" => Self::Antigravity,
            "claude" | "claude-code" | "claude code" => Self::Claude,
            "codex" => Self::Codex,
            "copilot" => Self::Copilot,
            "cursor" | "cursor-agent" => Self::Cursor,
            "gemini" | "gemini-cli" => Self::Gemini,
            "opencode" => Self::OpenCode,
            "pi" => Self::Pi,
            _ => Self::Other,
        }
    }

    /// For scripts and CSS classes.
    pub fn id(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Copilot => "copilot",
            Self::Cursor => "cursor",
            Self::Gemini => "gemini",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Other => "other",
        }
    }

    /// An SVG file of 24 by 24 units in one colour, `currentColor`.
    pub fn svg(self) -> &'static str {
        macro_rules! icon {
            ($name:literal) => {
                include_str!(concat!("../../icons/agents/", $name, ".svg"))
            };
        }
        match self {
            Self::Antigravity => icon!("antigravity"),
            Self::Claude => icon!("claude"),
            Self::Codex => icon!("codex"),
            Self::Copilot => icon!("copilot"),
            Self::Cursor => icon!("cursor"),
            Self::Gemini => icon!("gemini"),
            Self::OpenCode => icon!("opencode"),
            Self::Pi => icon!("pi"),
            Self::Other => icon!("other"),
        }
    }

    /// The colour of the program, when it has one of its own; else the icon has the colour of
    /// the text.
    pub(super) fn brand(self) -> Option<Rgb> {
        match self {
            Self::Claude => Some(Rgb::new(0xd9, 0x77, 0x57)),
            Self::Antigravity | Self::Gemini => Some(Rgb::new(0x42, 0x85, 0xf4)),
            _ => None,
        }
    }
}

impl AgentPane {
    pub fn icon(&self) -> AgentIcon {
        AgentIcon::of(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_default_agent_program_has_an_icon() {
        for name in crate::config::default_agent_programs() {
            assert_ne!(AgentIcon::of(&name), AgentIcon::Other, "{name}");
        }
        assert_eq!(AgentIcon::of("Claude.exe"), AgentIcon::Claude);
        assert_eq!(AgentIcon::of("bash"), AgentIcon::Other);
        assert_eq!(AgentIcon::of(""), AgentIcon::Other);
    }

    #[test]
    fn an_icon_has_only_the_colour_of_its_place() {
        for icon in AgentIcon::ALL {
            let svg = icon.svg();
            assert!(svg.contains("viewBox=\"0 0 24 24\""), "{icon:?}");
            assert_eq!(svg.matches("fill=").count(), 1, "{icon:?}");
            assert!(svg.contains("fill=\"currentColor\""), "{icon:?}");
        }
    }
}
