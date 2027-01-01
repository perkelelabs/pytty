//! Chrome theme (light/dark from the config or the OS, backdrop from opacity/blur) and the chrome palette derived from it.
//!
//! Dark mode detection follows Microsoft's documented approach for Win32 apps: read
//! `UISettings::GetColorValue(Foreground)` and treat a light foreground as dark mode.
//! Re-read on `WM_SETTINGCHANGE("ImmersiveColorSet")`.

use windows::UI::ViewManagement::{UIColorType, UISettings};

use super::frame;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn from_rgb(c: pytty_core::frame_types::Rgb, alpha: f32) -> Self {
        Self {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: alpha,
        }
    }

    fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
}

/// What DWM draws behind a window's transparent pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Mica Alt: the material for apps with tabs in the title bar (opaque terminal).
    MicaAlt,
    /// Acrylic: blurs what is behind the window (translucent terminal with `window.blur`).
    Acrylic,
    /// Nothing: transparent pixels show the desktop unblurred (translucent terminal without
    /// blur, the sliding dropdown), or no system backdrop exists (Windows 10).
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub backdrop: Backdrop,
    /// `window.opacity`: the strip is painted at this opacity when there is no backdrop.
    pub opacity: f32,
}

/// The OS light/dark setting (reported to the core with `set_appearance`).
pub fn system_appearance() -> pytty_core::Appearance {
    if read_dark_mode().unwrap_or(true) {
        pytty_core::Appearance::Dark
    } else {
        pytty_core::Appearance::Light
    }
}

impl Theme {
    /// The chrome theme for a window: the config's `theme.appearance` (or the OS setting) and
    /// `window.opacity` / `window.blur`. `slides` windows (the dropdown) never use Mica.
    pub fn from_config(config: &pytty_core::Config, slides: bool) -> Self {
        use pytty_core::config::AppearanceMode;
        let dark = match config.theme.appearance {
            AppearanceMode::System => system_appearance() == pytty_core::Appearance::Dark,
            AppearanceMode::Dark => true,
            AppearanceMode::Light => false,
        };
        let opacity = config.window.opacity.clamp(0.0, 1.0);
        let backdrop = match (
            frame::system_backdrop_supported(),
            opacity < 1.0,
            config.window.blur,
        ) {
            (false, ..) => Backdrop::None,
            (true, true, true) => Backdrop::Acrylic,
            (true, true, false) => Backdrop::None,
            (true, false, _) if slides => Backdrop::None,
            (true, false, _) => Backdrop::MicaAlt,
        };
        Self {
            dark,
            backdrop,
            opacity,
        }
    }

    pub fn palette(&self) -> Palette {
        if self.dark {
            Palette::dark(self)
        } else {
            Palette::light(self)
        }
    }
}

/// The user's accent colour (Windows' default blue if it cannot be read).
pub fn accent() -> Color {
    UISettings::new()
        .and_then(|s| s.GetColorValue(UIColorType::Accent))
        .map(|c| Color::rgba(c.R, c.G, c.B, c.A))
        .unwrap_or(Color::rgb(0x00, 0x78, 0xD4))
}

fn read_dark_mode() -> windows::core::Result<bool> {
    let fg = UISettings::new()?.GetColorValue(UIColorType::Foreground)?;
    Ok(Color::rgba(fg.R, fg.G, fg.B, fg.A).luminance() > 0.5)
}

/// The strip shows the backdrop through; without one it is painted, at the window opacity.
fn strip(theme: &Theme, solid: Color) -> Color {
    if theme.backdrop == Backdrop::None {
        solid.with_alpha(theme.opacity)
    } else {
        Color::TRANSPARENT
    }
}

/// Colours mirror Windows Terminal / WinUI 3 TabView and caption button resources.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Strip background when there is no Mica (transparent when there is).
    pub strip: Color,
    pub tab_selected: Color,
    pub tab_hover: Color,
    pub tab_pressed: Color,
    pub tab_separator: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_inactive: Color,
    pub button_hover: Color,
    pub button_pressed: Color,
    pub close_hover: Color,
    pub close_pressed: Color,
    pub close_glyph_active: Color,
    pub terminal_bg: Color,
    pub terminal_fg: Color,
    pub divider: Color,
    /// The config problem banner (WinUI InfoBar, warning): background, icon, button.
    pub banner: Color,
    pub banner_icon: Color,
    pub banner_button: Color,
    /// The row of a newer installed build (WinUI InfoBar, informational): background, icon.
    /// Its buttons are those of the banner.
    pub notice: Color,
    pub notice_icon: Color,
}

impl Palette {
    fn dark(theme: &Theme) -> Self {
        let terminal_bg = Color::rgb(0x0C, 0x0C, 0x0C);
        Self {
            strip: strip(theme, Color::rgb(0x20, 0x20, 0x20)),
            tab_selected: terminal_bg,
            tab_hover: Color::rgba(0xFF, 0xFF, 0xFF, 0x0F),
            tab_pressed: Color::rgba(0xFF, 0xFF, 0xFF, 0x0A),
            tab_separator: Color::rgba(0xFF, 0xFF, 0xFF, 0x28),
            text: Color::rgb(0xFF, 0xFF, 0xFF),
            text_secondary: Color::rgba(0xFF, 0xFF, 0xFF, 0xC5),
            text_inactive: Color::rgba(0xFF, 0xFF, 0xFF, 0x5D),
            button_hover: Color::rgba(0xFF, 0xFF, 0xFF, 0x0F),
            button_pressed: Color::rgba(0xFF, 0xFF, 0xFF, 0x0A),
            close_hover: Color::rgb(0xC4, 0x2B, 0x1C),
            close_pressed: Color::rgba(0xC4, 0x2B, 0x1C, 0xE6),
            close_glyph_active: Color::rgb(0xFF, 0xFF, 0xFF),
            terminal_bg,
            terminal_fg: Color::rgb(0xCC, 0xCC, 0xCC),
            divider: Color::rgba(0xFF, 0xFF, 0xFF, 0x30),
            banner: Color::rgb(0x43, 0x35, 0x19),
            banner_icon: Color::rgb(0xFC, 0xE1, 0x00),
            banner_button: Color::rgba(0xFF, 0xFF, 0xFF, 0x0F),
            notice: Color::rgb(0x2B, 0x2B, 0x2B),
            notice_icon: Color::rgb(0x60, 0xCD, 0xFF),
        }
    }

    fn light(theme: &Theme) -> Self {
        let terminal_bg = Color::rgb(0xF9, 0xF9, 0xF9);
        Self {
            strip: strip(theme, Color::rgb(0xF3, 0xF3, 0xF3)),
            tab_selected: terminal_bg,
            tab_hover: Color::rgba(0x00, 0x00, 0x00, 0x09),
            tab_pressed: Color::rgba(0x00, 0x00, 0x00, 0x06),
            tab_separator: Color::rgba(0x00, 0x00, 0x00, 0x24),
            text: Color::rgba(0x00, 0x00, 0x00, 0xE4),
            text_secondary: Color::rgba(0x00, 0x00, 0x00, 0x9E),
            text_inactive: Color::rgba(0x00, 0x00, 0x00, 0x5C),
            button_hover: Color::rgba(0x00, 0x00, 0x00, 0x09),
            button_pressed: Color::rgba(0x00, 0x00, 0x00, 0x06),
            close_hover: Color::rgb(0xC4, 0x2B, 0x1C),
            close_pressed: Color::rgba(0xC4, 0x2B, 0x1C, 0xE6),
            close_glyph_active: Color::rgb(0xFF, 0xFF, 0xFF),
            terminal_bg,
            terminal_fg: Color::rgb(0x1E, 0x1E, 0x1E),
            divider: Color::rgba(0x00, 0x00, 0x00, 0x30),
            banner: Color::rgb(0xFF, 0xF4, 0xCE),
            banner_icon: Color::rgb(0x9D, 0x5D, 0x00),
            banner_button: Color::rgba(0xFF, 0xFF, 0xFF, 0xB3),
            notice: Color::rgb(0xE9, 0xF1, 0xF9),
            notice_icon: Color::rgb(0x00, 0x5F, 0xB7),
        }
    }
}
