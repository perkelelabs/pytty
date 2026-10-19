//! Command palette (`command_palette` action): every enabled core action for the focused
//! pane, filtered by title or id as you type; Enter or a click runs it with `perform_id`.

use adw::prelude::*;
use gtk::glib;
use kukka_core::Platform;

use super::app::{KukkaApplication, with_ws};
use super::window::KukkaWindow;

pub fn present(win: &KukkaWindow) {
    let Some(pane) = win.focused_pane() else { return };
    let actions = with_ws(|ws| ws.actions(pane));
    let entry = gtk::SearchEntry::builder().placeholder_text("Run a command").hexpand(true).build();
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::Single).build();
    for info in actions.iter().filter(|a| a.enabled) {
        let row = adw::ActionRow::builder().title(&info.title).activatable(true).name(&info.id).build();
        if let Some(chord) = info.shortcuts.first() {
            let label = adw::ShortcutLabel::new(&super::keys::accel(chord).unwrap_or_default());
            label.set_valign(gtk::Align::Center);
            row.add_suffix(&label);
            row.set_tooltip_text(Some(&chord.label(Platform::Linux)));
        }
        list.append(&row);
    }
    let dialog = search_dialog("Command Palette", &entry, &list);

    let filter_entry = entry.clone();
    list.set_filter_func(move |row| {
        let needle = filter_entry.text().to_lowercase();
        let Some(row) = row.downcast_ref::<adw::ActionRow>() else { return false };
        needle.is_empty() || row.title().to_lowercase().contains(&needle) || row.widget_name().contains(&needle)
    });
    // Filter on every keystroke: the list is short, no search delay needed.
    entry.connect_changed(glib::clone!(
        #[weak]
        list,
        move |_| {
            list.invalidate_filter();
            list.select_row(first_visible(&list).as_ref());
        }
    ));
    let run = glib::clone!(
        #[weak]
        dialog,
        move |row: &gtk::ListBoxRow| {
            let id = row.widget_name();
            dialog.close();
            if let Some(app) = KukkaApplication::get() {
                app.perform(&id, Some(pane));
            }
        }
    );
    list.connect_row_activated(glib::clone!(
        #[strong]
        run,
        move |_, row| run(row)
    ));
    entry.connect_activate(glib::clone!(
        #[weak]
        list,
        move |_| {
            if let Some(row) = list.selected_row().or_else(|| first_visible(&list)) {
                run(&row);
            }
        }
    ));
    list.select_row(first_visible(&list).as_ref());
    dialog.present(Some(win));
    entry.grab_focus();
}

fn first_visible(list: &gtk::ListBox) -> Option<gtk::ListBoxRow> {
    let mut child = list.first_child();
    while let Some(widget) = child {
        if let Some(row) = widget.downcast_ref::<gtk::ListBoxRow>()
            && row.is_child_visible()
        {
            return Some(row.clone());
        }
        child = widget.next_sibling();
    }
    None
}

/// A dialog with a search field in the header and a scrolling list below (palette and
/// Find in All Panes share it).
pub fn search_dialog(title: &str, entry: &gtk::SearchEntry, content: &impl IsA<gtk::Widget>) -> adw::Dialog {
    let header = adw::HeaderBar::builder().title_widget(entry).show_end_title_buttons(false).build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(420)
        .child(&adw::Clamp::builder().maximum_size(560).margin_top(6).margin_bottom(12).margin_start(12).margin_end(12).child(content).build())
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scrolled));
    let dialog = adw::Dialog::builder().title(title).content_width(560).child(&toolbar).build();
    entry.set_key_capture_widget(Some(&dialog));
    dialog
}
