//! The look of the sidebar: the colours of the terminal and the terminal font, so that the
//! sidebar of each frontend looks like a part of the terminal (as herdr does).

use kukka_frame::Rgb;

use super::{AgentPaneState, Workspace};
use crate::config::FontConfig;
use crate::theme::Theme;

/// The minimum contrast ratio of a state colour with the background of the sidebar.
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
    /// Text of less importance: the foreground as faint text has it in the terminal.
    pub dim: Rgb,
    /// The background of a selected row: the selection colour of the scheme.
    pub selected: Rgb,
    pub blocked: Rgb,
    pub error: Rgb,
    pub done: Rgb,
    pub working: Rgb,
    pub idle: Rgb,
    pub unknown: Rgb,
    /// `[font] family`; `None`: the monospace font of the platform.
    pub font_family: Option<String>,
    /// `[font] size` in points.
    pub font_size: f32,
}

impl SidebarLook {
    /// Each state colour has a contrast ratio of [`STATE_CONTRAST`] with the background: a
    /// colour of the scheme with less moves toward the foreground.
    pub fn new(theme: &Theme, font: &FontConfig) -> Self {
        let (background, foreground) = (theme.background, theme.foreground);
        let readable =
            |color: Rgb| color.ensure_contrast_toward(foreground, background, STATE_CONTRAST);
        let dim = background.mix(foreground, theme.faint_opacity);
        Self {
            background,
            foreground,
            dim,
            selected: theme
                .selection_background
                .unwrap_or_else(|| background.mix(foreground, SELECTED_FOREGROUND)),
            blocked: readable(theme.palette[1]),
            error: readable(theme.palette[1]),
            done: readable(theme.palette[3]),
            working: readable(foreground),
            idle: readable(theme.palette[12].mix(foreground, IDLE_FOREGROUND)),
            unknown: readable(dim),
            font_family: font.family.clone(),
            font_size: font.size,
        }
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
    /// The look of the sidebar, from the colour scheme of the appearance and `[font]`. A
    /// profile and the zoom of a window do not change it. Read it again at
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

    fn assert_readable(look: &SidebarLook) {
        for state in STATES {
            let color = look.state_color(state);
            let ratio = color.contrast(look.background);
            assert!(ratio >= STATE_CONTRAST, "{state:?} {color:?}: {ratio}");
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
        assert_readable(&look);
    }

    #[test]
    fn a_light_scheme_gives_a_dark_working_colour() {
        let (look, theme) = look_of(Appearance::Light, &Config::default());
        assert!(theme.background.luminance() > 0.5, "a light scheme");
        assert_eq!(look.background, theme.background);
        assert_eq!(look.working, theme.foreground);
        assert!(look.working.luminance() < 0.2, "{:?}", look.working);
        assert_eq!(look.blocked, theme.palette[1]);
        assert_eq!(look.done, theme.palette[3]);
        assert_readable(&look);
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
    fn the_workspace_follows_the_appearance_and_not_a_profile() {
        let config = Config::from_toml(
            "[theme]\ndark = \"nord\"\nlight = \"one-light\"\n\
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
}
