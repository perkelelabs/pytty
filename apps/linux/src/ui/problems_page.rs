//! The Problems page of the preferences window: each problem of the config file in the words
//! of the banner, where it is, and the button of its fix (`ConfigProblem`). A problem about
//! an option leads to the row of that option. The page is first in the sidebar, only while
//! the file has problems; the "Show Problems" button of the banner opens it. The list
//! follows each `ConfigReloaded`, also after an edit of the file outside pytty. In a narrow
//! window the fix buttons show an icon in place of their label, as the reset buttons of the
//! option rows do.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use pytty_core::config::{ConfigProblem, ProblemFix};

use super::app::PyTTYApplication;
use super::preferences::Prefs;

/// The stack name of the page.
pub const PAGE: &str = "problems";

pub struct ProblemsPage {
    /// The list, or "No Problems" when the last one went while the page shows.
    pub page: gtk::Stack,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<adw::ActionRow>>,
    shown: RefCell<Option<Vec<ConfigProblem>>>,
    /// The rows have icon buttons (a narrow window).
    compact: Cell<bool>,
    prefs: Weak<Prefs>,
}

impl ProblemsPage {
    pub fn new(prefs: Weak<Prefs>) -> Self {
        let group = adw::PreferencesGroup::builder()
            .title("Problems in the Configuration File")
            .description(
                "pytty cannot use these lines of the configuration file and ignores them. Remove a line or reset its setting with the button of the line, or open the file and correct the line.",
            )
            .build();
        let open = adw::ButtonRow::builder()
            .title("Open Configuration")
            .start_icon_name("document-edit-symbolic")
            .build();
        open.connect_activated(|_| {
            if let Some(app) = PyTTYApplication::get() {
                app.perform("open_config", None);
            }
        });
        let file = adw::PreferencesGroup::new();
        file.add(&open);
        let list = adw::PreferencesPage::new();
        list.add(&group);
        list.add(&file);
        let none = adw::StatusPage::builder()
            .icon_name("object-select-symbolic")
            .title("No Problems")
            .description("pytty can use all of the configuration file.")
            .build();
        let page = gtk::Stack::new();
        page.add_named(&list, Some("list"));
        page.add_named(&none, Some("none"));
        Self {
            page,
            group,
            rows: RefCell::default(),
            shown: RefCell::default(),
            compact: Cell::new(false),
            prefs,
        }
    }

    /// Adds the page to `stack`, first in the sidebar. A page without problems leaves the
    /// sidebar when another page shows.
    pub fn attach(&self, stack: &adw::ViewStack) {
        stack.add_titled_with_icon(
            &self.page,
            Some(PAGE),
            "Problems",
            "dialog-warning-symbolic",
        );
        let list = self.page.clone();
        stack.connect_visible_child_notify(move |stack| {
            let empty = list.visible_child_name().as_deref() == Some("none");
            if empty && stack.visible_child_name().as_deref() != Some(PAGE) {
                stack.page(&list).set_visible(false);
            }
        });
    }

    /// Shows `problems`, with icon buttons when `compact`; the rows are built again only
    /// after a change.
    pub fn update(
        &self,
        stack: &adw::ViewStack,
        prefs: &Prefs,
        problems: Vec<ConfigProblem>,
        compact: bool,
    ) {
        let page = stack.page(&self.page);
        let showing = stack.visible_child_name().as_deref() == Some(PAGE);
        page.set_visible(!problems.is_empty() || showing);
        page.set_badge_number(problems.len() as u32);
        page.set_needs_attention(!problems.is_empty());
        self.page
            .set_visible_child_name(if problems.is_empty() { "none" } else { "list" });
        if self.shown.borrow().as_ref() == Some(&problems) && self.compact.get() == compact {
            return;
        }
        self.compact.set(compact);
        for row in self.rows.take() {
            self.group.remove(&row);
        }
        let rows: Vec<adw::ActionRow> = problems
            .iter()
            .map(|problem| self.row(prefs, problem))
            .collect();
        for row in &rows {
            self.group.add(row);
        }
        self.rows.replace(rows);
        self.shown.replace(Some(problems));
    }

    fn row(&self, prefs: &Prefs, problem: &ConfigProblem) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(problem.title())
            .subtitle(problem.subtitle().unwrap_or_default())
            .use_markup(false)
            .build();
        let warning = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .css_classes(["warning"])
            .build();
        warning.update_property(&[gtk::accessible::Property::Label("Problem")]);
        row.add_prefix(&warning);
        if let Some(fix) = &problem.fix {
            let button = gtk::Button::builder()
                .tooltip_text(&fix.description)
                .valign(gtk::Align::Center)
                .build();
            if self.compact.get() {
                button.set_icon_name(if fix.resets() {
                    "edit-undo-symbolic"
                } else {
                    "user-trash-symbolic"
                });
                button.add_css_class("flat");
                button.set_tooltip_text(Some(&format!("{}: {}", fix.label, fix.description)));
            } else {
                button.set_label(fix.label);
            }
            button.update_property(&[
                gtk::accessible::Property::Label(fix.label),
                gtk::accessible::Property::Description(&fix.description),
            ]);
            let fix = fix.clone();
            let weak = self.prefs.clone();
            button.connect_clicked(move |button| {
                let weak = weak.clone();
                apply_fix(&fix, button, move |fix| {
                    if let Some(prefs) = weak.upgrade() {
                        prefs.edit_config(|ws| ws.fix_config_problem(fix));
                    }
                });
            });
            row.add_suffix(&button);
        }
        if let Some(key) = problem.option.clone().filter(|key| prefs.has_row(key)) {
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);
            row.set_tooltip_text(Some("Show the setting"));
            let weak = self.prefs.clone();
            row.connect_activated(move |_| {
                if let Some(prefs) = weak.upgrade() {
                    prefs.reveal_option(&key);
                }
            });
        }
        row
    }

    /// The titles of the rows (for scripted checks).
    pub fn titles(&self) -> Vec<String> {
        self.rows
            .borrow()
            .iter()
            .map(|row| row.title().to_string())
            .collect()
    }
}

/// Applies `fix` with `apply` for a button in `parent`. When the fix removes settings
/// without a fault (a section, an item of a list), a dialog asks first with the words of the
/// core.
pub fn apply_fix(
    fix: &ProblemFix,
    parent: &impl IsA<gtk::Widget>,
    apply: impl Fn(&ProblemFix) + 'static,
) {
    let Some(confirm) = &fix.confirm else {
        apply(fix);
        return;
    };
    let dialog = adw::AlertDialog::builder()
        .heading(&confirm.heading)
        .body(&confirm.body)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("remove", confirm.accept)]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    let fix = fix.clone();
    let apply = Rc::new(apply);
    dialog.connect_response(None, move |_, response| {
        if response == "remove" {
            // After the dialog has closed: the fix rebuilds the rows of the problem list.
            let (fix, apply) = (fix.clone(), apply.clone());
            glib::idle_add_local_once(move || apply(&fix));
        }
    });
    dialog.present(Some(parent));
}
