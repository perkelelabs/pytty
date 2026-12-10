//! Command palette (`command_palette`, Ctrl+Shift+P): the core's `palette_items(query)`
//! (actions, open tabs, profiles, colour schemes; fuzzy-ranked) in a `GtkListView`, re-queried
//! on every keystroke, with matched characters in bold and shortcuts as keycaps in the core's
//! order. Enter or a click runs the item with `run_palette_item`. A disabled action is dimmed
//! (its subtitle tells why); the selection can move to it, but Enter or a click does nothing.
//!
//! The activity list (`show_activity`) is the same popup with the core's
//! `activity_items(query)`: the panes that need the user. Enter goes to the pane. While it
//! shows, `refresh_activity` reads the rows again when the core's `activity_revision` changes.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::palette::PaletteItem;

use super::app::{KukkaApplication, with_ws};
use super::menus::NOT_ON_LINUX;
use super::window::KukkaWindow;

/// What the popup lists.
#[derive(Clone, Copy)]
enum Source {
    Commands,
    Activity,
}

impl Source {
    fn items(self, query: &str) -> Vec<PaletteItem> {
        let mut items = with_ws(|ws| match self {
            Self::Commands => ws.palette_items(query),
            Self::Activity => ws.activity_items(query),
        });
        // So that each action of the palette is also in the menu bar.
        items.retain(|item| {
            !item
                .id
                .strip_prefix("action:")
                .is_some_and(|id| NOT_ON_LINUX.contains(&id))
        });
        items
    }
}

/// An open activity list, for `refresh_activity`.
struct OpenActivity {
    dialog: glib::WeakRef<adw::Dialog>,
    entry: glib::WeakRef<gtk::SearchEntry>,
    store: glib::WeakRef<gio::ListStore>,
    selection: glib::WeakRef<gtk::SingleSelection>,
    list: glib::WeakRef<gtk::ListView>,
    /// The `activity_revision` of the rows that show.
    revision: u64,
}

type ActivityWidgets = (
    gtk::SearchEntry,
    gio::ListStore,
    gtk::SingleSelection,
    gtk::ListView,
);

impl OpenActivity {
    fn widgets(&self) -> Option<ActivityWidgets> {
        Some((
            self.entry.upgrade()?,
            self.store.upgrade()?,
            self.selection.upgrade()?,
            self.list.upgrade()?,
        ))
    }
}

thread_local! {
    /// The open activity lists, one for each window that shows one.
    static ACTIVITY: RefCell<Vec<OpenActivity>> = const { RefCell::new(Vec::new()) };
}

pub fn present(win: &KukkaWindow) {
    open(win, Source::Commands);
}

pub fn present_activity(win: &KukkaWindow) {
    open(win, Source::Activity);
}

/// Reads the rows of each open activity list again when `activity_revision` changed. Call it
/// after `poll_events` and the handling of its events.
pub fn refresh_activity() {
    let revision = with_ws(|ws| ws.activity_revision());
    // Out of the borrow before the rows change: that runs GTK handlers.
    let stale: Vec<ActivityWidgets> = ACTIVITY.with_borrow_mut(|open| {
        let mut stale = Vec::new();
        for list in open.iter_mut().filter(|list| list.revision != revision) {
            list.revision = revision;
            stale.extend(list.widgets());
        }
        stale
    });
    for (entry, store, selection, list) in stale {
        reload(&entry, &store, &selection, &list);
    }
}

/// Reads the rows of an activity list again. Only the rows that changed are replaced: a click
/// on a row that was replaced under a pointer that does not move only selects it
/// (`hovered_row_at`). The selected pane stays selected and in view.
fn reload(
    entry: &gtk::SearchEntry,
    store: &gio::ListStore,
    selection: &gtk::SingleSelection,
    list: &gtk::ListView,
) {
    let rows: Vec<PaletteItem> = (0..store.n_items())
        .filter_map(|i| store.item(i).and_downcast::<glib::BoxedAnyObject>())
        .map(|row| row.borrow::<PaletteItem>().clone())
        .collect();
    let items = Source::Activity.items(&entry.text());
    let Some((start, removed, added)) = changed_rows(&rows, &items) else {
        return;
    };
    let selected = item_at(selection, selection.selected()).map(|(id, _)| id);
    let new_rows: Vec<glib::BoxedAnyObject> = items[added]
        .iter()
        .cloned()
        .map(glib::BoxedAnyObject::new)
        .collect();
    store.splice(start as u32, removed as u32, &new_rows);
    if items.is_empty() {
        return;
    }
    let position = selected
        .and_then(|id| items.iter().position(|item| item.id == id))
        .unwrap_or(0) as u32;
    selection.set_selected(position);
    list.scroll_to(position, gtk::ListScrollFlags::NONE, None);
}

/// What changes from the rows `old` to the rows `new`: from the index `start`, `removed` old
/// rows go and the rows `new[added]` come in their place. The rows before and after stay.
/// None when the rows are equal.
fn changed_rows<T: PartialEq>(
    old: &[T],
    new: &[T],
) -> Option<(usize, usize, std::ops::Range<usize>)> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (removed, added) = (old.len() - start - end, start..new.len() - end);
    (removed > 0 || !added.is_empty()).then_some((start, removed, added))
}

fn open(win: &KukkaWindow, source: Source) {
    let (title, placeholder) = match source {
        Source::Commands => ("Command Palette", "Run a command, open a tab or profile"),
        Source::Activity => ("Activity", "Go to a pane"),
    };
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(placeholder)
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
    let dialog = search_dialog(title, &entry, &scrolled);

    let refill = glib::clone!(
        #[weak]
        store,
        #[weak]
        selection,
        move |query: &str| fill(&store, &selection, source.items(query))
    );
    if let Source::Activity = source {
        let revision = with_ws(|ws| ws.activity_revision());
        ACTIVITY.with_borrow_mut(|open| {
            open.push(OpenActivity {
                dialog: dialog.downgrade(),
                entry: entry.downgrade(),
                store: store.downgrade(),
                selection: selection.downgrade(),
                list: list.downgrade(),
                revision,
            })
        });
        dialog.connect_closed(|dialog| {
            ACTIVITY.with_borrow_mut(|open| {
                open.retain(|list| list.dialog.upgrade().is_some_and(|d| &d != dialog))
            });
        });
    }
    refill("");
    entry.connect_changed(move |entry| refill(&entry.text()));

    let run = glib::clone!(
        #[weak]
        dialog,
        #[weak]
        selection,
        move |position: u32| {
            let Some((id, enabled)) = item_at(&selection, position) else {
                return;
            };
            // A disabled row does nothing; the palette stays open and its row tells why.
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
    // GTK sends a press to the row that was under the pointer when the pointer last moved.
    // When a reload moves the rows under a pointer that does not move, that is another row
    // than the one under the pointer. The list then takes the press, so that the click only
    // selects the row under the pointer: on the release GTK finds that row, and
    // `single_click_activate` selects the row that the pointer comes onto.
    let press = gtk::GestureClick::new();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press.connect_pressed(|press, _, x, y| {
        // A touch has no hover state: GTK finds its row when it starts.
        let touch = press.current_sequence().is_some();
        let hovered = press
            .widget()
            .is_some_and(|list| hovered_row_at(&list, x, y));
        if !touch && !hovered {
            press.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    list.add_controller(press);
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

/// Whether the row of `list` at `x`, `y` is the row that GTK sees under the pointer: GTK gives
/// the target of the pointer and its parents the state `PRELIGHT`.
fn hovered_row_at(list: &gtk::Widget, x: f64, y: f64) -> bool {
    let picked = list.pick(x, y, gtk::PickFlags::DEFAULT);
    let row = std::iter::successors(picked, |widget| widget.parent())
        .find(|widget| widget.parent().as_ref() == Some(list));
    row.is_some_and(|row| row.state_flags().contains(gtk::StateFlags::PRELIGHT))
}

/// The id of the row at `position` and whether it is enabled.
fn item_at(selection: &gtk::SingleSelection, position: u32) -> Option<(String, bool)> {
    let object = selection
        .item(position)
        .and_downcast::<glib::BoxedAnyObject>()?;
    let item = object.borrow::<PaletteItem>();
    Some((item.id.clone(), item.enabled))
}

/// Shows `items` in place of all rows and selects the first row (a new query).
fn fill(store: &gio::ListStore, selection: &gtk::SingleSelection, items: Vec<PaletteItem>) {
    let items: Vec<glib::BoxedAnyObject> =
        items.into_iter().map(glib::BoxedAnyObject::new).collect();
    store.splice(0, store.n_items(), &items);
    selection.set_selected(0);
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
        if let Some(label) = data.shortcut_label.as_deref() {
            append_keycaps(&keys, label);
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

/// The keycaps of a shortcut label in `container`: one chord, or the two chords of a key
/// sequence (`Ctrl+B, F`, `KeySequence::label`) with "then" between them.
pub fn append_keycaps(container: &gtk::Box, label: &str) {
    let chords = match label.split_once(", ") {
        Some((first, second)) => vec![first, second],
        None => vec![label],
    };
    for (i, chord) in chords.into_iter().enumerate() {
        if i > 0 {
            container.append(&gtk::Label::new(Some("then")));
        }
        for key in keycaps(chord) {
            container.append(
                &gtk::Label::builder()
                    .label(key)
                    .css_classes(["keycap"])
                    .build(),
            );
        }
    }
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
pub(super) fn highlight(title: &str, matched: &[u32]) -> String {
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
    super::window::keep_held_key_from_fields(&dialog);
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

    #[test]
    fn equal_rows_do_not_change() {
        assert_eq!(changed_rows(&["a", "b", "c"], &["a", "b", "c"]), None);
        assert_eq!(changed_rows::<&str>(&[], &[]), None);
    }

    #[test]
    fn only_the_rows_between_the_differences_change() {
        // One row changes; the rows before and after it stay.
        assert_eq!(
            changed_rows(&["a", "b", "c"], &["a", "x", "c"]),
            Some((1, 1, 1..2))
        );
        // Build goes from Working to Finished, before Release: two rows change.
        assert_eq!(
            changed_rows(
                &["deploy", "release", "build", "tab"],
                &["deploy", "build done", "release", "tab"]
            ),
            Some((1, 2, 1..3))
        );
        // The empty list gets its first pane.
        assert_eq!(changed_rows(&["none"], &["deploy"]), Some((0, 1, 0..1)));
    }

    #[test]
    fn rows_come_and_go_at_the_ends() {
        assert_eq!(
            changed_rows(&["a", "b"], &["x", "a", "b"]),
            Some((0, 0, 0..1))
        );
        assert_eq!(
            changed_rows(&["a", "b", "c"], &["a", "b"]),
            Some((2, 1, 2..2))
        );
        // The same row twice: one of them goes, and the other stays.
        assert_eq!(changed_rows(&["a", "a"], &["a"]), Some((1, 1, 1..1)));
    }
}
