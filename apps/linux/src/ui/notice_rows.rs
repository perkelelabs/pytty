//! The rows below the config problem banner of each terminal window, the hotkey window too:
//! the notice of a newer installed build ("Relaunch to Update", `UpdateNotice` of the core)
//! and the reminder to log out after a relaunch updated the GNOME Shell extension.
//!
//! Each row has a fixed height: one line, or two for the notice that recommends the
//! extension. Its text is cut with "..." and its tooltip has all of it. A row shows and goes
//! in one step, with no slide, so that each program in a pane gets one size change for each
//! (docs/linux.md "Relaunch to Update"). A narrow window cuts the row at its right edge
//! instead of growing.

use adw::prelude::*;
use gtk::glib;
use pytty_core::update::UpdateNotice;

/// The text of the second line of the notice on GNOME without the extension.
pub const RECOMMEND: &str =
    "With the pytty extension for GNOME Shell, the windows come back to their screens and places.";
/// The text of the reminder.
pub const REMINDER: &str =
    "The pytty extension for GNOME Shell is updated. Log out and log in again to start it.";
/// The button of the second line: it shows the row of the extension in the preferences.
pub const SHOW: &str = "Show";

/// What the buttons of the rows do. The window that has the rows does it.
pub struct RowActions {
    /// "Relaunch to Update".
    pub relaunch: Box<dyn Fn()>,
    /// "Dismiss" of the notice; true: the check box "Do not show again for this version".
    pub dismiss: Box<dyn Fn(bool)>,
    /// "Show" of the second line.
    pub show_extension: Box<dyn Fn()>,
    /// "Dismiss" of the reminder.
    pub dismiss_reminder: Box<dyn Fn()>,
}

/// One line of a row: a text that is cut with "...", and controls.
struct Line {
    root: gtk::Box,
    text: gtk::Label,
}

impl Line {
    fn new(controls: &[&gtk::Widget]) -> Self {
        let text = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .single_line_mode(true)
            .hexpand(true)
            .xalign(0.0)
            .use_markup(false)
            .css_classes(["heading"])
            .build();
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.append(&text);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.add_css_class("pytty-banner-buttons");
        for control in controls {
            buttons.append(*control);
        }
        root.append(&buttons);
        Self { root, text }
    }

    fn set_text(&self, text: &str) {
        self.text.set_label(text);
        self.text.set_tooltip_text(Some(text));
    }
}

/// A row in the CSS nodes of `AdwBanner` (banner > revealer > widget), with its lines in a
/// scrolled window that has no scroll bar: a narrow window cuts the row and does not grow.
/// The revealer only gives the nodes: the row shows and goes with the visibility of its
/// root, because a revealer without a transition keeps the size of its hidden child.
struct Row {
    root: gtk::Widget,
}

impl Row {
    fn new(lines: &[&gtk::Box]) -> Self {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        for line in lines {
            content.append(*line);
        }
        let clip = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&content)
            .build();
        let widget = gtk::Box::builder().css_name("widget").build();
        widget.append(&clip);
        clip.set_hexpand(true);
        let revealer = gtk::Revealer::builder()
            .child(&widget)
            .reveal_child(true)
            .hexpand(true)
            .build();
        let root = gtk::Box::builder()
            .css_name("banner")
            .visible(false)
            .build();
        root.append(&revealer);
        root.set_accessible_role(gtk::AccessibleRole::Group);
        Self {
            root: root.upcast(),
        }
    }

    fn shown(&self) -> bool {
        self.root.get_visible()
    }

    fn set_shown(&self, shown: bool) {
        self.root.set_visible(shown);
    }
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .valign(gtk::Align::Center)
        .build()
}

/// The notice and the reminder of one window.
pub struct NoticeRows {
    notice: Row,
    first: Line,
    second: Line,
    decline: gtk::CheckButton,
    reminder: Row,
    reminder_line: Line,
    buttons: Vec<gtk::Button>,
}

impl NoticeRows {
    pub fn new(actions: RowActions) -> std::rc::Rc<Self> {
        let relaunch = button(UpdateNotice::RELAUNCH);
        relaunch.add_css_class("suggested-action");
        let dismiss = button(UpdateNotice::DISMISS);
        let decline = gtk::CheckButton::with_label(UpdateNotice::DECLINE);
        let show = button(SHOW);
        let dismiss_reminder = button(UpdateNotice::DISMISS);
        let first = Line::new(&[
            decline.upcast_ref(),
            dismiss.upcast_ref(),
            relaunch.upcast_ref(),
        ]);
        let second = Line::new(&[show.upcast_ref()]);
        second.set_text(RECOMMEND);
        let notice = Row::new(&[&first.root, &second.root]);
        let reminder_line = Line::new(&[dismiss_reminder.upcast_ref()]);
        reminder_line.set_text(REMINDER);
        let reminder = Row::new(&[&reminder_line.root]);
        let rows = std::rc::Rc::new(Self {
            notice,
            first,
            second,
            decline: decline.clone(),
            reminder,
            reminder_line,
            buttons: vec![
                relaunch.clone(),
                dismiss.clone(),
                show.clone(),
                dismiss_reminder.clone(),
            ],
        });
        let actions = std::rc::Rc::new(actions);
        relaunch.connect_clicked(glib::clone!(
            #[strong]
            actions,
            move |_| (actions.relaunch)()
        ));
        dismiss.connect_clicked(glib::clone!(
            #[strong]
            actions,
            move |_| (actions.dismiss)(decline.is_active())
        ));
        show.connect_clicked(glib::clone!(
            #[strong]
            actions,
            move |_| (actions.show_extension)()
        ));
        dismiss_reminder.connect_clicked(move |_| (actions.dismiss_reminder)());
        rows
    }

    /// The top nodes of the two rows, in their order below the config problem banner.
    pub fn roots(&self) -> [&gtk::Widget; 2] {
        [&self.notice.root, &self.reminder.root]
    }

    /// The roots of the rows that show.
    pub fn shown_roots(&self) -> Vec<&gtk::Widget> {
        [&self.notice, &self.reminder]
            .into_iter()
            .filter(|row| row.shown())
            .map(|row| &row.root)
            .collect()
    }

    /// Shows `notice`, with the second line when `recommend` (`None` hides the row), and the
    /// reminder when `reminder`.
    pub fn show(&self, notice: Option<&UpdateNotice>, recommend: bool, reminder: bool) {
        if let Some(notice) = notice {
            self.first.set_text(&notice.text);
            self.second.root.set_visible(recommend);
        } else {
            self.decline.set_active(false);
        }
        self.notice.set_shown(notice.is_some());
        self.reminder.set_shown(reminder);
    }

    /// The text of the notice while it shows, with the second line after " | " (for
    /// scripted checks).
    pub fn notice_text(&self) -> Option<String> {
        self.notice.shown().then(|| {
            let first = self.first.text.label().to_string();
            match self.second.root.is_visible() {
                true => format!("{first} | {}", self.second.text.label()),
                false => first,
            }
        })
    }

    /// The text of the reminder while it shows (for scripted checks).
    pub fn reminder_text(&self) -> Option<String> {
        self.reminder
            .shown()
            .then(|| self.reminder_line.text.label().to_string())
    }

    /// Sets the check box of the notice (for scripted checks).
    pub fn set_decline(&self, on: bool) {
        self.decline.set_active(on);
    }

    /// The labels of the buttons that show, notice first (for scripted checks).
    pub fn buttons(&self) -> Vec<String> {
        self.buttons
            .iter()
            .filter(|b| self.is_shown(b))
            .filter_map(|b| b.label().map(|l| l.to_string()))
            .collect()
    }

    /// Clicks the shown button labelled `label`; "Dismiss" of the reminder is "Dismiss
    /// Reminder" (for scripted checks).
    pub fn click(&self, label: &str) -> bool {
        let (label, reminder) = match label {
            "Dismiss Reminder" => (UpdateNotice::DISMISS, true),
            other => (other, false),
        };
        let button = self.buttons.iter().find(|b| {
            self.is_shown(b)
                && b.label().as_deref() == Some(label)
                && b.is_ancestor(&self.reminder.root) == reminder
        });
        button.inspect(|b| b.emit_clicked()).is_some()
    }

    fn is_shown(&self, button: &gtk::Button) -> bool {
        let row = match button.is_ancestor(&self.reminder.root) {
            true => &self.reminder,
            false => &self.notice,
        };
        row.shown()
            && button
                .parent()
                .and_then(|p| p.parent())
                .is_some_and(|l| l.get_visible())
    }
}
