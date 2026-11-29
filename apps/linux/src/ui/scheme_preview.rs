//! Colour scheme previews for the preferences window: a short sample session in a scheme's
//! colours (the dark and the light scheme in use above the scheme pickers, one scheme on
//! its page) and palette swatches. Static styles are in `KukkaApplication::load_css`.

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{glib, pango};
use kukka_core::frame_types::Rgb;
use kukka_core::{Appearance, Theme};

use super::app::with_ws;

/// How a run of sample text is coloured.
#[derive(Clone, Copy)]
enum Ink {
    Fg,
    Ansi(u8),
    Bold(u8),
    BoldFg,
    Selected,
    Cursor,
}

use Ink::*;

const SAMPLE: &[&[(Ink, &str)]] = &[
    &[(Bold(4), "~/kukka"), (Fg, " $ git diff")],
    &[(BoldFg, "diff --git a/hello b/hello")],
    &[(Ansi(6), "@@ -1 +1 @@")],
    &[(Ansi(1), "-Hello, world")],
    &[(Ansi(2), "+Hello, kukka!")],
    &[(Bold(4), "~/kukka"), (Fg, " $ ls")],
    &[
        (Bold(4), "docs"),
        (Fg, "  "),
        (Bold(6), "link"),
        (Fg, "  "),
        (Bold(5), "logo.png"),
        (Fg, "  "),
        (Bold(2), "run.sh"),
    ],
    &[
        (Bold(4), "~/kukka"),
        (Fg, " $ echo "),
        (Selected, "selected"),
        (Fg, " "),
        (Cursor, " "),
    ],
];

/// CSS for colours only known at run time, on the display while this value lives.
pub struct Css(gtk::CssProvider);

impl Css {
    pub fn new() -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        Self(provider)
    }

    pub fn load(&self, css: &str) {
        self.0.load_from_string(css);
    }
}

impl Drop for Css {
    fn drop(&mut self) {
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_remove_provider_for_display(&display, &self.0);
        }
    }
}

/// A CSS class name no other widget uses, for a rule with one widget's colours.
pub fn unique_class() -> String {
    thread_local!(static NEXT: Cell<u64> = const { Cell::new(0) });
    format!("kukka-scheme-{}", NEXT.replace(NEXT.get() + 1))
}

/// A sample session pane with an optional caption above it.
pub struct Sample {
    pub widget: gtk::Box,
    caption: gtk::Label,
    text: gtk::Label,
    class: String,
}

impl Sample {
    pub fn new() -> Self {
        let class = unique_class();
        let caption = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["heading"])
            .visible(false)
            .build();
        let text = gtk::Label::builder()
            .xalign(0.0)
            .use_markup(true)
            .css_classes(["kukka-scheme-preview", class.as_str()])
            .build();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.append(&caption);
        widget.append(&text);
        Self {
            widget,
            caption,
            text,
            class,
        }
    }

    /// Shows `theme` in the configured font; returns the CSS rule for its background.
    pub fn show(&self, caption: Option<&str>, theme: &Theme, family: Option<&str>) -> String {
        self.caption.set_visible(caption.is_some());
        self.caption.set_label(caption.unwrap_or_default());
        self.text.set_markup(&sample_markup(theme));
        self.text.set_attributes(Some(&font_attributes(family)));
        format!(
            ".{} {{ background-color: {}; }}\n",
            self.class,
            theme.background.to_hex()
        )
    }
}

/// The dark and the light scheme in use, side by side; refreshed after every edit.
pub struct SchemePreview {
    panes: [Sample; 2],
    css: Css,
    style_handler: Cell<Option<glib::SignalHandlerId>>,
}

impl SchemePreview {
    /// Builds the preview group; it follows the system's light/dark changes while it lives.
    pub fn new() -> (Rc<Self>, adw::PreferencesGroup) {
        let wrap = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(12)
            .justify(adw::JustifyMode::Fill)
            .justify_last_line(true)
            .build();
        let panes = [Sample::new(), Sample::new()];
        for pane in &panes {
            wrap.append(&pane.widget);
        }
        let group = adw::PreferencesGroup::new();
        group.add(&wrap);
        let preview = Rc::new(Self {
            panes,
            css: Css::new(),
            style_handler: Cell::new(None),
        });
        let weak = Rc::downgrade(&preview);
        let handler = adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(preview) = weak.upgrade() {
                preview.refresh();
            }
        });
        preview.style_handler.set(Some(handler));
        preview.refresh();
        (preview, group)
    }

    /// Redraws both panes from the current config.
    pub fn refresh(&self) {
        let (themes, family) = with_ws(|ws| {
            let config = ws.config();
            let themes = [Appearance::Dark, Appearance::Light]
                .map(|appearance| config.appearance_theme(appearance, None).0);
            (themes, config.font.family.clone())
        });
        let in_use = if adw::StyleManager::default().is_dark() {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let mut css = String::new();
        for ((pane, theme), appearance) in self
            .panes
            .iter()
            .zip(&themes)
            .zip([Appearance::Dark, Appearance::Light])
        {
            let title = match appearance {
                Appearance::Dark => "Dark Scheme",
                Appearance::Light => "Light Scheme",
            };
            let caption = if appearance == in_use {
                format!("{title} · In Use")
            } else {
                title.to_owned()
            };
            css.push_str(&pane.show(Some(&caption), theme, family.as_deref()));
        }
        self.css.load(&css);
    }
}

impl Drop for SchemePreview {
    fn drop(&mut self) {
        if let Some(handler) = self.style_handler.take() {
            adw::StyleManager::default().disconnect(handler);
        }
    }
}

/// The configured terminal font family at a size that fits the dialog.
fn font_attributes(family: Option<&str>) -> pango::AttrList {
    let mut font = pango::FontDescription::new();
    font.set_family(family.unwrap_or("monospace"));
    font.set_size(10 * pango::SCALE);
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(&font));
    attrs
}

/// The sample session and the 16 ANSI colours as Pango markup, resolved the way the
/// renderer resolves them (bold brightening, inverted selection, cursor colours, the
/// minimum contrast of text). The swatches are colours, not text: they stay as they are.
fn sample_markup(theme: &Theme) -> String {
    let (fg, bg) = (theme.foreground, theme.background);
    let on_bg = |color| theme.ensure_contrast(color, bg);
    let mut out = format!("<span foreground=\"{}\">", fg.to_hex());
    for line in SAMPLE {
        for &(ink, text) in *line {
            let text = glib::markup_escape_text(text);
            let ((fg, bg), bold) = match ink {
                Fg => ((on_bg(fg), None), false),
                BoldFg => ((on_bg(fg), None), true),
                Ansi(i) => ((on_bg(theme.palette[usize::from(i)]), None), false),
                Bold(i) => (
                    (
                        on_bg(theme.palette[usize::from(theme.text_index(i, true))]),
                        None,
                    ),
                    true,
                ),
                Selected => {
                    let (fg, bg) = theme.selected(fg, bg);
                    ((theme.ensure_contrast(fg, bg), Some(bg)), false)
                }
                // As in the frame builder: an unset cursor colour is that of the text
                // under it (after the contrast rule); the text under the cursor has no rule.
                Cursor => {
                    let (cursor, text) = theme.cursor_colors(on_bg(fg), bg);
                    ((text, Some(cursor)), false)
                }
            };
            let _ = write!(out, "<span foreground=\"{}\"", fg.to_hex());
            if let Some(bg) = bg {
                let _ = write!(out, " background=\"{}\"", bg.to_hex());
            }
            if bold {
                out.push_str(" weight=\"bold\"");
            }
            let _ = write!(out, ">{text}</span>");
        }
        out.push('\n');
    }
    for row in [0..8, 8..16] {
        out.push('\n');
        for index in row {
            let _ = write!(
                out,
                "<span foreground=\"{}\">██</span> ",
                theme.palette[index].to_hex()
            );
        }
    }
    out.push_str("</span>");
    out
}

/// A grid of colour squares, `columns` wide, each outlined in the text colour (a square in
/// the background colour stays visible).
pub fn swatches(colors: Vec<Rgb>, columns: usize, size: i32) -> gtk::DrawingArea {
    const GAP: i32 = 3;
    let rows = colors.len().div_ceil(columns) as i32;
    let span = |n: i32| n * size + (n - 1).max(0) * GAP;
    let area = gtk::DrawingArea::builder()
        .content_width(span(columns as i32))
        .content_height(span(rows))
        .valign(gtk::Align::Center)
        .build();
    area.set_draw_func(move |area, cr, _, _| {
        let outline = area.color();
        for (i, c) in colors.iter().enumerate() {
            let x = f64::from((i % columns) as i32 * (size + GAP));
            let y = f64::from((i / columns) as i32 * (size + GAP));
            let side = f64::from(size);
            cr.rectangle(x + 0.5, y + 0.5, side - 1.0, side - 1.0);
            cr.set_source_rgb(
                f64::from(c.r) / 255.0,
                f64::from(c.g) / 255.0,
                f64::from(c.b) / 255.0,
            );
            let _ = cr.fill_preserve();
            cr.set_source_rgba(
                f64::from(outline.red()),
                f64::from(outline.green()),
                f64::from(outline.blue()),
                0.25,
            );
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
    });
    area
}

/// A list factory for a scheme picker: each scheme's background with its eight normal
/// colours, then its title (the model's string). `themes` follows the model's order; an
/// entry past its end (a missing scheme) has no swatches.
pub fn swatch_factory(themes: Vec<Theme>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&gtk::Label::new(None));
        row.append(&gtk::Label::builder().xalign(0.0).build());
        item.set_child(Some(&row));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let row = item.child().and_downcast::<gtk::Box>().expect("the row");
        let swatches = row
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("swatches");
        let mut markup = String::new();
        if let Some(theme) = themes.get(item.position() as usize) {
            markup = format!(
                "<span font_family=\"monospace\" background=\"{}\"> ",
                theme.background.to_hex()
            );
            for &color in &theme.palette[..8] {
                let _ = write!(markup, "<span foreground=\"{}\">■</span>", color.to_hex());
            }
            markup.push_str(" </span>");
        }
        swatches.set_markup(&markup);
        let title = item.item().and_downcast::<gtk::StringObject>();
        let label = row
            .last_child()
            .and_downcast::<gtk::Label>()
            .expect("title");
        label.set_label(&title.map(|t| t.string()).unwrap_or_default());
    });
    factory
}
