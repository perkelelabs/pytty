//! Direct2D/DirectWrite drawing of the chrome (tabs, caption buttons), the terminal-area
//! background with split dividers, and the IME composition overlay. Physical pixels throughout.

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows::core::{BOOL, Result, w};
use windows_numerics::Vector2;

use super::theme::{Color, Palette};
use crate::chrome::{CaptionButton, ChromeHit, ChromeLayout};
use crate::geometry::{Rect, Scale};

/// Segoe Fluent Icons code points (same in Segoe MDL2 Assets on Windows 10).
mod glyph {
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const ADD: &str = "\u{E710}";
    pub const TAB_CLOSE: &str = "\u{E711}";
    pub const TERMINAL: &str = "\u{E756}";
}

const TAB_RADIUS: f32 = 8.0;
const TAB_EAR: f32 = 4.0;
const SMALL_BUTTON_RADIUS: f32 = 4.0;

/// Text formats sized for one DPI. Recreated on WM_DPICHANGED.
pub struct Fonts {
    pub scale: Scale,
    tab: IDWriteTextFormat,
    caption_icons: IDWriteTextFormat,
    small_icons: IDWriteTextFormat,
    tab_icon: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(dwrite: &IDWriteFactory, scale: Scale) -> Result<Self> {
        let ui = pick_family(dwrite, &["Segoe UI Variable Text", "Segoe UI"]);
        let icons = pick_family(dwrite, &["Segoe Fluent Icons", "Segoe MDL2 Assets"]);
        let f = |family: &str, dip: f32, weight, align| text_format(dwrite, family, scale.px(dip), weight, align);
        Ok(Self {
            scale,
            tab: f(ui, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            caption_icons: f(icons, 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            small_icons: f(icons, 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            tab_icon: f(icons, 14.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }
}

fn pick_family<'a>(dwrite: &IDWriteFactory, candidates: &[&'a str]) -> &'a str {
    let mut collection = None;
    // SAFETY: out-pointer is a valid Option slot.
    if unsafe { dwrite.GetSystemFontCollection(&mut collection, false) }.is_ok()
        && let Some(collection) = collection
    {
        for name in candidates {
            let wide = super::util::wide(name);
            let (mut index, mut exists) = (0u32, BOOL(0));
            // SAFETY: NUL-terminated name, valid out-pointers.
            let found = unsafe { collection.FindFamilyName(super::util::pcwstr(&wide), &mut index, &mut exists) };
            if found.is_ok() && exists.as_bool() {
                return name;
            }
        }
    }
    candidates.last().copied().unwrap_or("Segoe UI")
}

fn text_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size_px: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    let family = super::util::wide(family);
    // SAFETY: NUL-terminated strings; the factory copies them.
    unsafe {
        let format = dwrite.CreateTextFormat(
            super::util::pcwstr(&family),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_px,
            w!("en-us"),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(align)?;
        let sign = dwrite.CreateEllipsisTrimmingSign(&format)?;
        let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
        format.SetTrimming(&trimming, &sign)?;
        Ok(format)
    }
}

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

/// Thin drawing helper: one brush, recoloured per primitive.
struct Painter<'a> {
    dc: &'a ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    fn new(dc: &'a ID2D1DeviceContext) -> Result<Self> {
        // SAFETY: drawing calls on a device context in a BeginDraw state, UI thread only.
        unsafe {
            dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            // ClearType needs an opaque background; the strip sits on Mica.
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = dc.CreateSolidColorBrush(&d2d_color(Color::TRANSPARENT), None)?;
            Ok(Self { dc, brush })
        }
    }

    fn color(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: live brush.
        unsafe { self.brush.SetColor(&d2d_color(c)) };
        &self.brush
    }

    fn fill(&self, r: Rect, c: Color) {
        if c.a > 0.0 && !r.is_empty() {
            // SAFETY: see `new`.
            unsafe { self.dc.FillRectangle(&d2d_rect(r), self.color(c)) };
        }
    }

    fn fill_rounded(&self, r: Rect, radius: f32, c: Color) {
        if c.a > 0.0 && !r.is_empty() {
            let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
            // SAFETY: see `new`.
            unsafe { self.dc.FillRoundedRectangle(&rr, self.color(c)) };
        }
    }

    fn text(&self, s: &str, format: &IDWriteTextFormat, r: Rect, c: Color) {
        if s.is_empty() || r.is_empty() {
            return;
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: see `new`.
        unsafe {
            self.dc.DrawText(
                &wide,
                format,
                &d2d_rect(r),
                self.color(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }
}

pub struct ChromeView<'a> {
    pub layout: &'a ChromeLayout,
    pub titles: &'a [String],
    pub selected: usize,
    pub hover: ChromeHit,
    pub pressed: ChromeHit,
    pub active: bool,
    pub maximized: bool,
    pub palette: &'a Palette,
}

pub fn chrome(dc: &ID2D1DeviceContext, factory: &ID2D1Factory1, fonts: &Fonts, v: &ChromeView<'_>) -> Result<()> {
    let p = Painter::new(dc)?;
    let pal = v.palette;
    let s = fonts.scale;
    p.fill(v.layout.strip, pal.strip);

    let text = if v.active { pal.text } else { pal.text_inactive };
    let text_dim = if v.active { pal.text_secondary } else { pal.text_inactive };

    for (i, slot) in v.layout.tabs.iter().enumerate() {
        let selected = i == v.selected;
        let r = slot.rect;
        if selected {
            fill_tab_shape(dc, factory, &p, r, s, pal.tab_selected)?;
        } else {
            let state_bg = match (v.pressed, v.hover) {
                (ChromeHit::Tab(j), _) if j == i => pal.tab_pressed,
                (_, ChromeHit::Tab(j) | ChromeHit::TabClose(j)) if j == i => pal.tab_hover,
                _ => Color::TRANSPARENT,
            };
            let inset = Rect::new(r.x + s.px(2.0), r.y + s.px(2.0), r.w - s.px(4.0), r.h - s.px(6.0));
            p.fill_rounded(inset, s.px(SMALL_BUTTON_RADIUS), state_bg);
            // Separator between two unselected tabs, as in WinUI TabView.
            let next_selected = i + 1 == v.selected;
            if !next_selected && i + 1 < v.layout.tabs.len() {
                let sep_h = s.px(16.0);
                p.fill(Rect::new(r.right() - 1.0, r.y + (r.h - sep_h) / 2.0, 1.0, sep_h), pal.tab_separator);
            }
        }

        let pad = s.px(12.0);
        let icon_w = s.px(16.0);
        let icon = Rect::new(r.x + pad, r.y, icon_w, r.h);
        p.text(glyph::TERMINAL, &fonts.tab_icon, icon, if selected { text } else { text_dim });

        let title_x = icon.right() + s.px(8.0);
        let title_right = slot.close.map_or(r.right() - pad, |c| c.x - s.px(4.0));
        let title = Rect::new(title_x, r.y, (title_right - title_x).max(0.0), r.h);
        let label = v.titles.get(i).map(String::as_str).unwrap_or("");
        p.text(label, &fonts.tab, title, if selected { text } else { text_dim });

        if let Some(close) = slot.close {
            let bg = match (v.pressed, v.hover) {
                (ChromeHit::TabClose(j), _) if j == i => pal.button_pressed,
                (_, ChromeHit::TabClose(j)) if j == i => pal.button_hover,
                _ => Color::TRANSPARENT,
            };
            p.fill_rounded(close, s.px(SMALL_BUTTON_RADIUS), bg);
            p.text(glyph::TAB_CLOSE, &fonts.small_icons, close, text_dim);
        }
    }

    let new_bg = match (v.pressed, v.hover) {
        (ChromeHit::NewTab, _) => pal.button_pressed,
        (_, ChromeHit::NewTab) => pal.button_hover,
        _ => Color::TRANSPARENT,
    };
    let new_tab = v.layout.new_tab.inset(s.px(4.0), s.px(2.0));
    p.fill_rounded(new_tab, s.px(SMALL_BUTTON_RADIUS), new_bg);
    p.text(glyph::ADD, &fonts.small_icons, new_tab, text);

    for (button, rect) in &v.layout.buttons {
        let hit = ChromeHit::Button(*button);
        let is_close = *button == CaptionButton::Close;
        let (bg, fg) = match (v.pressed == hit, v.hover == hit, is_close) {
            (true, _, true) => (pal.close_pressed, pal.close_glyph_active),
            (_, true, true) => (pal.close_hover, pal.close_glyph_active),
            (true, _, false) => (pal.button_pressed, text),
            (_, true, false) => (pal.button_hover, text),
            _ => (Color::TRANSPARENT, text),
        };
        p.fill(*rect, bg);
        let icon = match button {
            CaptionButton::Minimize => glyph::MINIMIZE,
            CaptionButton::Maximize if v.maximized => glyph::RESTORE,
            CaptionButton::Maximize => glyph::MAXIMIZE,
            CaptionButton::Close => glyph::CLOSE,
        };
        p.text(icon, &fonts.caption_icons, *rect, fg);
    }
    Ok(())
}

/// Selected-tab outline: rounded top corners and small outward "ears" at the bottom, so the
/// tab flows into the terminal area like WinUI's TabView.
fn fill_tab_shape(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    p: &Painter<'_>,
    r: Rect,
    s: Scale,
    color: Color,
) -> Result<()> {
    let radius = s.px(TAB_RADIUS);
    let ear = s.px(TAB_EAR);
    let (left, right, top, bottom) = (r.x, r.right(), r.y, r.bottom());
    let arc = |x: f32, y: f32, rad: f32, dir: D2D1_SWEEP_DIRECTION| D2D1_ARC_SEGMENT {
        point: Vector2 { X: x, Y: y },
        size: D2D_SIZE_F { width: rad, height: rad },
        rotationAngle: 0.0,
        sweepDirection: dir,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    // SAFETY: building and filling a geometry with live D2D objects on the UI thread.
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(Vector2 { X: left - ear, Y: bottom }, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddArc(&arc(left, bottom - ear, ear, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE));
        sink.AddLine(Vector2 { X: left, Y: top + radius });
        sink.AddArc(&arc(left + radius, top, radius, D2D1_SWEEP_DIRECTION_CLOCKWISE));
        sink.AddLine(Vector2 { X: right - radius, Y: top });
        sink.AddArc(&arc(right, top + radius, radius, D2D1_SWEEP_DIRECTION_CLOCKWISE));
        sink.AddLine(Vector2 { X: right, Y: bottom - ear });
        sink.AddArc(&arc(right + ear, bottom, ear, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        dc.FillGeometry(&path, p.color(color), None);
    }
    Ok(())
}

/// Terminal-area background with split dividers, in content-layer coordinates.
pub fn content(dc: &ID2D1DeviceContext, size: (f32, f32), dividers: &[Rect], bg: Color, divider: Color) -> Result<()> {
    let p = Painter::new(dc)?;
    p.fill(Rect::new(0.0, 0.0, size.0, size.1), bg);
    for d in dividers {
        p.fill(*d, divider);
    }
    Ok(())
}

/// What lies over a pane: dimming when it is an inactive split, and its badge.
pub struct PaneOverlay<'a> {
    pub size: (f32, f32),
    pub dim: Option<Color>,
    pub badge: Option<(&'a str, &'a IDWriteTextFormat, Color)>,
}

pub fn pane_overlay(dc: &ID2D1DeviceContext, v: &PaneOverlay<'_>, scale: Scale) -> Result<()> {
    let p = Painter::new(dc)?;
    let full = Rect::new(0.0, 0.0, v.size.0, v.size.1);
    if let Some(dim) = v.dim {
        p.fill(full, dim);
    }
    if let Some((text, format, color)) = v.badge {
        // Top right, large and translucent, like iTerm2's badges.
        let pad = scale.px(16.0);
        p.text(text, format, Rect::new(pad, pad, (full.w - 2.0 * pad).max(0.0), (full.h / 3.0).max(0.0)), color);
    }
    Ok(())
}

/// Bold UI font for pane badges, right aligned, sized by the caller from the pane.
pub fn badge_format(dwrite: &IDWriteFactory, size_px: f32) -> Result<IDWriteTextFormat> {
    let family = pick_family(dwrite, &["Segoe UI Variable Display", "Segoe UI"]);
    let format = text_format(dwrite, family, size_px, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
    // SAFETY: setting a property on our own format.
    unsafe { format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)? };
    Ok(format)
}

/// IME composition text drawn over the cursor cell: terminal colours, underlined, with
/// the IME caret.
pub struct PreeditView<'a> {
    pub text: &'a str,
    /// Caret position in UTF-16 units.
    pub caret: usize,
    pub size: (f32, f32),
    pub format: &'a IDWriteTextFormat,
    pub fg: Color,
    pub bg: Color,
}

pub fn preedit(dc: &ID2D1DeviceContext, v: &PreeditView<'_>) -> Result<()> {
    let p = Painter::new(dc)?;
    let full = Rect::new(0.0, 0.0, v.size.0, v.size.1);
    p.fill(full, v.bg);
    p.text(v.text, v.format, full, v.fg);
    let line = (v.size.1 / 16.0).max(1.0).round();
    p.fill(Rect::new(0.0, full.h - line, full.w, line), v.fg);
    // Caret: proportional estimate inside the run (monospace terminal font).
    let units = v.text.encode_utf16().count().max(1) as f32;
    let x = (full.w * v.caret as f32 / units).min(full.w - line);
    p.fill(Rect::new(x, 0.0, line, full.h), v.fg);
    Ok(())
}

/// Text format for the terminal font at `size_px`, for the IME overlay.
pub fn terminal_format(dwrite: &IDWriteFactory, family: Option<&str>, size_px: f32) -> Result<IDWriteTextFormat> {
    let family = match family {
        Some(f) => f,
        None => pick_family(dwrite, &["Cascadia Mono", "Consolas"]),
    };
    text_format(dwrite, family, size_px, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)
}
