//! Find in All Panes (`find_globally`): one field searching every pane of every window
//! (`Workspace::search_all`), a row per pane with its match count and the newest match in
//! context; activating a row reveals that match (`reveal_match`). Results refresh on
//! `SearchUpdated` while panes search their history in the background.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;
use kukka_core::workspace::PaneMatches;
use kukka_core::{PaneId, SearchCase, SearchQuery};

use super::app::{KukkaApplication, with_ws};
use super::window::KukkaWindow;

thread_local! {
    /// The open dialog's list and status label, refreshed by `refresh`.
    static OPEN: RefCell<Option<(glib::WeakRef<gtk::ListBox>, glib::WeakRef<gtk::Label>)>> = const { RefCell::new(None) };
}

pub fn present(win: &KukkaWindow) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Find in all panes")
        .hexpand(true)
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let status = gtk::Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    content.append(&status);
    content.append(&list);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(
            &adw::Clamp::builder()
                .maximum_size(560)
                .margin_top(6)
                .margin_bottom(12)
                .margin_start(12)
                .margin_end(12)
                .child(&content)
                .build(),
        )
        .build();
    let dialog = super::palette::search_dialog("Find in All Panes", &entry, &scrolled);
    OPEN.with(|open| open.replace(Some((list.downgrade(), status.downgrade()))));

    entry.connect_search_changed(|entry| {
        let query = SearchQuery {
            pattern: entry.text().into(),
            regex: false,
            case: SearchCase::Smart,
        };
        match with_ws(|ws| ws.search_all(&query)) {
            Ok(results) => show(&results, &query.pattern),
            Err(err) => set_status(&err.to_string()),
        }
    });
    list.connect_row_activated(|_, row| {
        let pane = PaneId::from_raw(row.widget_name().parse().unwrap_or_default());
        if let Err(err) = with_ws(|ws| ws.reveal_match(pane, 0)) {
            glib::g_warning!("kukka", "reveal match: {err}");
        }
        if let Some(app) = KukkaApplication::get() {
            app.pump();
        }
    });
    dialog.connect_closed(|_| {
        OPEN.with(|open| open.replace(None));
        let _ = with_ws(|ws| ws.search_all(&SearchQuery::default()));
    });
    dialog.present(Some(win));
    entry.grab_focus();
}

/// Re-reads `search_results()` into the open dialog (panes finished more history).
pub fn refresh() {
    if OPEN.with(|open| open.borrow().is_some()) {
        let results = with_ws(|ws| ws.search_results());
        show(&results, "");
    }
}

fn set_status(text: &str) {
    OPEN.with(|open| {
        if let Some(label) = open
            .borrow()
            .as_ref()
            .and_then(|(_, label)| label.upgrade())
        {
            label.set_label(text);
        }
    });
}

fn show(results: &[PaneMatches], pattern: &str) {
    let Some(list) = OPEN.with(|open| open.borrow().as_ref().and_then(|(list, _)| list.upgrade()))
    else {
        return;
    };
    list.remove_all();
    let with_matches: Vec<&PaneMatches> = results.iter().filter(|r| r.match_count > 0).collect();
    let total: usize = with_matches.iter().map(|r| r.match_count).sum();
    let searching = results.iter().any(|r| !r.complete);
    set_status(&match (total, searching) {
        (0, _) if pattern.is_empty() && results.is_empty() => String::new(),
        (0, true) => "Searching\u{2026}".to_owned(),
        (0, false) => "No matches".to_owned(),
        (n, _) => format!(
            "{n} matches in {} panes{}",
            with_matches.len(),
            if searching { ", searching\u{2026}" } else { "" }
        ),
    });
    for result in with_matches {
        let title = with_ws(|ws| ws.pane_title(result.pane));
        let subtitle = result
            .first_match_preview
            .as_ref()
            .map_or_else(String::new, |p| {
                let (before, rest) = p.text.split_at(p.range.start.min(p.text.len()));
                let (hit, after) = rest.split_at((p.range.end - p.range.start).min(rest.len()));
                format!(
                    "{}<b>{}</b>{}",
                    glib::markup_escape_text(before),
                    glib::markup_escape_text(hit),
                    glib::markup_escape_text(after)
                )
            });
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title))
            .subtitle(subtitle)
            .activatable(true)
            .name(result.pane.get().to_string())
            .build();
        row.add_suffix(
            &gtk::Label::builder()
                .label(result.match_count.to_string())
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
        list.append(&row);
    }
}
