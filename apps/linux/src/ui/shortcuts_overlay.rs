//! Keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`): a centered
//! `adw::Dialog` sized to 80% of the window, listing active keybindings grouped by menu
//! (`Workspace::shortcuts_overlay`) in 3 to 4 balanced side-by-side columns with vertical
//! scrolling and live search (`/` focuses the search field, Escape closes the overlay).

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gdk, glib};
use kukka_core::{
    ShortcutOverlayGroup, ShortcutOverlayItem, filter_shortcuts_overlay, layout_overlay_columns,
    overlay_column_count,
};

use super::app::with_ws;
use super::window::KukkaWindow;

/// Share of the window width and height that the overlay tries to fill.
const OVERLAY_FRACTION: f64 = 0.80;

/// Minimum inset from each edge of the window so the overlay reads as centered over it.
const EDGE_MARGIN_PX: i32 = 32;

/// Side margin and gap shared by the header grid and the columns grid so the search field
/// aligns with the left edge of the third column.
const SIDE_MARGIN_PX: i32 = 16;
const COL_SPACING_PX: i32 = 18;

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

/// Returns whether focus is currently inside `widget` (or one of its internal children).
fn focus_in_widget(dialog: &adw::Dialog, widget: &impl IsA<gtk::Widget>) -> bool {
    dialog
        .root()
        .and_then(|root| root.focus())
        .is_some_and(|focused| focused == *widget.as_ref() || focused.is_ancestor(widget))
}

pub fn present(win: &KukkaWindow) {
    if let Some(existing) = OPEN.with_borrow(|slot| slot.as_ref().and_then(glib::WeakRef::upgrade))
    {
        existing.close();
        return;
    }

    let (all_groups, prefix) = with_ws(|ws| (ws.shortcuts_overlay(), ws.prefix_label()));
    let (width, height) = overlay_size(win.width(), win.height());
    let col_count = overlay_column_count(width.max(0) as u32);

    let subtitle_text = match prefix.as_deref() {
        Some(prefix) => format!("Prefix: {prefix} \u{b7} / to search \u{b7} Esc to close"),
        None => "Prefix: Off \u{b7} / to search \u{b7} Esc to close".to_owned(),
    };

    let title_label = gtk::Label::builder()
        .label("Shortcuts Overlay")
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-4"])
        .build();
    let subtitle_label = gtk::Label::builder()
        .label(&subtitle_text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();
    let title_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    title_box.append(&title_label);
    title_box.append(&subtitle_label);

    let prefix_check = gtk::CheckButton::builder()
        .label("Prefix only")
        .valign(gtk::Align::Center)
        .halign(gtk::Align::End)
        .sensitive(prefix.is_some())
        .tooltip_text(if prefix.is_some() {
            "Show only commands bound behind the prefix key"
        } else {
            "Prefix key is off"
        })
        .css_classes(["kukka-shortcuts-check"])
        .build();

    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Search (/)")
        .width_chars(10)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .css_classes(["kukka-shortcuts-search"])
        .build();
    let close_button = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Close (Esc)")
        .valign(gtk::Align::Center)
        .css_classes(["circular", "flat", "kukka-shortcuts-close"])
        .build();

    let header_grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(COL_SPACING_PX)
        .row_spacing(6)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(SIDE_MARGIN_PX)
        .margin_end(SIDE_MARGIN_PX)
        .build();

    if col_count >= 2 {
        // Align the search field's left edge with the left edge of the third column
        // (index 2 when there are 3 or 4 columns, index 1 when narrow with 2 columns).
        // The Prefix only checkbox sits right-aligned inside the columns left of search so
        // the search box stays locked to column 3.
        let search_col = 2.min(col_count - 1);
        let search_span = col_count - search_col;
        let left_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        left_row.append(&title_box);
        left_row.append(&prefix_check);
        let search_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        search_row.append(&search_entry);
        search_row.append(&close_button);
        header_grid.attach(&left_row, 0, 0, search_col as i32, 1);
        header_grid.attach(&search_row, search_col as i32, 0, search_span as i32, 1);
    } else {
        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .build();
        top.append(&title_box);
        top.append(&close_button);
        let controls = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .build();
        controls.append(&prefix_check);
        controls.append(&search_entry);
        header_grid.attach(&top, 0, 0, 1, 1);
        header_grid.attach(&controls, 0, 1, 1, 1);
    }

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["kukka-shortcuts-header"])
        .build();
    header.append(&header_grid);
    header.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let grid = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .spacing(COL_SPACING_PX)
        .margin_top(12)
        .margin_bottom(16)
        .margin_start(SIDE_MARGIN_PX)
        .margin_end(SIDE_MARGIN_PX)
        .css_classes(["kukka-shortcuts-overlay"])
        .build();

    let empty = gtk::Label::builder()
        .label("No matching shortcuts")
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .vexpand(true)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    let stack = gtk::Stack::new();
    stack.add_named(&grid, Some("grid"));
    stack.add_named(&empty, Some("empty"));

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .focusable(true)
        .child(&stack)
        .build();

    populate_columns(&grid, &stack, &all_groups, col_count);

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

    close_button.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));

    search_entry.connect_stop_search(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));

    let refill = glib::clone!(
        #[weak]
        grid,
        #[weak]
        stack,
        #[weak]
        scrolled,
        #[weak]
        search_entry,
        #[weak]
        prefix_check,
        move || {
            let prefix_filter = prefix_check
                .is_active()
                .then(|| prefix.as_deref().unwrap_or(""));
            let filtered =
                filter_shortcuts_overlay(&all_groups, &search_entry.text(), prefix_filter);
            populate_columns(&grid, &stack, &filtered, col_count);
            scrolled.vadjustment().set_value(0.0);
        }
    );

    search_entry.connect_changed(glib::clone!(
        #[strong]
        refill,
        move |_| refill()
    ));

    prefix_check.connect_toggled(glib::clone!(
        #[strong]
        refill,
        move |_| refill()
    ));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        scrolled,
        #[weak]
        search_entry,
        #[weak]
        prefix_check,
        #[weak]
        close_button,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dialog.close();
                return glib::Propagation::Stop;
            }
            let in_search = focus_in_widget(&dialog, &search_entry);
            let in_control = in_search
                || focus_in_widget(&dialog, &prefix_check)
                || focus_in_widget(&dialog, &close_button);
            if !in_search && key == gdk::Key::slash {
                search_entry.grab_focus();
                return glib::Propagation::Stop;
            }
            let adj = scrolled.vadjustment();
            let page = (adj.page_size() * 0.85).max(SCROLL_STEP_PX);
            let max = (adj.upper() - adj.page_size()).max(adj.lower());
            let next = match key {
                gdk::Key::Down => Some((adj.value() + SCROLL_STEP_PX).min(max)),
                gdk::Key::Up => Some((adj.value() - SCROLL_STEP_PX).max(adj.lower())),
                gdk::Key::Page_Down => Some((adj.value() + page).min(max)),
                gdk::Key::Page_Up => Some((adj.value() - page).max(adj.lower())),
                gdk::Key::j if !in_search => Some((adj.value() + SCROLL_STEP_PX).min(max)),
                gdk::Key::k if !in_search => Some((adj.value() - SCROLL_STEP_PX).max(adj.lower())),
                gdk::Key::space if !in_control => Some((adj.value() + page).min(max)),
                gdk::Key::Home if !in_search => Some(adj.lower()),
                gdk::Key::End if !in_search => Some(max),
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

/// Rebuilds the `col_count` homogeneous columns inside `grid` from `groups` so column
/// geometry stays fixed (keeping the search field aligned with column 3) while filtering.
fn populate_columns(
    grid: &gtk::Box,
    stack: &gtk::Stack,
    groups: &[ShortcutOverlayGroup],
    col_count: usize,
) {
    while let Some(child) = grid.first_child() {
        grid.remove(&child);
    }
    if groups.is_empty() {
        stack.set_visible_child_name("empty");
        return;
    }
    stack.set_visible_child_name("grid");
    let columns = layout_overlay_columns(groups, col_count);
    for col_idx in 0..col_count {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(14)
            .valign(gtk::Align::Start)
            .hexpand(true)
            .build();
        if let Some(group_indices) = columns.get(col_idx) {
            for &idx in group_indices {
                column.append(&build_group(&groups[idx]));
            }
        }
        grid.append(&column);
    }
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
