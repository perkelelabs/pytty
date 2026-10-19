//! System theme (light/dark, accent) and the chrome palette derived from it.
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
        Self { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: a as f32 / 255.0 }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub accent: Color,
    /// Mica Alt backdrop is available (Windows 11 22H2+); otherwise the strip is painted solid.
    pub backdrop: bool,
}

impl Theme {
    pub fn system() -> Self {
        let (dark, accent) = read_ui_settings().unwrap_or((true, Color::rgb(0x00, 0x78, 0xD4)));
        Self { dark, accent, backdrop: frame::system_backdrop_supported() }
    }

    pub fn palette(&self) -> Palette {
        if self.dark { Palette::dark(self) } else { Palette::light(self) }
    }
}

fn read_ui_settings() -> windows::core::Result<(bool, Color)> {
    let settings = UISettings::new()?;
    let fg = settings.GetColorValue(UIColorType::Foreground)?;
    let accent = settings.GetColorValue(UIColorType::Accent)?;
    let fg = Color::rgba(fg.R, fg.G, fg.B, fg.A);
    Ok((fg.luminance() > 0.5, Color::rgba(accent.R, accent.G, accent.B, accent.A)))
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
    pub focus: Color,
}

impl Palette {
    fn dark(theme: &Theme) -> Self {
        let terminal_bg = Color::rgb(0x0C, 0x0C, 0x0C);
        Self {
            strip: if theme.backdrop { Color::TRANSPARENT } else { Color::rgb(0x20, 0x20, 0x20) },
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
            focus: theme.accent,
        }
    }

    fn light(theme: &Theme) -> Self {
        let terminal_bg = Color::rgb(0xF9, 0xF9, 0xF9);
        Self {
            strip: if theme.backdrop { Color::TRANSPARENT } else { Color::rgb(0xF3, 0xF3, 0xF3) },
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
            focus: theme.accent,
        }
    }
}
