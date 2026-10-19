//! `TabContent`: the child of one `AdwTabPage`. Owns the tab's split layout and its panes and
//! rebuilds a `GtkPaned` tree from the layout whenever it changes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::terminal::TerminalWidget;
use crate::layout::{Axis, Direction, Layout, Node, PaneId, Removed};

static NEXT_PANE: AtomicU64 = AtomicU64::new(1);

/// A terminal plus the `GtkGraphicsOffload` that lets its texture bypass GTK compositing.
#[derive(Clone)]
pub struct Pane {
    offload: gtk::GraphicsOffload,
    terminal: TerminalWidget,
}

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::TabContent)]
    pub struct TabContent {
        /// Title of the focused pane; bound to the `AdwTabPage` title.
        #[property(get, set)]
        pub title: RefCell<String>,
        pub layout: RefCell<Option<Layout>>,
        pub panes: RefCell<HashMap<PaneId, Pane>>,
        pub focused: Cell<PaneId>,
        pub title_binding: RefCell<Option<glib::Binding>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabContent {
        const NAME: &'static str = "KukkaTabContent";
        type Type = super::TabContent;
        type ParentType = adw::Bin;
    }

    #[glib::derived_properties]
    impl ObjectImpl for TabContent {}
    impl WidgetImpl for TabContent {}
    impl BinImpl for TabContent {}
}

glib::wrapper! {
    pub struct TabContent(ObjectSubclass<imp::TabContent>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TabContent {
    pub fn new() -> Self {
        let tab: Self = glib::Object::new();
        let first = tab.new_pane();
        tab.imp().layout.replace(Some(Layout::new(first)));
        tab.set_focused(first);
        tab.rebuild();
        tab
    }

    pub fn focused_terminal(&self) -> TerminalWidget {
        self.pane(self.imp().focused.get()).terminal
    }

    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.imp()
            .panes
            .borrow()
            .values()
            .map(|p| p.terminal.clone())
            .collect()
    }

    pub fn focus_terminal(&self) {
        self.focused_terminal().grab_focus();
    }

    /// Makes `id` the tab's active pane even while the window is inactive (GTK only tracks
    /// `has-focus` in active windows), then moves keyboard focus to it.
    fn focus_pane(&self, id: PaneId) {
        self.set_focused(id);
        self.focus_terminal();
    }

    pub fn split(&self, axis: Axis) {
        let new = self.new_pane();
        let target = self.imp().focused.get();
        self.with_layout(|l| l.split(target, axis, new));
        self.set_focused(new);
        self.rebuild();
    }

    /// Closes the focused pane. Returns `true` when it was the last one (close the tab).
    pub fn close_focused(&self) -> bool {
        self.close_pane(self.imp().focused.get())
    }

    pub fn close_pane(&self, pane: PaneId) -> bool {
        match self.with_layout(|l| l.remove(pane)) {
            Removed::Empty => true,
            Removed::NotFound => false,
            Removed::Focus(next) => {
                self.imp().panes.borrow_mut().remove(&pane);
                self.set_focused(next);
                self.rebuild();
                false
            }
        }
    }

    pub fn focus_direction(&self, dir: Direction) {
        let from = self.imp().focused.get();
        if let Some(to) = self.with_layout(|l| l.neighbor(from, dir)) {
            self.focus_pane(to);
        }
    }

    pub fn toggle_zoom(&self) {
        let focused = self.imp().focused.get();
        self.with_layout(|l| l.toggle_zoom(focused));
        self.rebuild();
    }

    fn with_layout<R>(&self, f: impl FnOnce(&mut Layout) -> R) -> R {
        f(self
            .imp()
            .layout
            .borrow_mut()
            .as_mut()
            .expect("created in new"))
    }

    fn pane(&self, id: PaneId) -> Pane {
        self.imp().panes.borrow()[&id].clone()
    }

    fn new_pane(&self) -> PaneId {
        let id = NEXT_PANE.fetch_add(1, Ordering::Relaxed);
        let terminal = TerminalWidget::default();
        terminal.set_hexpand(true);
        terminal.set_vexpand(true);
        if let Some(app) = super::app::KukkaApplication::get() {
            app.bind_property("font", &terminal, "font")
                .sync_create()
                .build();
            app.bind_property("dim-inactive", &terminal, "dim-inactive")
                .sync_create()
                .build();
        }
        terminal.connect_has_focus_notify(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |term| {
                if term.has_focus() {
                    tab.set_focused(id);
                }
            }
        ));
        let offload = gtk::GraphicsOffload::new(Some(&terminal));
        offload.add_css_class("pane");
        self.imp()
            .panes
            .borrow_mut()
            .insert(id, Pane { offload, terminal });
        id
    }

    fn set_focused(&self, id: PaneId) {
        let imp = self.imp();
        imp.focused.set(id);
        for (pane_id, pane) in imp.panes.borrow().iter() {
            pane.terminal.set_active(*pane_id == id);
        }
        if let Some(old) = imp.title_binding.take() {
            old.unbind();
        }
        let binding = self
            .pane(id)
            .terminal
            .bind_property("title", self, "title")
            .sync_create()
            .build();
        imp.title_binding.replace(Some(binding));
    }

    /// Replaces the widget tree with one built from the layout, then restores focus.
    fn rebuild(&self) {
        if let Some(old) = self.child() {
            detach(&old);
        }
        let (root, zoomed) = {
            let layout = self.imp().layout.borrow();
            let layout = layout.as_ref().expect("created in new");
            (layout.root().clone(), layout.zoomed())
        };
        let widget = match zoomed {
            Some(pane) => self.pane(pane).offload.upcast(),
            None => self.build(&root, &mut Vec::new()),
        };
        self.set_child(Some(&widget));
        // Focus once the new tree is mapped; read `focused` then, actions may have changed it.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move || tab.focus_terminal()
        ));
    }

    fn build(&self, node: &Node, path: &mut Vec<bool>) -> gtk::Widget {
        let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = node
        else {
            let Node::Leaf(id) = node else { unreachable!() };
            return self.pane(*id).offload.upcast();
        };
        let paned = gtk::Paned::new(match axis {
            Axis::Horizontal => gtk::Orientation::Horizontal,
            Axis::Vertical => gtk::Orientation::Vertical,
        });
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        path.push(false);
        paned.set_start_child(Some(&self.build(first, path)));
        path.pop();
        path.push(true);
        paned.set_end_child(Some(&self.build(second, path)));
        path.pop();

        // GtkPaned positions are pixels: apply the model ratio on first allocation, then feed
        // user drags back into the model so rebuilds keep the user's sizes.
        let ratio = *ratio;
        let applied = Cell::new(false);
        let path = path.clone();
        paned.connect_max_position_notify(move |p| {
            if !applied.get() && p.max_position() > 0 {
                applied.set(true);
                p.set_position((ratio * f64::from(p.max_position())).round() as i32);
            }
        });
        paned.connect_position_notify(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |p| {
                if p.is_position_set() && p.max_position() > 0 {
                    let ratio = f64::from(p.position()) / f64::from(p.max_position());
                    tab.with_layout(|l| l.set_ratio(&path, ratio));
                }
            }
        ));
        paned.upcast()
    }
}

/// Unparents panes from an old `GtkPaned` tree so they can be placed in a new one.
fn detach(widget: &gtk::Widget) {
    if let Some(paned) = widget.downcast_ref::<gtk::Paned>() {
        for child in [paned.start_child(), paned.end_child()]
            .into_iter()
            .flatten()
        {
            detach(&child);
        }
        paned.set_start_child(None::<&gtk::Widget>);
        paned.set_end_child(None::<&gtk::Widget>);
    } else if let Some(parent) = widget.parent().and_downcast::<adw::Bin>() {
        parent.set_child(None::<&gtk::Widget>);
    }
}
