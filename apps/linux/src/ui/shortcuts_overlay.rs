//! Keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`): a centered
//! `adw::Dialog` sized to 80% of the window, listing active keybindings grouped by menu
//! (`Workspace::shortcuts_overlay`) in 3 to 4 balanced side-by-side columns with vertical
//! scrolling. Escape closes the overlay.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gdk, glib};
use kukka_core::{
    ShortcutOverlayGroup, ShortcutOverlayItem, layout_overlay_columns, overlay_column_count,
};

use super::app::with_ws;
use super::window::KukkaWindow;

/// Share of the window width and height that the overlay tries to fill.
const OVERLAY_FRACTION: f64 = 0.80;

/// Minimum inset from each edge of the window so the overlay reads as centered over it.
const EDGE_MARGIN_PX: i32 = 32;

/// Pixels scrolled per Up/Down or j/k press.
const SCROLL_STEP_PX: f64 = 48.0;

thread_local! {
    /// Currently open shortcuts overlay, so invoking `prefix+?` again toggles it closed
    /// instead of stacking a second dialog.
    static OPEN: RefCell<Option<glib::WeakRef<adw::Dialog>>> = const { RefCell::new(None) };
}

/// Computes the target overlay size (width, height) in logical pixels: 80% of the window,
/// clamped inside the window bounds with a small margin.
fn overlay_size(win_width: i32, win_height: i32) -> (i32, i32) {
    let w = if win_width > 0 {
        let target = (f64::from(win_width) * OVERLAY_FRACTION).round() as i32;
        target
            .min(win_width.saturating_sub(EDGE_MARGIN_PX))
            .max(win_width.min(360))
    } else {
        1080
    };
    let h = if win_height > 0 {
        let target = (f64::from(win_height) * OVERLAY_FRACTION).round() as i32;
        target
            .min(win_height.saturating_sub(EDGE_MARGIN_PX))
            .max(win_height.min(260))
    } else {
        640
    };
    (w, h)
}

pub fn present(win: &KukkaWindow) {
    if let Some(existing) = OPEN.with_borrow(|slot| slot.as_ref().and_then(glib::WeakRef::upgrade))
    {
        existing.close();
        return;
    }

    let (groups, prefix) = with_ws(|ws| (ws.shortcuts_overlay(), ws.prefix_label()));
    let (width, height) = overlay_size(win.width(), win.height());
    let col_count = overlay_column_count(width.max(0) as u32);
    let columns = layout_overlay_columns(&groups, col_count);

    let subtitle = match prefix {
        Some(prefix) => format!("Prefix: {prefix} \u{b7} Esc to close"),
        None => "Prefix: Off \u{b7} Esc to close".to_owned(),
    };
    let title_widget = adw::WindowTitle::new("Shortcuts Overlay", &subtitle);
    let header = adw::HeaderBar::builder()
        .title_widget(&title_widget)
        .show_end_title_buttons(true)
        .build();

    let grid = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .css_classes(["kukka-shortcuts-overlay"])
        .build();

    for group_indices in columns {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(14)
            .valign(gtk::Align::Start)
            .hexpand(true)
            .build();
        for idx in group_indices {
            column.append(&build_group(&groups[idx]));
        }
        grid.append(&column);
    }

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .focusable(true)
        .child(&grid)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scrolled));

    let dialog = adw::Dialog::builder()
        .title("Shortcuts Overlay")
        .content_width(width)
        .content_height(height)
        .child(&toolbar)
        .build();

    super::window::keep_held_key_from_fields(&dialog);

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        scrolled,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dialog.close();
                return glib::Propagation::Stop;
            }
            let adj = scrolled.vadjustment();
            let page = (adj.page_size() * 0.85).max(SCROLL_STEP_PX);
            let max = (adj.upper() - adj.page_size()).max(adj.lower());
            let next = match key {
                gdk::Key::Down | gdk::Key::j => Some((adj.value() + SCROLL_STEP_PX).min(max)),
                gdk::Key::Up | gdk::Key::k => Some((adj.value() - SCROLL_STEP_PX).max(adj.lower())),
                gdk::Key::Page_Down | gdk::Key::space => Some((adj.value() + page).min(max)),
                gdk::Key::Page_Up => Some((adj.value() - page).max(adj.lower())),
                gdk::Key::Home => Some(adj.lower()),
                gdk::Key::End => Some(max),
                _ => None,
            };
            if let Some(value) = next {
                adj.set_value(value);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    dialog.add_controller(keys);

    OPEN.replace(Some(dialog.downgrade()));
    dialog.connect_closed(|dialog| {
        OPEN.with_borrow_mut(|slot| {
            if slot
                .as_ref()
                .and_then(glib::WeakRef::upgrade)
                .is_none_or(|open| &open == dialog)
            {
                *slot = None;
            }
        });
    });

    dialog.present(Some(win));
    scrolled.grab_focus();
}

fn build_group(group: &ShortcutOverlayGroup) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["kukka-shortcuts-group"])
        .build();
    let heading = gtk::Label::builder()
        .label(&group.title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["kukka-shortcuts-heading"])
        .build();
    section.append(&heading);
    for item in &group.items {
        section.append(&build_row(item));
    }
    section
}

fn build_row(item: &ShortcutOverlayItem) -> gtk::Box {
    let mut entries: Vec<(bool, Vec<&str>)> = Vec::new();
    for chord in &item.chords {
        entries.push((false, vec![chord.as_str()]));
    }
    for sequence in &item.sequences {
        let parts = match sequence.split_once(", ") {
            Some((first, second)) => vec![first, second],
            None => vec![sequence.as_str()],
        };
        entries.push((true, parts));
    }

    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .css_classes(["kukka-shortcuts-row"])
        .build();

    let first_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .baseline_position(gtk::BaselinePosition::Top)
        .build();
    let title = gtk::Label::builder()
        .label(&item.title)
        .xalign(0.0)
        .hexpand(true)
        .valign(gtk::Align::BaselineCenter)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build();
    first_row.append(&title);

    let mut iter = entries.into_iter();
    if let Some((is_seq, parts)) = iter.next() {
        let pills = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(3)
            .halign(gtk::Align::End)
            .valign(gtk::Align::BaselineCenter)
            .build();
        append_pills(&pills, &parts, is_seq);
        first_row.append(&pills);
    }
    container.append(&first_row);

    for (is_seq, parts) in iter {
        let extra = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(3)
            .halign(gtk::Align::End)
            .build();
        append_pills(&extra, &parts, is_seq);
        container.append(&extra);
    }
    container
}

fn append_pills(container: &gtk::Box, parts: &[&str], sequence: bool) {
    for part in parts {
        let pill = gtk::Label::builder()
            .label(*part)
            .valign(gtk::Align::BaselineCenter)
            .css_classes(if sequence {
                &["kukka-shortcut-key", "kukka-shortcut-seq"][..]
            } else {
                &["kukka-shortcut-key"][..]
            })
            .build();
        container.append(&pill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_size_targets_80_percent_with_safe_margins() {
        assert_eq!(overlay_size(1920, 1080), (1536, 864));
        assert_eq!(overlay_size(1280, 800), (1024, 640));
        assert_eq!(overlay_size(1000, 700), (800, 560));
        assert_eq!(overlay_size(0, 0), (1080, 640));
    }
}
