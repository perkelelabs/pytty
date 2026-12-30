//! The look of the sidebar: the colours of the terminal and the terminal font, so that the
//! sidebar of each frontend looks like a part of the terminal (as herdr does).

use pytty_frame::Rgb;

use super::{AgentIcon, AgentPaneState, Workspace};
use crate::config::FontConfig;
use crate::theme::Theme;

/// The minimum contrast ratio of a state colour and of dim text with the background of the
/// sidebar.
pub const STATE_CONTRAST: f32 = 3.0;

/// The part of the foreground in the idle colour: palette colour 12 (bright blue) with the
/// foreground gives a blue-grey, as herdr has.
const IDLE_FOREGROUND: f32 = 0.5;

/// The part of the foreground in a selected row when the scheme has no selection colour.
const SELECTED_FOREGROUND: f32 = 0.2;

/// The colours and the font of the sidebar ([`Workspace::sidebar_look`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarLook {
    pub background: Rgb,
    pub foreground: Rgb,
    /// Text of less importance: the colour of faint text in the terminal.
    pub dim: Rgb,
    /// The background of a selected row: the selection colour of the scheme.
    pub selected: Rgb,
    /// The text of a selected row.
    pub selected_foreground: Rgb,
    pub blocked: Rgb,
    pub error: Rgb,
    pub done: Rgb,
    pub working: Rgb,
    pub idle: Rgb,
    pub unknown: Rgb,
    /// In the order of [`AgentIcon::ALL`] ([`SidebarLook::agent_icon_color`]).
    pub agent_icons: [Rgb; AgentIcon::ALL.len()],
    /// `[font] family`; `None`: the monospace font of the platform.
    pub font_family: Option<String>,
    /// `[font] size` in points.
    pub font_size: f32,
}

impl SidebarLook {
    /// Each state colour and the dim text have a contrast ratio of [`STATE_CONTRAST`] with
    /// the background: a colour of the scheme with less moves toward the foreground, or
    /// toward black or white when the foreground itself has less.
    pub fn new(theme: &Theme, font: &FontConfig) -> Self {
        let (background, foreground) = (theme.background, theme.foreground);
        let readable = |color: Rgb| {
            if foreground.contrast(background) >= STATE_CONTRAST {
                color.ensure_contrast_toward(foreground, background, STATE_CONTRAST)
            } else {
                color.ensure_contrast(background, STATE_CONTRAST)
            }
        };
        let dim = readable(background.mix(foreground, theme.faint_opacity));
        Self {
            background,
            foreground,
            dim,
            selected: theme
                .selection_background
                .unwrap_or_else(|| background.mix(foreground, SELECTED_FOREGROUND)),
            selected_foreground: theme.selection_foreground.unwrap_or(foreground),
            blocked: readable(theme.palette[1]),
            error: readable(theme.palette[1]),
            done: readable(theme.palette[3]),
            working: readable(foreground),
            idle: readable(theme.palette[12].mix(foreground, IDLE_FOREGROUND)),
            unknown: dim,
            agent_icons: AgentIcon::ALL.map(|icon| readable(icon.brand().unwrap_or(foreground))),
            font_family: font.family.clone(),
            font_size: font.size,
        }
    }

    /// The colour of `icon`: that of the program, or of the text.
    pub fn agent_icon_color(&self, icon: AgentIcon) -> Rgb {
        self.agent_icons[icon as usize]
    }

    /// The colour of the symbol of `state`.
    pub fn state_color(&self, state: AgentPaneState) -> Rgb {
        match state {
            AgentPaneState::Blocked => self.blocked,
            AgentPaneState::Error => self.error,
            AgentPaneState::Done => self.done,
            AgentPaneState::Working => self.working,
            AgentPaneState::Idle => self.idle,
            AgentPaneState::Unknown => self.unknown,
        }
    }
}

impl Workspace {
    /// The look of the sidebar, as a new pane with no profile of its own has it: the colours
    /// of the appearance and of `default_profile`, and the font of `[font]` (not the font of
    /// `default_profile`). The zoom of a window does not change it. Read it again at
    /// `ConfigReloaded` and after `set_appearance`.
    pub fn sidebar_look(&self) -> SidebarLook {
        let theme = self.config.theme(self.appearance, None).0;
        SidebarLook::new(&theme, &self.config.font)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::{Appearance, Config};

    const STATES: [AgentPaneState; 6] = [
        AgentPaneState::Blocked,
        AgentPaneState::Error,
        AgentPaneState::Done,
        AgentPaneState::Working,
        AgentPaneState::Idle,
        AgentPaneState::Unknown,
    ];

    fn look_of(appearance: Appearance, config: &Config) -> (SidebarLook, Theme) {
        let theme = config.appearance_theme(appearance, None).0;
        (SidebarLook::new(&theme, &config.font), theme)
    }

    /// Each state colour and the dim text have a ratio of 3:1 with the background.
    fn assert_readable(look: &SidebarLook) {
        let colors = STATES.map(|state| (format!("{state:?}"), look.state_color(state)));
        for (name, color) in colors.into_iter().chain([("dim".into(), look.dim)]) {
            let ratio = color.contrast(look.background);
            assert!(ratio >= STATE_CONTRAST, "{name} {color:?}: {ratio}");
        }
    }

    #[test]
    fn a_dark_scheme_gives_the_colours_of_its_palette() {
        let (look, theme) = look_of(Appearance::Dark, &Config::default());
        assert_eq!(look.background, theme.background);
        assert_eq!(look.foreground, theme.foreground);
        assert_eq!(look.working, theme.foreground);
        assert_eq!(look.blocked, theme.palette[1]);
        assert_eq!(look.error, theme.palette[1]);
        assert_eq!(look.done, theme.palette[3]);
        assert_eq!(look.idle, theme.palette[12].mix(theme.foreground, 0.5));
        assert_eq!(look.unknown, look.dim);
        assert_eq!(
            look.dim,
            theme.background.mix(theme.foreground, theme.faint_opacity)
        );
        assert_eq!(Some(look.selected), theme.selection_background);
        assert_eq!(
            look.selected_foreground,
            theme.selection_foreground.unwrap_or(theme.foreground)
        );
        assert_readable(&look);
    }

    #[test]
    fn pytty_dark_states_are_readable_on_selected_rows() {
        let (look, _) = look_of(Appearance::Dark, &Config::default());
        assert!(
            look.selected_foreground.contrast(look.selected) >= STATE_CONTRAST,
            "selected_foreground {:?}",
            look.selected_foreground
        );
        for state in [
            AgentPaneState::Blocked,
            AgentPaneState::Error,
            AgentPaneState::Done,
            AgentPaneState::Working,
            AgentPaneState::Idle,
        ] {
            let color = look.state_color(state);
            let ratio = color.contrast(look.selected);
            assert!(
                ratio >= STATE_CONTRAST,
                "{state:?} {color:?} on {:?}: {ratio}",
                look.selected
            );
        }
    }

    #[test]
    fn the_icon_of_a_program_has_its_colour_or_that_of_the_text() {
        for (index, icon) in AgentIcon::ALL.into_iter().enumerate() {
            assert_eq!(icon as usize, index, "{icon:?}");
        }
        for appearance in [Appearance::Dark, Appearance::Light] {
            let (look, theme) = look_of(appearance, &Config::default());
            assert_eq!(look.agent_icon_color(AgentIcon::Codex), theme.foreground);
            let claude = look.agent_icon_color(AgentIcon::Claude);
            assert!(claude.r > claude.b && claude != theme.foreground);
            assert!(claude.contrast(look.background) >= STATE_CONTRAST);
        }
    }

    #[test]
    fn a_light_scheme_gives_a_dark_working_colour() {
        let (look, theme) = look_of(Appearance::Light, &Config::default());
        assert!(theme.background.luminance() > 0.5, "a light scheme");
        assert_eq!(look.background, theme.background);
        assert_eq!(look.working, theme.foreground);
        assert!(look.working.luminance() < 0.2, "{:?}", look.working);
        assert_eq!(look.blocked, theme.palette[1]);
        // Yellow of PyTTY Light has a ratio under 3:1 on #fafafa: done moves toward the
        // foreground to stay readable.
        assert!(theme.palette[3].contrast(theme.background) < STATE_CONTRAST);
        assert_ne!(look.done, theme.palette[3]);
        assert!(
            look.done.contrast(theme.background) < 3.3,
            "{:?}",
            look.done
        );
        assert_eq!(
            look.dim,
            theme.background.mix(theme.foreground, theme.faint_opacity)
        );
        assert_eq!(look.unknown, look.dim);
        assert_readable(&look);
    }

    #[test]
    fn a_foreground_of_low_contrast_gives_black_or_white() {
        let mut theme = Theme {
            background: Rgb::new(0x80, 0x80, 0x80),
            foreground: Rgb::new(0x9a, 0x9a, 0x9a),
            ..Theme::default()
        };
        theme.palette[1] = Rgb::new(0x90, 0x70, 0x70);
        assert!(theme.foreground.contrast(theme.background) < STATE_CONTRAST);

        let look = SidebarLook::new(&theme, &FontConfig::default());
        assert_readable(&look);
        assert!(
            look.blocked.r > look.blocked.g,
            "still red: {:?}",
            look.blocked
        );
    }

    #[test]
    fn a_colour_of_low_contrast_moves_toward_the_foreground() {
        // The yellow of the Tomorrow scheme on white has a ratio of less than 2.
        let yellow = Rgb::new(0xea, 0xb7, 0x00);
        let mut theme = Theme {
            background: Rgb::WHITE,
            foreground: Rgb::new(0x4d, 0x4d, 0x4c),
            ..Theme::default()
        };
        theme.palette[3] = yellow;
        assert!(yellow.contrast(Rgb::WHITE) < 2.0);

        let look = SidebarLook::new(&theme, &FontConfig::default());
        let ratio = look.done.contrast(Rgb::WHITE);
        assert!(
            (STATE_CONTRAST..3.3).contains(&ratio),
            "{:?}: {ratio}",
            look.done
        );
        assert!(look.done.r > look.done.b, "still yellow: {:?}", look.done);
        assert_readable(&look);
    }

    #[test]
    fn a_scheme_with_no_selection_colour_mixes_one() {
        let theme = Theme {
            selection_background: None,
            ..Theme::default()
        };
        let look = SidebarLook::new(&theme, &FontConfig::default());
        assert_eq!(look.selected, theme.background.mix(theme.foreground, 0.2));
    }

    #[test]
    fn the_font_is_the_font_of_the_config() {
        let config = Config::from_toml("[font]\nfamily = \"Iosevka\"\nsize = 15.5\n").unwrap();
        let (look, _) = look_of(Appearance::Dark, &config);
        assert_eq!(look.font_family.as_deref(), Some("Iosevka"));
        assert_eq!(look.font_size, 15.5);
        let (look, _) = look_of(Appearance::Dark, &Config::default());
        assert_eq!(look.font_family, None);
        assert_eq!(look.font_size, Config::default().font.size);
    }

    #[test]
    fn the_workspace_follows_the_appearance() {
        let config = Config::from_toml(
            "[theme]\nappearance = \"system\"\ndark = \"nord\"\nlight = \"one-light\"\n\
             [font]\nfamily = \"Iosevka\"\n\
             [profiles.work]\nfont_family = \"Hack\"\ndark_theme = \"dracula\"\n",
        )
        .unwrap();
        let (mut ws, warnings) = Workspace::new(config.clone(), Arc::new(|_| {}));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(ws.sidebar_look(), look_of(Appearance::Dark, &config).0);
        assert_eq!(ws.sidebar_look().font_family.as_deref(), Some("Iosevka"));
        ws.set_appearance(Appearance::Light);
        assert_eq!(ws.sidebar_look(), look_of(Appearance::Light, &config).0);
    }

    /// The sidebar looks like a new pane with no profile of its own: the colours of
    /// `default_profile`, but the font of `[font]`.
    #[test]
    fn the_colours_follow_the_default_profile_and_the_font_does_not() {
        let config = Config::from_toml(
            "default_profile = \"work\"\n\
             [theme]\ndark = \"nord\"\n\
             [font]\nfamily = \"Iosevka\"\n\
             [profiles.work]\nfont_family = \"Hack\"\ndark_theme = \"dracula\"\n",
        )
        .unwrap();
        let (ws, warnings) = Workspace::new(config.clone(), Arc::new(|_| {}));
        assert!(warnings.is_empty(), "{warnings:?}");
        let dracula = Config::from_toml("[theme]\ndark = \"dracula\"\n").unwrap();
        let dracula = dracula.appearance_theme(Appearance::Dark, None).0;
        let look = ws.sidebar_look();
        assert_eq!(look.background, dracula.background);
        assert_eq!(look.foreground, dracula.foreground);
        assert_eq!(look.font_family.as_deref(), Some("Iosevka"));
    }
}
