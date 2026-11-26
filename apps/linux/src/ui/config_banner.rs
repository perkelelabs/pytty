//! The config problem banner at the top of each terminal window, the hotkey window too: the
//! first problem, the button of its fix and "Open Configuration" or "Show Problems", as the
//! core decides (`ProblemBanner`). `AdwBanner` has one button only, so this banner copies its
//! CSS nodes (banner > revealer > widget) and its layout: the buttons go beside the title
//! when all fits on one line, else centered below it.

use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use kukka_core::config::{BannerMore, ProblemBanner, ProblemFix};

/// Between the title and the buttons, and between the buttons.
const SPACING: i32 = 6;

mod imp {
    use std::cell::OnceCell;

    use super::*;

    /// The title and the buttons, in the layout of `AdwBanner`.
    #[derive(Default)]
    pub struct BannerContent {
        pub title: OnceCell<gtk::Label>,
        pub buttons: OnceCell<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BannerContent {
        const NAME: &'static str = "KukkaBannerContent";
        type Type = super::BannerContent;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("widget");
        }
    }

    impl ObjectImpl for BannerContent {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for BannerContent {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (title, buttons) = self.parts();
            let horizontal = gtk::Orientation::Horizontal;
            let (title_min, title_nat, ..) = title.measure(horizontal, -1);
            let (buttons_min, buttons_nat, ..) = buttons.measure(horizontal, -1);
            if orientation == horizontal {
                return (
                    title_min.max(buttons_min),
                    title_nat + SPACING + buttons_nat,
                    -1,
                    -1,
                );
            }
            let height = |widget: &gtk::Widget, width: i32| widget.measure(orientation, width);
            let (buttons_h, buttons_h_nat, ..) = height(buttons.upcast_ref(), -1);
            if for_size < 0 || title_nat + SPACING + buttons_nat <= for_size {
                let width = if for_size < 0 {
                    -1
                } else {
                    for_size - SPACING - buttons_nat
                };
                let (min, nat, ..) = height(title.upcast_ref(), width);
                (min.max(buttons_h), nat.max(buttons_h_nat), -1, -1)
            } else {
                let (min, nat, ..) = height(title.upcast_ref(), for_size);
                (
                    min + SPACING + buttons_h,
                    nat + SPACING + buttons_h_nat,
                    -1,
                    -1,
                )
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let (title, buttons) = self.parts();
            let horizontal = gtk::Orientation::Horizontal;
            let (_, title_nat, ..) = title.measure(horizontal, -1);
            let (buttons_min, buttons_nat, ..) = buttons.measure(horizontal, -1);
            let (_, buttons_h, ..) = buttons.measure(gtk::Orientation::Vertical, -1);
            if title_nat + SPACING + buttons_nat <= width {
                let title_w = width - SPACING - buttons_nat;
                title.allocate(title_w, height, -1, None);
                let at = gtk::graphene::Point::new(
                    (title_w + SPACING) as f32,
                    ((height - buttons_h) / 2) as f32,
                );
                let transform = gtk::gsk::Transform::new().translate(&at);
                buttons.allocate(buttons_nat, buttons_h, -1, Some(transform));
            } else {
                let (_, title_h, ..) = title.measure(gtk::Orientation::Vertical, width);
                title.allocate(width, title_h, -1, None);
                let buttons_w = buttons_nat.min(width).max(buttons_min);
                let at = gtk::graphene::Point::new(
                    ((width - buttons_w) / 2) as f32,
                    (title_h + SPACING) as f32,
                );
                let transform = gtk::gsk::Transform::new().translate(&at);
                buttons.allocate(buttons_w, buttons_h, -1, Some(transform));
            }
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }
    }

    impl BannerContent {
        fn parts(&self) -> (&gtk::Label, &gtk::Box) {
            (
                self.title.get().expect("built"),
                self.buttons.get().expect("built"),
            )
        }
    }
}

glib::wrapper! {
    pub struct BannerContent(ObjectSubclass<imp::BannerContent>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// What the buttons of the banner do: the window that has the banner does it.
pub struct BannerActions {
    /// Apply the fix of the first problem (ask first when it has a question).
    pub fix: Box<dyn Fn(&ProblemFix)>,
    /// Show the problem list of the settings window.
    pub show_problems: Box<dyn Fn()>,
    /// Open the config file.
    pub open_configuration: Box<dyn Fn()>,
}

/// The banner of one window.
pub struct ConfigBanner {
    /// The widget to add to the window, `AdwBanner`'s top node.
    pub root: gtk::Widget,
    revealer: gtk::Revealer,
    title: gtk::Label,
    fix: gtk::Button,
    more: gtk::Button,
    shown: RefCell<Option<ProblemBanner>>,
}

impl ConfigBanner {
    pub fn new(actions: BannerActions) -> std::rc::Rc<Self> {
        // As the title of AdwBanner: at most 3 lines, so that a narrow window does not grow.
        // The tooltip has the whole text.
        let title = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .lines(3)
            .justify(gtk::Justification::Center)
            .xalign(0.5)
            .use_markup(false)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .css_classes(["heading"])
            .build();
        let fix = gtk::Button::new();
        let more = gtk::Button::new();
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        buttons.add_css_class("kukka-banner-buttons");
        buttons.set_valign(gtk::Align::Center);
        buttons.append(&fix);
        buttons.append(&more);
        let content: BannerContent = glib::Object::new();
        title.set_parent(&content);
        buttons.set_parent(&content);
        content.imp().title.set(title.clone()).expect("once");
        content.imp().buttons.set(buttons).expect("once");
        let revealer = gtk::Revealer::builder()
            .child(&content)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .hexpand(true)
            .build();
        let root = gtk::Box::builder().css_name("banner").build();
        root.append(&revealer);
        root.set_accessible_role(gtk::AccessibleRole::Group);
        let banner = std::rc::Rc::new(Self {
            root: root.upcast(),
            revealer,
            title,
            fix: fix.clone(),
            more: more.clone(),
            shown: RefCell::new(None),
        });
        let actions = std::rc::Rc::new(actions);
        let weak = std::rc::Rc::downgrade(&banner);
        fix.connect_clicked(glib::clone!(
            #[strong]
            actions,
            #[strong]
            weak,
            move |_| {
                let fix = weak
                    .upgrade()
                    .and_then(|b| b.shown.borrow().as_ref().and_then(|s| s.fix.clone()));
                if let Some(fix) = fix {
                    (actions.fix)(&fix);
                }
            }
        ));
        more.connect_clicked(move |_| {
            let more = weak
                .upgrade()
                .and_then(|b| b.shown.borrow().as_ref().map(|s| s.more));
            match more {
                Some(BannerMore::ShowProblems) => (actions.show_problems)(),
                Some(BannerMore::OpenConfiguration) => (actions.open_configuration)(),
                None => {}
            }
        });
        banner
    }

    /// Shows `banner`, or hides the banner for `None`.
    pub fn show(&self, banner: Option<ProblemBanner>) {
        if let Some(shown) = &banner {
            self.title.set_label(&shown.text);
            self.title.set_tooltip_text(Some(&shown.text));
            match &shown.fix {
                Some(fix) => {
                    self.fix.set_label(fix.label);
                    self.fix.set_tooltip_text(Some(&fix.description));
                    self.fix
                        .update_property(&[gtk::accessible::Property::Description(
                            &fix.description,
                        )]);
                }
                None => self.fix.set_tooltip_text(None),
            }
            self.fix.set_visible(shown.fix.is_some());
            self.more.set_label(shown.more.label());
        }
        self.revealer.set_reveal_child(banner.is_some());
        self.shown.replace(banner);
    }

    /// The text of the banner while it shows (for scripted checks).
    pub fn text(&self) -> Option<String> {
        self.is_revealed().then(|| self.title.label().to_string())
    }

    /// Whether the banner shows (or slides in to show).
    pub fn is_revealed(&self) -> bool {
        self.revealer.reveals_child()
    }

    /// The labels of the shown buttons (for scripted checks).
    pub fn buttons(&self) -> Vec<String> {
        [&self.fix, &self.more]
            .into_iter()
            .filter(|b| self.revealer.reveals_child() && b.is_visible())
            .filter_map(|b| b.label().map(|l| l.to_string()))
            .collect()
    }

    /// Clicks the shown button labelled `label`, as a click does (for scripted checks).
    pub fn click(&self, label: &str) -> bool {
        let button = [&self.fix, &self.more].into_iter().find(|b| {
            self.revealer.reveals_child() && b.is_visible() && b.label().as_deref() == Some(label)
        });
        button.inspect(|b| b.emit_clicked()).is_some()
    }
}
