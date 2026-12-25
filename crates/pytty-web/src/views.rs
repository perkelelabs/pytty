//! Until the workspace has views of its own: each browser shows the window of the app.

use pytty_core::{GridSize, PaneId, Result, WindowId, Workspace};

pub trait Views {
    fn open_view(&mut self) -> Result<WindowId>;
    fn close_view(&mut self, view: WindowId);
    fn is_view(&self, window: WindowId) -> bool;
    fn use_view(&mut self, view: WindowId);
    fn current_view(&self) -> Option<WindowId>;
    fn set_view_size(&mut self, view: WindowId, pane: PaneId, size: GridSize) -> Result<()>;
}

impl Views for Workspace {
    fn open_view(&mut self) -> Result<WindowId> {
        match self.windows().first() {
            Some(window) => Ok(*window),
            None => self.open_window(None),
        }
    }
    fn close_view(&mut self, _: WindowId) {}
    fn is_view(&self, _: WindowId) -> bool {
        false
    }
    fn use_view(&mut self, _: WindowId) {}
    fn current_view(&self) -> Option<WindowId> {
        self.windows().first().copied()
    }
    fn set_view_size(&mut self, _: WindowId, pane: PaneId, size: GridSize) -> Result<()> {
        self.session(pane).map_or(Ok(()), |s| s.resize(size))
    }
}
