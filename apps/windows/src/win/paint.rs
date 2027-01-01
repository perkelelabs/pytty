//! Direct2D/DirectWrite drawing of the chrome (tabs, caption buttons), the terminal-area
//! background with split dividers and pane title bars, and pane overlays (dimming, the drop
//! highlight of a pane drag). Physical pixels throughout.

use pytty_core::config::ProblemBanner;
use pytty_core::{AgentIcon, ProjectIcon, SidebarLook};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_ALTERNATE, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BEZIER_SEGMENT,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{BOOL, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use super::theme::{Color, Palette};
use crate::chrome::{CaptionButton, ChromeHit, ChromeLayout};
use crate::geometry::{Rect, Scale};
use crate::pane_bar::PaneBar;
use crate::sidebar::{self, AgentPlace, SidebarLayout};
use crate::sidebar_icons::{self, PathCmd};

/// Segoe Fluent Icons code points (same in Segoe MDL2 Assets on Windows 10).
mod glyph {
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const ADD: &str = "\u{E710}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const TAB_CLOSE: &str = "\u{E711}";
    pub const TERMINAL: &str = "\u{E756}";
    pub const PIN: &str = "\u{E718}";
    pub const PINNED: &str = "\u{E840}";
    pub const WARNING: &str = "\u{E7BA}";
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
    settings_icon: IDWriteTextFormat,
    tab_icon: IDWriteTextFormat,
    /// The label of the button of the config problem banner.
    button: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(dwrite: &IDWriteFactory, scale: Scale) -> Result<Self> {
        let ui = pick_family(dwrite, &["Segoe UI Variable Text", "Segoe UI"]);
        let icons = pick_family(dwrite, &["Segoe Fluent Icons", "Segoe MDL2 Assets"]);
        let f = |family: &str, dip: f32, weight, align| {
            text_format(dwrite, family, scale.px(dip), weight, align)
        };
        Ok(Self {
            scale,
            tab: f(
                ui,
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            caption_icons: f(
                icons,
                10.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            small_icons: f(
                icons,
                10.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            settings_icon: f(
                icons,
                14.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            tab_icon: f(
                icons,
                14.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            button: f(
                ui,
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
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
            let found = unsafe {
                collection.FindFamilyName(super::util::pcwstr(&wide), &mut index, &mut exists)
            };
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
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            ..Default::default()
        };
        format.SetTrimming(&trimming, &sign)?;
        Ok(format)
    }
}

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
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
            let rr = D2D1_ROUNDED_RECT {
                rect: d2d_rect(r),
                radiusX: radius,
                radiusY: radius,
            };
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

    /// Draw only in `r` until [`Painter::unclip`].
    fn clip(&self, r: Rect) {
        // SAFETY: see `new`.
        unsafe {
            self.dc
                .PushAxisAlignedClip(&d2d_rect(r), D2D1_ANTIALIAS_MODE_ALIASED)
        };
    }

    fn unclip(&self) {
        // SAFETY: ends the clip of `clip`.
        unsafe { self.dc.PopAxisAlignedClip() };
    }

    /// One line of two texts in two colours. It is cut as one text.
    fn two_tone(
        &self,
        dwrite: &IDWriteFactory,
        first_format: &IDWriteTextFormat,
        rest_format: &IDWriteTextFormat,
        r: Rect,
        first: (&str, Color),
        rest: (&str, Color),
    ) -> Result<()> {
        if r.is_empty() {
            return Ok(());
        }
        let mut wide: Vec<u16> = first.0.encode_utf16().collect();
        let start = wide.len() as u32;
        wide.extend(rest.0.encode_utf16());
        let range = DWRITE_TEXT_RANGE {
            startPosition: start,
            length: wide.len() as u32 - start,
        };
        // SAFETY: see `new`; the layout copies the text and keeps the brush.
        unsafe {
            let layout = dwrite.CreateTextLayout(&wide, first_format, r.w, r.h)?;
            layout.SetFontWeight(rest_format.GetFontWeight(), range)?;
            let brush = self.dc.CreateSolidColorBrush(&d2d_color(rest.1), None)?;
            layout.SetDrawingEffect(&brush, range)?;
            self.layout(&layout, r, first.1);
        }
        Ok(())
    }

    /// A text on as many lines as `r` has room for.
    fn wrapped(
        &self,
        dwrite: &IDWriteFactory,
        format: &IDWriteTextFormat,
        r: Rect,
        text: &str,
        color: Color,
        bold: bool,
    ) -> Result<()> {
        if r.is_empty() {
            return Ok(());
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: see `new`; the layout copies the text.
        unsafe {
            let layout = dwrite.CreateTextLayout(&wide, format, r.w, r.h)?;
            if bold {
                let all = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, all)?;
            }
            self.layout(&layout, r, color);
        }
        Ok(())
    }

    fn layout(&self, layout: &IDWriteTextLayout, r: Rect, color: Color) {
        // SAFETY: see `new`.
        unsafe {
            self.dc.DrawTextLayout(
                Vector2 { X: r.x, Y: r.y },
                layout,
                self.color(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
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
    /// Per tab: the status dot of its pane that needs the user most (OSC 7501 / 21337).
    pub indicators: &'a [Option<Color>],
    /// The config problem banner.
    pub banner: Option<&'a ProblemBanner>,
}

pub fn chrome(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    fonts: &Fonts,
    v: &ChromeView<'_>,
) -> Result<()> {
    let p = Painter::new(dc)?;
    let pal = v.palette;
    let s = fonts.scale;
    p.fill(v.layout.strip, pal.strip);

    let text = if v.active {
        pal.text
    } else {
        pal.text_inactive
    };
    let text_dim = if v.active {
        pal.text_secondary
    } else {
        pal.text_inactive
    };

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
            let inset = Rect::new(
                r.x + s.px(2.0),
                r.y + s.px(2.0),
                r.w - s.px(4.0),
                r.h - s.px(6.0),
            );
            p.fill_rounded(inset, s.px(SMALL_BUTTON_RADIUS), state_bg);
            // Separator between two unselected tabs, as in WinUI TabView.
            let next_selected = i + 1 == v.selected;
            if !next_selected && i + 1 < v.layout.tabs.len() {
                let sep_h = s.px(16.0);
                p.fill(
                    Rect::new(r.right() - 1.0, r.y + (r.h - sep_h) / 2.0, 1.0, sep_h),
                    pal.tab_separator,
                );
            }
        }

        let pad = s.px(12.0);
        let icon_w = s.px(16.0);
        let icon = Rect::new(r.x + pad, r.y, icon_w, r.h);
        p.text(
            glyph::TERMINAL,
            &fonts.tab_icon,
            icon,
            if selected { text } else { text_dim },
        );
        if let Some(Some(dot)) = v.indicators.get(i) {
            // A status dot over the icon's top-right corner.
            let d = s.px(8.0);
            let dot_rect = Rect::new(icon.right() - d / 2.0, r.y + r.h / 2.0 - s.px(9.0), d, d);
            p.fill_rounded(dot_rect, d / 2.0, *dot);
        }

        let title_x = icon.right() + s.px(8.0);
        let title_right = slot.close.map_or(r.right() - pad, |c| c.x - s.px(4.0));
        let title = Rect::new(title_x, r.y, (title_right - title_x).max(0.0), r.h);
        let label = v.titles.get(i).map(String::as_str).unwrap_or("");
        p.text(
            label,
            &fonts.tab,
            title,
            if selected { text } else { text_dim },
        );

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

    if v.layout.new_tab.w > 0.0 {
        let new_bg = match (v.pressed, v.hover) {
            (ChromeHit::NewTab, _) => pal.button_pressed,
            (_, ChromeHit::NewTab) => pal.button_hover,
            _ => Color::TRANSPARENT,
        };
        let new_tab = v.layout.new_tab.inset(s.px(4.0), s.px(2.0));
        p.fill_rounded(new_tab, s.px(SMALL_BUTTON_RADIUS), new_bg);
        p.text(glyph::ADD, &fonts.small_icons, new_tab, text);
    }

    if !v.layout.settings.is_empty() {
        let bg = match (v.pressed, v.hover) {
            (ChromeHit::Settings, _) => pal.button_pressed,
            (_, ChromeHit::Settings) => pal.button_hover,
            _ => Color::TRANSPARENT,
        };
        let settings = v.layout.settings;
        p.fill_rounded(
            settings.inset(s.px(4.0), s.px(2.0)),
            s.px(SMALL_BUTTON_RADIUS),
            bg,
        );
        p.text(glyph::SETTINGS, &fonts.settings_icon, settings, text);
    }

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

    if let (Some(layout), Some(banner)) = (v.layout.banner, v.banner) {
        p.fill(layout.rect, pal.banner);
        p.text(
            glyph::WARNING,
            &fonts.tab_icon,
            layout.icon,
            pal.banner_icon,
        );
        p.text(&banner.text, &fonts.tab, layout.text, pal.text);
        let radius = s.px(SMALL_BUTTON_RADIUS);
        let fix = layout
            .fix
            .zip(banner.fix.as_ref())
            .map(|(rect, fix)| (rect, fix.label, ChromeHit::BannerFix));
        let more = (layout.button, banner.more.label(), ChromeHit::BannerButton);
        for (rect, label, hit) in fix.into_iter().chain([more]) {
            p.fill_rounded(rect, radius, pal.banner_button);
            let state = if v.pressed == hit {
                pal.button_pressed
            } else if v.hover == hit {
                pal.button_hover
            } else {
                Color::TRANSPARENT
            };
            p.fill_rounded(rect, radius, state);
            p.text(label, &fonts.button, rect, pal.text);
        }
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
        size: D2D_SIZE_F {
            width: rad,
            height: rad,
        },
        rotationAngle: 0.0,
        sweepDirection: dir,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    // SAFETY: building and filling a geometry with live D2D objects on the UI thread.
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(
            Vector2 {
                X: left - ear,
                Y: bottom,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        sink.AddArc(&arc(
            left,
            bottom - ear,
            ear,
            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
        ));
        sink.AddLine(Vector2 {
            X: left,
            Y: top + radius,
        });
        sink.AddArc(&arc(
            left + radius,
            top,
            radius,
            D2D1_SWEEP_DIRECTION_CLOCKWISE,
        ));
        sink.AddLine(Vector2 {
            X: right - radius,
            Y: top,
        });
        sink.AddArc(&arc(
            right,
            top + radius,
            radius,
            D2D1_SWEEP_DIRECTION_CLOCKWISE,
        ));
        sink.AddLine(Vector2 {
            X: right,
            Y: bottom - ear,
        });
        sink.AddArc(&arc(
            right + ear,
            bottom,
            ear,
            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
        ));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        dc.FillGeometry(&path, p.color(color), None);
    }
    Ok(())
}

/// How a small button looks under the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonState {
    #[default]
    Normal,
    Hover,
    Pressed,
}

/// One pane's title bar as drawn.
pub struct BarView<'a> {
    pub bar: &'a PaneBar,
    pub title: &'a str,
    /// The pane has the window's focus.
    pub focused: bool,
    /// The pane is the window's pinned pane: the pin is lit.
    pub pinned: bool,
    /// Pointer is hovering this collapsed bar/strip.
    pub hovered: bool,
    pub pin: ButtonState,
}

/// The terminal area below the pane visuals.
pub struct ContentView<'a> {
    pub size: (f32, f32),
    /// Where the panes start: the sidebar is left of it.
    pub left: f32,
    pub dividers: &'a [Rect],
    pub bars: &'a [BarView<'a>],
    /// Where a dragged pane would land (the part over a terminal is in that pane's overlay).
    pub highlight: Option<(Rect, Color)>,
    pub active: bool,
    pub accent: Color,
    pub palette: &'a Palette,
}

/// Terminal-area background with split dividers and pane title bars, in content-layer
/// coordinates. The bars use the tab strip's fonts and colours on the terminal background.
pub fn content(dc: &ID2D1DeviceContext, fonts: &Fonts, v: &ContentView<'_>) -> Result<()> {
    let p = Painter::new(dc)?;
    let pal = v.palette;
    let s = fonts.scale;
    p.fill(
        Rect::new(v.left, 0.0, v.size.0 - v.left, v.size.1),
        pal.terminal_bg,
    );
    for d in v.dividers {
        p.fill(*d, pal.divider);
    }
    for b in v.bars {
        let r = b.bar.rect;
        let bg = if b.bar.collapsed && b.hovered {
            pal.button_hover
        } else {
            pal.tab_hover
        };
        p.fill(r, bg);
        let text = match (v.active, b.focused) {
            (true, true) => pal.text,
            (true, false) => pal.text_secondary,
            (false, _) => pal.text_inactive,
        };
        if b.bar.vertical {
            let pad = s.px(8.0);
            let avail = (r.h - 2.0 * pad).max(0.0);
            if !b.title.is_empty() && avail > 0.0 {
                // Rotate -90 deg (reads bottom-to-top) centered inside `r`, preserving the
                // compositor surface's BeginDraw offset transform.
                let mut prev = Matrix3x2::identity();
                // SAFETY: live device context in BeginDraw.
                unsafe { dc.GetTransform(&mut prev) };
                let rot = Matrix3x2 {
                    M11: 0.0,
                    M12: -1.0,
                    M21: 1.0,
                    M22: 0.0,
                    M31: r.x,
                    M32: r.bottom() - pad,
                };
                let combined = rot * prev;
                // SAFETY: live device context in BeginDraw.
                unsafe { dc.SetTransform(&combined) };
                p.text(
                    b.title,
                    &fonts.button,
                    Rect::new(0.0, 0.0, avail, r.w),
                    text,
                );
                // SAFETY: restore prior transform.
                unsafe { dc.SetTransform(&prev) };
            }
            continue;
        }
        if !b.bar.collapsed {
            p.fill(
                Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0),
                pal.tab_separator,
            );
        }
        p.text(b.title, &fonts.tab, b.bar.title, text);
        if let Some(pin) = b.bar.pin {
            let bg = match b.pin {
                ButtonState::Pressed => pal.button_pressed,
                ButtonState::Hover => pal.button_hover,
                ButtonState::Normal => Color::TRANSPARENT,
            };
            p.fill_rounded(pin, s.px(SMALL_BUTTON_RADIUS), bg);
            let (icon, color) = if b.pinned {
                (glyph::PINNED, v.accent)
            } else {
                (glyph::PIN, text)
            };
            p.text(icon, &fonts.small_icons, pin, color);
        }
    }
    if let Some((rect, color)) = v.highlight {
        p.fill(rect, color);
    }
    Ok(())
}

/// A pane's overlay, above its terminal: the dimming of an inactive split pane
/// (`window.dim_inactive_panes`) and the part of a pane drag's drop highlight over it.
pub fn pane_overlay(
    dc: &ID2D1DeviceContext,
    size: (f32, f32),
    dim: Option<Color>,
    highlight: Option<(Rect, Color)>,
) -> Result<()> {
    let p = Painter::new(dc)?;
    if let Some(dim) = dim {
        p.fill(Rect::new(0.0, 0.0, size.0, size.1), dim);
    }
    if let Some((rect, color)) = highlight {
        p.fill(rect, color);
    }
    Ok(())
}

/// The text formats of the sidebar, in the font of the terminal.
pub struct SidebarFonts {
    scale: Scale,
    family: Option<String>,
    points: f32,
    text: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    centered: IDWriteTextFormat,
    trailing: IDWriteTextFormat,
    /// The title of an agent, on up to two lines.
    title: IDWriteTextFormat,
}

impl SidebarFonts {
    pub fn new(dwrite: &IDWriteFactory, look: &SidebarLook, scale: Scale) -> Result<Self> {
        // DirectWrite sees only installed fonts here, not those of `[font] files`.
        let fallback = ["Cascadia Mono", "Consolas"];
        let candidates: Vec<&str> = look
            .font_family
            .as_deref()
            .into_iter()
            .chain(fallback)
            .collect();
        let family = pick_family(dwrite, &candidates);
        let size = sidebar::font_px(look.font_size, scale);
        let format = |weight, align| text_format(dwrite, family, size, weight, align);
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let title = format(normal, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let line = sidebar::title_line(size);
        // SAFETY: settings of a format of our own.
        unsafe {
            title.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            title.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            title.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.8)?;
        }
        Ok(Self {
            scale,
            title,
            family: look.font_family.clone(),
            points: look.font_size,
            text: format(normal, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            heading: format(DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            centered: format(normal, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            trailing: format(normal, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
        })
    }

    /// Whether these are the formats for `look` at `scale`.
    pub fn fits(&self, look: &SidebarLook, scale: Scale) -> bool {
        self.scale == scale && self.points == look.font_size && self.family == look.font_family
    }

    /// The lines that `title` needs in a sidebar `width` wide, up to
    /// [`sidebar::TITLE_LINES`]; 0 without a title.
    pub fn title_lines(&self, dwrite: &IDWriteFactory, title: &str, width: f32) -> usize {
        if title.is_empty() {
            return 0;
        }
        let size = sidebar::font_px(self.points, self.scale);
        let row = Rect::new(0.0, 0.0, width, size);
        let (_, text, _) = sidebar::row_columns(row, size, self.scale, 0);
        let (_, text) = sidebar::icon_column(text, size, self.scale);
        let wide: Vec<u16> = title.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: the layout copies the text; the out-pointer is valid.
        let measured = unsafe {
            dwrite
                .CreateTextLayout(&wide, &self.title, text.w.max(1.0), f32::MAX)
                .and_then(|layout| layout.GetMetrics(&mut metrics))
        };
        match measured {
            Ok(()) => (metrics.lineCount as usize).clamp(1, sidebar::TITLE_LINES),
            Err(_) => 1,
        }
    }
}

/// The DirectWrite factory of the process, to measure text without a GPU device.
pub fn dwrite_factory() -> Result<IDWriteFactory> {
    // SAFETY: plain factory creation.
    unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
}

/// A machine or a space.
pub struct SidebarRow<'a> {
    pub rect: Rect,
    pub selected: bool,
    pub hovered: bool,
    /// What is dragged lands here.
    pub target: bool,
    pub symbol: Option<(&'static str, Color)>,
    /// The number of a space; the shortcuts have those up to 9.
    pub number: Option<usize>,
    /// Project favicon of a space, when decoded as pixels.
    pub icon: Option<&'a ProjectIcon>,
    /// Reserve the favicon column so space names align when any space has a favicon.
    pub icon_column: bool,
    pub name: &'a str,
    /// A word at the right end: the link of a machine.
    pub word: &'a str,
    pub dim: bool,
}

/// A row of the agents list.
pub struct SidebarAgent<'a> {
    pub place: AgentPlace,
    /// `None` for a heading row.
    pub symbol: Option<(&'static str, Color)>,
    /// Program icon; `None` for a heading row.
    pub icon: Option<AgentIcon>,
    /// Where the agent is, or the text of a heading row.
    pub heading: &'a str,
    /// The program.
    pub about: &'a str,
    pub title: &'a str,
    pub bold: bool,
    pub selected: bool,
    pub hovered: bool,
    /// The row is dragged: only its picture has the full colours.
    pub dim: bool,
}

pub struct SidebarView<'a> {
    pub layout: &'a SidebarLayout,
    pub look: &'a SidebarLook,
    /// `window.opacity`, as behind the terminal.
    pub opacity: f32,
    pub divider: Color,
    pub rows: &'a [SidebarRow<'a>],
    pub new_space_hovered: bool,
    pub agents: &'a [SidebarAgent<'a>],
    /// The picture of the dragged agent row.
    pub dragged: Option<&'a SidebarAgent<'a>>,
    /// The agents are in the priority order.
    pub priority: bool,
    pub sort_label: &'a str,
    pub sort_hovered: bool,
}

/// Draw a 24x24 vector `AgentIcon` into `rect` in `color`.
fn draw_agent_icon(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    p: &Painter<'_>,
    icon: AgentIcon,
    rect: Rect,
    color: Color,
) -> Result<()> {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return Ok(());
    }
    let sx = rect.w / 24.0;
    let sy = rect.h / 24.0;
    let pt = |x: f32, y: f32| Vector2 {
        X: rect.x + x * sx,
        Y: rect.y + y * sy,
    };
    let paths = sidebar_icons::parse_agent_svg(icon.svg());
    // SAFETY: building and filling D2D path geometries on the UI thread with live resources.
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
        for cmds in &paths {
            let mut open = false;
            for &cmd in cmds {
                match cmd {
                    PathCmd::MoveTo(x, y) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        }
                        sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                    }
                    PathCmd::LineTo(x, y) if open => {
                        sink.AddLine(pt(x, y));
                    }
                    PathCmd::CubicTo { c1, c2, to } if open => {
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: pt(c1.0, c1.1),
                            point2: pt(c2.0, c2.1),
                            point3: pt(to.0, to.1),
                        });
                    }
                    PathCmd::QuadTo { c, to } if open => {
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: pt(c.0, c.1),
                            point2: pt(to.0, to.1),
                        });
                    }
                    PathCmd::ArcTo {
                        rx,
                        ry,
                        x_rotation,
                        large_arc,
                        sweep,
                        to,
                    } if open => {
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: pt(to.0, to.1),
                            size: D2D_SIZE_F {
                                width: rx * sx,
                                height: ry * sy,
                            },
                            rotationAngle: x_rotation,
                            sweepDirection: if sweep {
                                D2D1_SWEEP_DIRECTION_CLOCKWISE
                            } else {
                                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                            },
                            arcSize: if large_arc {
                                D2D1_ARC_SIZE_LARGE
                            } else {
                                D2D1_ARC_SIZE_SMALL
                            },
                        });
                    }
                    PathCmd::Close if open => {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                    _ => {}
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
        }
        sink.Close()?;
        p.brush.SetColor(&color.into());
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.FillGeometry(&path, &p.brush, None);
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
    }
    Ok(())
}

/// Draw a decoded pixel favicon (`ProjectIcon::Pixels`) into `rect`. SVG favicons are skipped.
fn draw_project_icon(
    dc: &ID2D1DeviceContext,
    icon: &ProjectIcon,
    rect: Rect,
    opacity: f32,
) -> Result<()> {
    let ProjectIcon::Pixels {
        width,
        height,
        rgba,
    } = icon
    else {
        return Ok(());
    };
    if *width == 0
        || *height == 0
        || rect.w <= 0.0
        || rect.h <= 0.0
        || rgba.len() < (*width as usize) * (*height as usize) * 4
    {
        return Ok(());
    }
    let bgra = sidebar_icons::rgba_to_premultiplied_bgra(rgba);
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let dest = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    let rt: &ID2D1RenderTarget = dc;
    // SAFETY: `bgra` has `width * height * 4` bytes and outlives `CreateBitmap`.
    unsafe {
        let bitmap = rt.CreateBitmap(
            D2D_SIZE_U {
                width: *width,
                height: *height,
            },
            Some(bgra.as_ptr().cast()),
            *width * 4,
            &props,
        )?;
        rt.DrawBitmap(
            &bitmap,
            Some(&dest),
            opacity,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
    }
    Ok(())
}

/// The rows of the agents list.
fn sidebar_agents(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    p: &Painter<'_>,
    dwrite: &IDWriteFactory,
    fonts: &SidebarFonts,
    v: &SidebarView<'_>,
) -> Result<()> {
    let s = fonts.scale;
    let dim = Color::from_rgb(v.look.dim, 1.0);
    let size = sidebar::font_px(fonts.points, s);
    if v.agents.is_empty() {
        let row = Rect {
            h: v.layout.row_height,
            ..v.layout.agents_view
        };
        let (symbol, name, _) = sidebar::row_columns(row, size, s, 0);
        let rect = Rect::new(symbol.x, row.y, name.right() - symbol.x, row.h);
        p.text("no agents", &fonts.text, rect, dim);
    }
    agent_rows(dc, factory, p, dwrite, fonts, v, v.agents)
}

/// `rows`, each at its own place.
fn agent_rows(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    p: &Painter<'_>,
    dwrite: &IDWriteFactory,
    fonts: &SidebarFonts,
    v: &SidebarView<'_>,
    rows: &[SidebarAgent<'_>],
) -> Result<()> {
    let s = fonts.scale;
    let solid = |color| Color::from_rgb(color, 1.0);
    let (text, dim) = (solid(v.look.foreground), solid(v.look.dim));
    let selected = solid(v.look.selected);
    let size = sidebar::font_px(fonts.points, s);
    for row in rows {
        if let Some(tier) = row.place.tier {
            p.fill(tier, v.divider);
        }
        if row.selected {
            p.fill(row.place.rect, selected);
        } else if row.hovered {
            p.fill(row.place.rect, selected.with_alpha(0.5));
        }
        let Some((state, state_color)) = row.symbol else {
            let (symbol, name, _) = sidebar::row_columns(row.place.line, size, s, 0);
            let rect = Rect::new(symbol.x, name.y, name.right() - symbol.x, name.h);
            p.text(row.heading, &fonts.text, rect, dim);
            continue;
        };
        let (color, dim) = if row.dim {
            (dim, dim)
        } else if row.selected {
            let color = solid(v.look.selected_foreground);
            (color, color)
        } else {
            (text, dim)
        };
        let has_title = !row.title.is_empty();
        // In the priority order the title is the first line.
        let title_first = v.priority && has_title;
        let first = if title_first {
            Rect {
                h: sidebar::title_line(size),
                ..row.place.title
            }
        } else {
            row.place.line
        };
        let (symbol, first_rest, _) = sidebar::row_columns(first, size, s, 0);
        p.text(state, &fonts.text, symbol, state_color);
        let (icon_rect, _) = sidebar::icon_column(first_rest, size, s);
        if let Some(icon) = row.icon {
            let icon_color = Color::from_rgb(
                v.look.agent_icon_color(icon),
                if row.dim { 0.5 } else { 1.0 },
            );
            draw_agent_icon(dc, factory, p, icon, icon_rect, icon_color)?;
        }

        let bold = |on: bool| if on { &fonts.heading } else { &fonts.text };
        if v.priority && !has_title {
            // One line: the place, and the program at the right end.
            let trailing = row.about.chars().count();
            let (_, name, word) = sidebar::row_columns(row.place.line, size, s, trailing);
            let (_, name) = sidebar::icon_column(name, size, s);
            p.text(row.heading, bold(row.bold), name, color);
            p.text(row.about, &fonts.trailing, word, dim);
            continue;
        }
        let (_, line, _) = sidebar::row_columns(row.place.line, size, s, 0);
        let (_, line) = sidebar::icon_column(line, size, s);
        let (place_color, place_bold) = if title_first {
            (dim, false)
        } else {
            (color, row.bold)
        };
        let about = format!(" \u{b7} {}", row.about);
        p.two_tone(
            dwrite,
            bold(place_bold),
            &fonts.text,
            line,
            (row.heading, place_color),
            (&about, dim),
        )?;
        if has_title {
            let (_, title, _) = sidebar::row_columns(row.place.title, size, s, 0);
            let (_, title) = sidebar::icon_column(title, size, s);
            let title_color = if title_first { color } else { dim };
            p.wrapped(
                dwrite,
                &fonts.title,
                title,
                row.title,
                title_color,
                title_first && row.bold,
            )?;
        }
    }
    Ok(())
}

/// The sidebar, in the coordinates of the content area.
pub fn sidebar(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    dwrite: &IDWriteFactory,
    fonts: &SidebarFonts,
    v: &SidebarView<'_>,
) -> Result<()> {
    let p = Painter::new(dc)?;
    let s = fonts.scale;
    let solid = |color| Color::from_rgb(color, 1.0);
    let (text, dim) = (solid(v.look.foreground), solid(v.look.dim));
    let selected = solid(v.look.selected);
    let l = v.layout;
    let size = sidebar::font_px(fonts.points, s);
    p.fill(
        Rect::new(0.0, 0.0, l.width(), l.rect.h),
        Color::from_rgb(v.look.background, v.opacity),
    );
    p.fill(l.separator, v.divider);
    p.fill(l.divider, v.divider);

    p.clip(l.upper);
    let headings = [
        l.machines_heading.map(|rect| (rect, "machines")),
        Some((l.spaces_heading, "spaces")),
    ];
    for (rect, title) in headings.into_iter().flatten() {
        let (symbol, name, _) = sidebar::row_columns(rect, size, s, 0);
        let rect = Rect::new(symbol.x, rect.y, name.right() - symbol.x, rect.h);
        p.text(title, &fonts.heading, rect, dim);
    }
    if v.new_space_hovered {
        p.fill_rounded(l.new_space, s.px(SMALL_BUTTON_RADIUS), selected);
    }
    p.text("+", &fonts.centered, l.new_space, dim);

    for row in v.rows {
        let lit = row.selected || row.target;
        let background = if lit {
            selected
        } else if row.hovered {
            selected.with_alpha(0.5)
        } else {
            Color::TRANSPARENT
        };
        p.fill(row.rect, background);
        if row.target {
            let mark = Rect::new(row.rect.x, row.rect.y, s.px(3.0), row.rect.h);
            p.fill(mark, super::theme::accent());
        }
        let dim = if lit && !row.dim {
            solid(v.look.selected_foreground)
        } else {
            dim
        };
        let trailing = row.word.chars().count();
        let (symbol, mut name, word) = sidebar::row_columns(row.rect, size, s, trailing);
        if let Some((state, color)) = row.symbol {
            p.text(state, &fonts.text, symbol, color);
        }
        if let Some(number) = row.number {
            // Two cells, as wide as the symbol, so that the names line up.
            let width = symbol.w.min(name.w);
            if number <= 9 {
                let rect = Rect::new(name.x, name.y, width, name.h);
                p.text(&number.to_string(), &fonts.text, rect, dim);
            }
            name = Rect::new(name.x + width, name.y, name.w - width, name.h);
        }
        if row.icon_column {
            let (icon_rect, rest) = sidebar::icon_column(name, size, s);
            if let Some(icon) = row.icon {
                draw_project_icon(dc, icon, icon_rect, if row.dim { 0.5 } else { 1.0 })?;
            }
            name = rest;
        }
        let color = match (lit, row.dim) {
            (_, true) => dim,
            (true, false) => solid(v.look.selected_foreground),
            (false, false) => text,
        };
        p.text(row.name, &fonts.text, name, color);
        p.text(row.word, &fonts.trailing, word, dim);
    }
    p.unclip();

    let (symbol, name, _) = sidebar::row_columns(l.agents_heading, size, s, 0);
    let heading = Rect::new(symbol.x, name.y, l.sort.x - symbol.x, name.h);
    p.text("agents", &fonts.heading, heading, dim);
    let sort = if v.sort_hovered { text } else { dim };
    p.text(v.sort_label, &fonts.trailing, l.sort, sort);

    p.clip(l.agents_view);
    let result = sidebar_agents(dc, factory, &p, dwrite, fonts, v);
    p.unclip();
    result?;

    for thumb in l.scroll_thumbs(s).into_iter().flatten() {
        p.fill_rounded(thumb, thumb.w / 2.0, dim.with_alpha(0.5));
    }
    if let Some(row) = v.dragged {
        p.clip(Rect::new(0.0, 0.0, l.width(), l.rect.h));
        let result = agent_rows(dc, factory, &p, dwrite, fonts, v, std::slice::from_ref(row));
        p.unclip();
        result?;
    }
    Ok(())
}
