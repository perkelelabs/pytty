//! Command palette (`command_palette`, Ctrl+Shift+P): the core's `palette_items(query)`
//! (actions, open tabs, profiles, colour schemes; fuzzy-ranked) in a `GtkListView`, re-queried
//! on every keystroke, with matched characters in bold and shortcuts as keycaps in the core's
//! order. Enter or a click runs the item with `run_palette_item`. A disabled action is dimmed
//! (its subtitle tells why); the selection can move to it, but Enter or a click does nothing.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::palette::PaletteItem;

use super::app::{KukkaApplication, with_ws};
use super::window::KukkaWindow;

pub fn present(win: &KukkaWindow) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Run a command, open a tab or profile")
        .hexpand(true)
        .build();
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::SingleSelection::builder()
        .model(&store)
        .autoselect(true)
        .build();
    let list = gtk::ListView::builder()
        .model(&selection)
        .factory(&row_factory())
        .single_click_activate(true)
        .css_classes(["navigation-sidebar"])
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    let dialog = search_dialog("Command Palette", &entry, &scrolled);

    let refill = glib::clone!(
        #[weak]
        store,
        #[weak]
        selection,
        move |query: &str| {
            let items: Vec<glib::BoxedAnyObject> = with_ws(|ws| ws.palette_items(query))
                .into_iter()
                .map(glib::BoxedAnyObject::new)
                .collect();
            store.splice(0, store.n_items(), &items);
            selection.set_selected(0);
        }
    );
    refill("");
    entry.connect_changed(move |entry| refill(&entry.text()));

    let run = glib::clone!(
        #[weak]
        dialog,
        #[weak]
        selection,
        move |position: u32| {
            let Some((id, enabled)) = selection
                .item(position)
                .and_downcast::<glib::BoxedAnyObject>()
                .map(|o| {
                    let item = o.borrow::<PaletteItem>();
                    (item.id.clone(), item.enabled)
                })
            else {
                return;
            };
            // A disabled action does nothing; the palette stays open and its row tells why.
            if !enabled {
                return;
            }
            dialog.close();
            if let Err(err) = with_ws(|ws| ws.run_palette_item(&id)) {
                glib::g_warning!("kukka", "palette {id}: {err}");
            }
            if let Some(app) = KukkaApplication::get() {
                app.pump();
            }
        }
    );
    list.connect_activate(glib::clone!(
        #[strong]
        run,
        move |_, position| run(position)
    ));
    entry.connect_activate(glib::clone!(
        #[weak]
        selection,
        move |_| run(selection.selected())
    ));
    // Up/Down move the selection while typing.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        selection,
        #[weak]
        list,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            let step: i64 = match key {
                gdk::Key::Down => 1,
                gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            let n = i64::from(selection.n_items());
            if n > 0 {
                let next = (i64::from(selection.selected()) + step).clamp(0, n - 1) as u32;
                selection.set_selected(next);
                list.scroll_to(next, gtk::ListScrollFlags::NONE, None);
            }
            glib::Propagation::Stop
        }
    ));
    entry.add_controller(keys);
    dialog.present(Some(win));
    entry.grab_focus();
}

/// Rows: bold-matched title over a dim subtitle, shortcut keycaps at the end.
fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let title = gtk::Label::builder()
            .xalign(0.0)
            .use_markup(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let subtitle = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text.append(&title);
        text.append(&subtitle);
        let keys = gtk::Box::builder()
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["kukka-keys"])
            .build();
        let row = gtk::Box::builder()
            .spacing(12)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        row.append(&text);
        row.append(&keys);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(data), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        let data = data.borrow::<PaletteItem>();
        let text = row.first_child().expect("text box");
        let title = text
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("title");
        let subtitle = title
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("subtitle");
        title.set_markup(&highlight(&data.title, &data.matched));
        subtitle.set_label(&data.subtitle);
        subtitle.set_visible(!data.subtitle.is_empty());
        let keys = text
            .next_sibling()
            .and_downcast::<gtk::Box>()
            .expect("keys");
        while let Some(child) = keys.first_child() {
            keys.remove(&child);
        }
        for key in data
            .shortcut_label
            .as_deref()
            .map(keycaps)
            .unwrap_or_default()
        {
            keys.append(
                &gtk::Label::builder()
                    .label(key)
                    .css_classes(["keycap"])
                    .build(),
            );
        }
        // Dimmed, not insensitive: the keyboard selection still reaches the row.
        for widget in [title.upcast_ref::<gtk::Widget>(), keys.upcast_ref()] {
            if data.enabled {
                widget.remove_css_class("dim-label");
            } else {
                widget.add_css_class("dim-label");
            }
        }
    });
    factory
}

/// `Ctrl+Shift+T` as keycaps in the core's order; a `+` key stays a key.
pub fn keycaps(label: &str) -> Vec<&str> {
    let mut keys: Vec<&str> = label.split('+').filter(|k| !k.is_empty()).collect();
    if label.ends_with("++") || label == "+" {
        keys.push("+");
    }
    keys
}

/// Pango markup of `title` with the characters at `matched` in bold.
fn highlight(title: &str, matched: &[u32]) -> String {
    let mut out = String::new();
    for (i, c) in title.chars().enumerate() {
        let escaped = glib::markup_escape_text(&c.to_string());
        if matched.binary_search(&(i as u32)).is_ok() {
            out.push_str(&format!("<b>{escaped}</b>"));
        } else {
            out.push_str(&escaped);
        }
    }
    out
}

/// A dialog with a search field in the header above `content` (palette and Find in All
/// Panes share it).
pub fn search_dialog(
    title: &str,
    entry: &gtk::SearchEntry,
    content: &impl IsA<gtk::Widget>,
) -> adw::Dialog {
    let header = adw::HeaderBar::builder()
        .title_widget(entry)
        .show_end_title_buttons(false)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(content));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(560)
        .content_height(460)
        .child(&toolbar)
        .build();
    entry.set_key_capture_widget(Some(&dialog));
    // The entry binds Escape to `stop-search`, so the dialog does not get it.
    entry.connect_stop_search(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycap_split() {
        assert_eq!(keycaps("Ctrl+Shift+T"), vec!["Ctrl", "Shift", "T"]);
        assert_eq!(keycaps("Ctrl++"), vec!["Ctrl", "+"]);
        assert_eq!(keycaps("F11"), vec!["F11"]);
    }

    #[test]
    fn bold_matches() {
        assert_eq!(
            highlight("Split <Right>", &[0, 6]),
            "<b>S</b>plit <b>&lt;</b>Right&gt;"
        );
    }
}
