//! Undo Close: keep closed panes, tabs and windows running for `[window] undo_close_seconds`
//! so `undo_close` can bring them back with their live programs, scrollback and split layout.
//!
//! Only user close actions (`close_pane`, `close_tab`, `close_window`) push onto the undo
//! stack; imperative API calls (`Workspace::close_pane` / `close_window`), exited programs
//! (`ended`) and tmux control mode close immediately as before.
//!
//! Expiry uses a single lazy-spawned background timer thread (ADR 0019) that wakes the UI
//! thread via [`Notifier`] (`Notify::Workspace`) when the earliest entry expires;
//! [`Workspace::poll_events`] then reaps expired entries and closes their sessions.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use super::{Notifier, Notify, Pane, Window, Workspace, WorkspaceEvent};
use crate::layout::{
    ClosedPinned, ClosedSpace, PaneId, PromotedPinned, SpaceId, SplitAnchor, Tab, TabHome, TabId,
    TabPlace, WindowId, WindowLayout, ZoomRoot,
};
use crate::session::{Event, Session};

/// Maximum number of undoable closes kept at once; older entries are closed immediately.
const MAX_UNDO_ENTRIES: usize = 16;

struct TimerState {
    deadline: Option<Instant>,
    stopped: bool,
}

/// Lazy-spawned background timer that sends `Notify::Workspace` when the earliest undo
/// entry reaches its deadline (ADR 0019). Spawns no thread until an undo entry is pushed.
struct UndoTimer {
    shared: Arc<(Mutex<TimerState>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for UndoTimer {
    fn default() -> Self {
        Self {
            shared: Arc::new((
                Mutex::new(TimerState {
                    deadline: None,
                    stopped: false,
                }),
                Condvar::new(),
            )),
            worker: Mutex::new(None),
        }
    }
}

impl UndoTimer {
    fn set_deadline(&self, deadline: Option<Instant>, notifier: &Notifier) {
        let (lock, cvar) = &*self.shared;
        {
            let mut state = lock.lock();
            if state.stopped {
                return;
            }
            state.deadline = deadline;
            cvar.notify_all();
        }
        if deadline.is_none() {
            return;
        }
        let mut worker = self.worker.lock();
        if worker.as_ref().is_some_and(JoinHandle::is_finished) {
            *worker = None;
        }
        if worker.is_none() {
            let shared = self.shared.clone();
            let notifier = notifier.clone();
            match std::thread::Builder::new()
                .name("undo-close-timer".into())
                .spawn(move || timer_worker(shared, notifier))
            {
                Ok(handle) => *worker = Some(handle),
                Err(err) => log::warn!("undo close timer thread did not start: {err}"),
            }
        }
    }

    fn clear(&self) {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock();
        state.deadline = None;
        cvar.notify_all();
    }
}

impl Drop for UndoTimer {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock();
            state.stopped = true;
            state.deadline = None;
            cvar.notify_all();
        }
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
    }
}

fn timer_worker(shared: Arc<(Mutex<TimerState>, Condvar)>, notifier: Notifier) {
    let (lock, cvar) = &*shared;
    let mut state = lock.lock();
    loop {
        if state.stopped {
            return;
        }
        let Some(deadline) = state.deadline else {
            cvar.wait(&mut state);
            continue;
        };
        let now = Instant::now();
        if now >= deadline {
            state.deadline = None;
            drop(state);
            notifier(Notify::Workspace);
            state = lock.lock();
        } else {
            cvar.wait_until(&mut state, deadline);
        }
    }
}

pub(super) struct ClosedPane {
    pane: Pane,
    prompt: bool,
}

impl ClosedPane {
    fn close(self) {
        self.pane.session.close();
    }
}

enum UndoKind {
    /// A split pane closed inside a tab that stayed open.
    Pane {
        window: WindowId,
        /// The space of the tab: the pane goes back into it when the tab is gone.
        space: SpaceId,
        tab: TabId,
        anchor: SplitAnchor,
        /// The zoom root of the tab before the close.
        zoom: Option<ZoomRoot>,
        pane_id: PaneId,
        pane: ClosedPane,
    },
    /// A pane closed inside a window's pinned dock.
    PinnedPane {
        window: WindowId,
        closed: ClosedPinned,
        pane_id: PaneId,
        pane: ClosedPane,
    },
    /// A tab closed inside a window that stayed open (possibly promoting the pinned dock).
    Tab {
        window: WindowId,
        home: TabHome,
        tab: Tab,
        promoted_pinned: Option<PromotedPinned>,
        panes: Vec<(PaneId, ClosedPane)>,
    },
    /// A space closed inside a window that stayed open (`close_space`).
    Space {
        window: WindowId,
        closed: ClosedSpace,
        panes: Vec<(PaneId, ClosedPane)>,
    },
    /// A whole window closed (either via `close_window` or via closing its last tab/pane).
    Window {
        window: Window,
        panes: Vec<(PaneId, ClosedPane)>,
    },
}

struct UndoEntry {
    expires_at: Instant,
    kind: UndoKind,
}

impl UndoEntry {
    fn close_sessions(self) {
        match self.kind {
            UndoKind::Pane { pane, .. } | UndoKind::PinnedPane { pane, .. } => pane.close(),
            UndoKind::Tab { panes, .. }
            | UndoKind::Space { panes, .. }
            | UndoKind::Window { panes, .. } => {
                for (_, pane) in panes {
                    pane.close();
                }
            }
        }
    }
}

/// LIFO stack of recently closed panes, tabs and windows kept alive until expiry.
#[derive(Default)]
pub(super) struct UndoClose {
    entries: Vec<UndoEntry>,
    timer: UndoTimer,
}

impl UndoClose {
    /// The sessions of the closed panes that can still come back.
    pub(super) fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.entries.iter().flat_map(|entry| {
            let (one, many) = match &entry.kind {
                UndoKind::Pane { pane, .. } | UndoKind::PinnedPane { pane, .. } => {
                    (Some(pane), &[][..])
                }
                UndoKind::Tab { panes, .. }
                | UndoKind::Space { panes, .. }
                | UndoKind::Window { panes, .. } => (None, &panes[..]),
            };
            let panes = one.into_iter().chain(many.iter().map(|(_, pane)| pane));
            panes.map(|closed| &*closed.pane.session)
        })
    }

    /// The profiles of the closed panes and windows that can still come back.
    pub(super) fn profiles(&mut self) -> impl Iterator<Item = &mut Option<String>> {
        self.entries.iter_mut().flat_map(|entry| {
            let (one, many, window) = match &mut entry.kind {
                UndoKind::Pane { pane, .. } | UndoKind::PinnedPane { pane, .. } => {
                    (Some(pane), None, None)
                }
                UndoKind::Tab { panes, .. } | UndoKind::Space { panes, .. } => {
                    (None, Some(panes), None)
                }
                UndoKind::Window { window, panes } => {
                    (None, Some(panes), Some(&mut window.profile))
                }
            };
            let many = many.into_iter().flatten().map(|(_, pane)| pane);
            let panes = one.into_iter().chain(many);
            panes.map(|closed| &mut closed.pane.profile).chain(window)
        })
    }

    fn push(&mut self, entry: UndoEntry, notifier: &Notifier) {
        while self.entries.len() >= MAX_UNDO_ENTRIES {
            self.entries.remove(0).close_sessions();
        }
        self.entries.push(entry);
        self.sync_timer(notifier);
    }

    fn has_live(&self, now: Instant) -> bool {
        self.entries.iter().any(|entry| entry.expires_at > now)
    }

    fn pop_live(&mut self, now: Instant, notifier: &Notifier) -> Option<UndoEntry> {
        self.reap_expired(now, notifier);
        let entry = self.entries.pop();
        if entry.is_some() {
            self.sync_timer(notifier);
        }
        entry
    }

    fn reap_expired(&mut self, now: Instant, notifier: &Notifier) -> bool {
        let mut expired = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].expires_at <= now {
                expired.push(self.entries.remove(i));
            } else {
                i += 1;
            }
        }
        if expired.is_empty() {
            return false;
        }
        for entry in expired {
            entry.close_sessions();
        }
        self.sync_timer(notifier);
        true
    }

    fn clamp_timeout(&mut self, now: Instant, timeout: Duration, notifier: &Notifier) {
        if timeout.is_zero() {
            self.close_all();
            return;
        }
        let max_deadline = now + timeout;
        for entry in &mut self.entries {
            if entry.expires_at > max_deadline {
                entry.expires_at = max_deadline;
            }
        }
        self.sync_timer(notifier);
    }

    pub(super) fn close_all(&mut self) {
        for entry in self.entries.drain(..) {
            entry.close_sessions();
        }
        self.timer.clear();
    }

    pub(super) fn remap_window(&mut self, old: WindowId, new: WindowId) {
        for entry in &mut self.entries {
            match &mut entry.kind {
                UndoKind::Pane { window, .. }
                | UndoKind::PinnedPane { window, .. }
                | UndoKind::Tab { window, .. }
                | UndoKind::Space { window, .. } => {
                    if *window == old {
                        *window = new;
                    }
                }
                UndoKind::Window { .. } => {}
            }
        }
    }

    fn sync_timer(&self, notifier: &Notifier) {
        let earliest = self.entries.iter().map(|entry| entry.expires_at).min();
        self.timer.set_deadline(earliest, notifier);
    }
}

impl Workspace {
    /// How long a closed pane, tab or window stays alive for Undo Close (`None`: disabled).
    pub(super) fn undo_timeout(&self) -> Option<Duration> {
        #[cfg(test)]
        if let Some(timeout) = self.undo_timeout_override {
            return (!timeout.is_zero()).then_some(timeout);
        }
        let seconds = self.config.window.undo_close_seconds;
        (seconds > 0).then(|| Duration::from_secs(u64::from(seconds)))
    }

    /// Whether there is a recently closed pane, tab or window that [`Workspace::undo_close`]
    /// can still bring back.
    pub fn can_undo_close(&self) -> bool {
        self.undo.has_live(Instant::now())
    }

    /// Reap undo entries whose timeout has elapsed, closing their sessions.
    pub(super) fn reap_expired_undo(&mut self) {
        self.undo.reap_expired(Instant::now(), &self.notifier);
    }

    /// Apply a changed `window.undo_close_seconds` to entries already waiting on the stack.
    pub(super) fn clamp_undo_timeout(&mut self) {
        let timeout = self.undo_timeout().unwrap_or(Duration::ZERO);
        self.undo
            .clamp_timeout(Instant::now(), timeout, &self.notifier);
    }

    /// Override the undo close timeout for fast unit tests.
    #[cfg(test)]
    pub(crate) fn set_undo_timeout_for_test(&mut self, timeout: Option<Duration>) {
        self.undo_timeout_override = timeout;
        self.clamp_undo_timeout();
    }

    /// Park a pane out of the live workspace without closing its session.
    fn park_pane(&mut self, pane: PaneId) -> Option<ClosedPane> {
        self.note_closed(pane);
        self.auto_profiles.forget(pane);
        let prompt = self.prompt_panes.remove(&pane);
        self.withdraw_notifications(pane);
        self.forget_focus(pane);
        if self.hovered == Some(pane) {
            self.hovered = None;
        }
        if self.broadcast_source == Some(pane) {
            self.broadcast_source = None;
        }
        let state = self.panes.remove(&pane)?;
        self.agent_watcher_dirty = true;
        state.session.focus(false);
        self.activity_revision += 1;
        Some(ClosedPane {
            pane: state,
            prompt,
        })
    }

    /// Return a parked pane to the live workspace under `window`, draining any stale
    /// notifications/bells that occurred while hidden and refreshing its settings.
    fn unpark_pane(&mut self, pane: PaneId, mut closed: ClosedPane, window: WindowId) {
        closed.pane.window = window;
        for event in closed.pane.session.poll_events() {
            match event {
                Event::Semantic(_) => closed.prompt = true,
                Event::CwdChanged(cwd) if cwd.is_local() => {
                    closed.pane.cwd = Some(cwd.path);
                }
                Event::BadgeFormat(format) => {
                    closed.pane.badge = (!format.is_empty()).then_some(format);
                }
                _ => {}
            }
        }
        closed.pane.done_in_focus = false;
        closed.pane.attention = closed.pane.session.status().group();
        self.panes.insert(pane, closed.pane);
        self.agent_watcher_dirty = true;
        if closed.prompt {
            self.prompt_panes.insert(pane);
        }
        self.refresh_restored_pane(pane);
        self.activity_revision += 1;
    }

    /// Apply current config/theme/appearance to a pane that just returned from the undo stack.
    fn refresh_restored_pane(&mut self, pane: PaneId) {
        self.update_auto_profile(pane);
        let profile = self.pane_profile(pane);
        let theme = self.config.theme(self.appearance, profile).0;
        let triggers: Arc<[crate::config::Trigger]> = Arc::from(self.config.triggers_for(profile));
        let link_rules = self.config.link_rules();
        let long_command = self.config.long_command_threshold();
        let only_unfocused = self.config.notifications.only_when_unfocused;
        let clipboard_read = self.config.clipboard.osc52_read;
        let clipboard_write = self.config.clipboard.osc52_write;
        let image_memory = self.config.image_memory();
        let downloads = self.config.images.downloads;
        let visual_bell = matches!(
            self.config.notifications.bell,
            crate::config::BellStyle::Visual | crate::config::BellStyle::Both
        );
        let repeat_mark = self.config.terminal.timestamp_repeat_mark;
        if let Some(state) = self.panes.get(&pane) {
            let _ = state.session.set_theme(theme);
            state.session.set_triggers(triggers);
            state.session.set_downloads(downloads);
            state.session.set_visual_bell(visual_bell);
            state.session.set_timestamp_repeat_mark(repeat_mark);
            state.session.set_clipboard_read(clipboard_read);
            state.session.set_clipboard_write(clipboard_write);
            let _ = state.session.set_image_memory(image_memory);
            state.session.set_link_rules(link_rules);
            state
                .session
                .set_command_notifications(long_command, only_unfocused);
            state
                .session
                .set_agent_finished_notifications(self.config.notifications.agent_finished);
        }
        self.refresh_badge(pane);
        self.refresh_background(pane);
        self.refresh_timestamps(pane);
        self.refresh_prompt_marks(pane);
    }

    /// Close a pane, keeping it alive for `timeout` so Undo Close can restore it.
    pub(super) fn close_pane_undoable(&mut self, pane: PaneId, timeout: Duration) {
        let Some(window) = self.window_of(pane) else {
            return;
        };
        let is_pinned = self
            .window(window)
            .is_some_and(|w| w.layout.is_pinned(pane));
        if is_pinned {
            let before = self.keyboard_focus(&[window]);
            let closed = self
                .window_mut(window)
                .and_then(|w| w.layout.close_pinned_pane_with_anchor(pane));
            let Some(closed) = closed else {
                return;
            };
            let Some(parked) = self.park_pane(pane) else {
                return;
            };
            if let Some(w) = self.window_mut(window) {
                w.prune_broadcast();
            }
            self.sync_broadcast(window);
            self.sync_focus(&before, &[window]);
            self.layout_changed(window);
            self.undo.push(
                UndoEntry {
                    expires_at: Instant::now() + timeout,
                    kind: UndoKind::PinnedPane {
                        window,
                        closed,
                        pane_id: pane,
                        pane: parked,
                    },
                },
                &self.notifier,
            );
            return;
        }

        let tab_info = self.window(window).and_then(|w| {
            let at = w.layout.tab_of(pane)?;
            let tab = w.layout.tab(at)?;
            let space = w.layout.spaces()[at.space].id();
            Some((at, space, tab.id(), tab.is_split()))
        });
        let Some((tab_index, space, tab_id, is_split)) = tab_info else {
            return;
        };
        if !is_split {
            // Last pane of the tab: treat as closing that tab (and its window if last).
            self.close_tab_at_undoable(window, tab_index, timeout);
            return;
        }
        let before = self.keyboard_focus(&[window]);
        let closed = self
            .window_mut(window)
            .and_then(|w| w.layout.tab_mut(tab_index))
            .and_then(|tab| tab.close_with_anchor(pane));
        let Some((_, Some(anchor), zoom)) = closed else {
            return;
        };
        let Some(parked) = self.park_pane(pane) else {
            return;
        };
        if let Some(w) = self.window_mut(window) {
            w.prune_broadcast();
        }
        self.sync_broadcast(window);
        self.sync_focus(&before, &[window]);
        self.layout_changed(window);
        self.undo.push(
            UndoEntry {
                expires_at: Instant::now() + timeout,
                kind: UndoKind::Pane {
                    window,
                    space,
                    tab: tab_id,
                    anchor,
                    zoom,
                    pane_id: pane,
                    pane: parked,
                },
            },
            &self.notifier,
        );
    }

    /// Close the tab showing `target`, keeping its panes alive for `timeout`.
    pub(super) fn close_tab_undoable(&mut self, target: PaneId, timeout: Duration) {
        let Some(window) = self.window_of(target) else {
            return;
        };
        let Some(index) = self
            .window(window)
            .and_then(|w| w.layout.place_showing(target))
        else {
            return;
        };
        self.close_tab_at_undoable(window, index, timeout);
    }

    fn close_tab_at_undoable(&mut self, window: WindowId, at: TabPlace, timeout: Duration) {
        let empties_window = self.window(window).is_some_and(|w| {
            w.layout.tab(at).is_some() && w.layout.tab_count() == 1 && w.layout.pinned().is_none()
        });
        if empties_window {
            if self.hotkey_window == Some(window) {
                let panes = self
                    .window(window)
                    .and_then(|w| w.layout.tab(at))
                    .map(Tab::panes)
                    .unwrap_or_default();
                for pane in panes {
                    self.close_pane(pane);
                }
                return;
            }
            let Some(pos) = self.windows.iter().position(|w| w.id == window) else {
                return;
            };
            // Ended with its last pane/tab: neither it nor a window closed before comes back
            // on the next launch (matches `close_pane`).
            self.closed_window = None;
            let w = self.windows.remove(pos);
            // The others that show the same set.
            self.close_empty_window(window);
            let mut panes = Vec::new();
            for pane in w.layout.panes() {
                if let Some(parked) = self.park_pane(pane) {
                    panes.push((pane, parked));
                }
            }
            self.push(WorkspaceEvent::WindowClosed(window));
            if !panes.is_empty() {
                self.undo.push(
                    UndoEntry {
                        expires_at: Instant::now() + timeout,
                        kind: UndoKind::Window { window: w, panes },
                    },
                    &self.notifier,
                );
            }
            return;
        }

        let before = self.keyboard_focus(&[window]);
        let taken = self.window_mut(window).and_then(|w| {
            let home = w.layout.tab_home(at)?;
            let (tab, promoted_pinned) = w.layout.take_tab_for_undo(at)?;
            Some((home, tab, promoted_pinned))
        });
        let Some((home, tab, promoted_pinned)) = taken else {
            return;
        };
        let mut panes = Vec::new();
        for pane in tab.panes() {
            if let Some(parked) = self.park_pane(pane) {
                panes.push((pane, parked));
            }
        }
        if let Some(w) = self.window_mut(window) {
            w.prune_broadcast();
        }
        self.sync_broadcast(window);
        self.sync_focus(&before, &[window]);
        self.layout_changed(window);
        if !panes.is_empty() {
            self.undo.push(
                UndoEntry {
                    expires_at: Instant::now() + timeout,
                    kind: UndoKind::Tab {
                        window,
                        home,
                        tab,
                        promoted_pinned,
                        panes,
                    },
                },
                &self.notifier,
            );
        }
    }

    /// `close_space`: close the tabs of the space of the tab that shows `target`, and with
    /// `timeout` keep their panes alive for Undo Close. The last space closes its window.
    /// tmux closes its own tabs ([`Workspace::close_tmux_tabs`]): their space stays until
    /// tmux did.
    pub(super) fn close_space_showing(&mut self, target: PaneId, timeout: Option<Duration>) {
        let Some(window) = self.window_of(target) else {
            return;
        };
        let space = self.window(window).and_then(|w| {
            let at = w.layout.place_showing(target)?;
            Some((at.space, w.layout.spaces().len()))
        });
        let Some((space, spaces)) = space else {
            return;
        };
        if spaces == 1 && self.shares(window) {
            // The window stays open for the others, but the user closed the tabs.
            let panes = self.window(window).map(|w| w.layout.panes());
            for pane in panes.unwrap_or_default() {
                self.close_pane(pane);
            }
            return;
        }
        if spaces == 1 {
            return match timeout {
                Some(timeout) => self.close_window_undoable(window, timeout),
                None => self.close_window(window),
            };
        }
        let tmux_tabs = self.close_tmux_tabs(window, space);
        let before = self.keyboard_focus(&[window]);
        let closed = self.window_mut(window).and_then(|w| {
            let stays = |tab: &Tab| tmux_tabs.contains(&tab.id());
            w.layout.take_space(space, stays)
        });
        let Some(closed) = closed else {
            return;
        };
        let mut panes = Vec::new();
        for pane in closed.tabs.iter().flat_map(Tab::panes) {
            if timeout.is_none() {
                self.drop_pane(pane);
            } else if let Some(parked) = self.park_pane(pane) {
                panes.push((pane, parked));
            }
        }
        if let Some(w) = self.window_mut(window) {
            w.prune_broadcast();
        }
        self.sync_broadcast(window);
        self.sync_focus(&before, &[window]);
        self.layout_changed(window);
        if let Some(timeout) = timeout
            && !panes.is_empty()
        {
            self.undo.push(
                UndoEntry {
                    expires_at: Instant::now() + timeout,
                    kind: UndoKind::Space {
                        window,
                        closed,
                        panes,
                    },
                },
                &self.notifier,
            );
        }
    }

    /// Close a window, keeping its non-tmux panes alive for `timeout`.
    pub(super) fn close_window_undoable(&mut self, window: WindowId, timeout: Duration) {
        if self.hotkey_window == Some(window) {
            self.close_window(window);
            return;
        }
        if self.close_shared_window(window) {
            return;
        }
        self.detach_tmux_in(window);
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        self.keep_if_last(window);
        let mut w = self.windows.remove(index);
        // Drop any tmux tabs immediately (their client was just detached); keep only local tabs.
        let tmux_tabs: Vec<TabId> = w
            .layout
            .all_tabs()
            .map(Tab::id)
            .filter(|&tab| self.is_tmux_tab(tab))
            .collect();
        for tab in tmux_tabs {
            let removed = w
                .layout
                .tab_index(tab)
                .and_then(|at| w.layout.close_tab(at));
            for pane in removed.unwrap_or_default() {
                self.drop_pane(pane);
            }
        }
        let mut panes = Vec::new();
        for pane in w.layout.panes() {
            if let Some(parked) = self.park_pane(pane) {
                panes.push((pane, parked));
            }
        }
        self.push(WorkspaceEvent::WindowClosed(window));
        if !w.layout.is_empty() && !panes.is_empty() {
            self.undo.push(
                UndoEntry {
                    expires_at: Instant::now() + timeout,
                    kind: UndoKind::Window { window: w, panes },
                },
                &self.notifier,
            );
        }
    }

    /// Reopen the most recently closed pane, tab or window if its timeout has not elapsed.
    /// Returns whether anything was restored.
    pub fn undo_close(&mut self) -> bool {
        let Some(entry) = self.undo.pop_live(Instant::now(), &self.notifier) else {
            return false;
        };
        match entry.kind {
            UndoKind::Pane {
                window,
                space,
                tab,
                anchor,
                zoom,
                pane_id,
                pane,
            } => {
                // Find the tab: first in its original window, else wherever it moved to.
                let dest = self
                    .window(window)
                    .and_then(|w| w.layout.tab_index(tab).map(|i| (window, i)))
                    .or_else(|| {
                        self.windows
                            .iter()
                            .find_map(|w| w.layout.tab_index(tab).map(|i| (w.id, i)))
                    });
                if let Some((dest_window, tab_index)) = dest {
                    self.unpark_pane(pane_id, pane, dest_window);
                    self.change_layout(dest_window, |layout| {
                        layout.select_tab(tab_index);
                        if let Some(t) = layout.tab_mut(tab_index) {
                            t.restore_pane(pane_id, &anchor, zoom);
                            true
                        } else {
                            false
                        }
                    });
                    self.push(WorkspaceEvent::ActivateWindow(dest_window));
                } else if self.window(window).is_some() {
                    self.unpark_pane(pane_id, pane, window);
                    self.change_layout(window, |layout| {
                        // A new tab in the space of the pane, when the space is still there.
                        if let Some(space) = layout.space_index(space) {
                            layout.select_space(space);
                        }
                        layout.add_tab(pane_id);
                        true
                    });
                    self.push(WorkspaceEvent::ActivateWindow(window));
                } else {
                    self.restore_as_new_window(WindowLayout::new(pane_id), vec![(pane_id, pane)]);
                }
            }
            UndoKind::PinnedPane {
                window,
                closed,
                pane_id,
                pane,
            } => {
                if self.window(window).is_some() {
                    self.unpark_pane(pane_id, pane, window);
                    let mut closed = Some(closed);
                    self.change_layout(window, |layout| {
                        if !layout.restore_pinned_pane(pane_id, closed.take().unwrap()) {
                            layout.add_tab(pane_id);
                        }
                        true
                    });
                    self.push(WorkspaceEvent::ActivateWindow(window));
                } else {
                    self.restore_as_new_window(WindowLayout::new(pane_id), vec![(pane_id, pane)]);
                }
            }
            UndoKind::Tab {
                window,
                home,
                tab,
                promoted_pinned,
                panes,
            } => {
                if self.window(window).is_some() {
                    for (pane_id, pane) in panes {
                        self.unpark_pane(pane_id, pane, window);
                    }
                    let mut restored = Some((home, tab));
                    self.change_layout(window, |layout| {
                        let (home, tab) = restored.take().unwrap();
                        layout.restore_tab(home, tab, promoted_pinned);
                        true
                    });
                    self.push(WorkspaceEvent::ActivateWindow(window));
                } else {
                    self.restore_as_new_window(WindowLayout::from_closed_tab(home, tab), panes);
                }
            }
            UndoKind::Space {
                window,
                closed,
                panes,
            } => {
                if self.window(window).is_some() {
                    for (pane_id, pane) in panes {
                        self.unpark_pane(pane_id, pane, window);
                    }
                    let mut closed = Some(closed);
                    self.change_layout(window, |layout| {
                        layout.restore_space(closed.take().unwrap());
                        true
                    });
                    self.push(WorkspaceEvent::ActivateWindow(window));
                } else {
                    self.restore_as_new_window(WindowLayout::from_closed_space(closed), panes);
                }
            }
            UndoKind::Window { mut window, panes } => {
                let old_id = window.id;
                let id = WindowId::new();
                window.id = id;
                window.focused = false;
                window.tab_dragging = false;
                window.broadcast = None;
                window.places.cancel_target();
                self.undo.remap_window(old_id, id);
                self.closed_window = None;
                for (pane_id, pane) in panes {
                    self.unpark_pane(pane_id, pane, id);
                }
                window.kind = super::views::ViewKind::Window;
                self.windows.push(window);
                self.push(WorkspaceEvent::WindowOpened(id));
                self.layout_changed(id);
                self.push(WorkspaceEvent::ActivateWindow(id));
            }
        }
        true
    }

    fn restore_as_new_window(&mut self, layout: WindowLayout, panes: Vec<(PaneId, ClosedPane)>) {
        let id = WindowId::new();
        self.closed_window = None;
        for (pane_id, pane) in panes {
            self.unpark_pane(pane_id, pane, id);
        }
        let window = Window {
            profile: self.started_profile(layout.focused()),
            ..Window::new(id, layout, self.config.font.size)
        };
        self.windows.push(window);
        self.push(WorkspaceEvent::WindowOpened(id));
        self.layout_changed(id);
        self.push(WorkspaceEvent::ActivateWindow(id));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::action::{Action, Direction};
    use crate::config::Config;
    use crate::workspace::Unavailable;

    #[derive(Default)]
    struct Signal {
        count: Mutex<usize>,
        cv: Condvar,
    }

    impl Signal {
        fn count(&self) -> usize {
            *self.count.lock()
        }

        fn wait_past(&self, seen: usize, deadline: Instant) {
            let mut count = self.count.lock();
            while *count == seen {
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "no notification before the deadline");
                self.cv.wait_for(&mut count, left);
            }
        }
    }

    fn test_workspace(undo_seconds: u32) -> (Workspace, Arc<Signal>) {
        let signal = Arc::new(Signal::default());
        let notifier: Notifier = {
            let signal = signal.clone();
            Arc::new(move |_| {
                *signal.count.lock() += 1;
                signal.cv.notify_all();
            })
        };
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.window.undo_close_seconds = undo_seconds;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (ws, warnings) = Workspace::new(config, notifier);
        assert!(warnings.is_empty(), "{warnings:?}");
        (ws, signal)
    }

    #[test]
    fn undo_close_gives_back_a_zoomed_pane_group() {
        let (mut ws, _) = test_workspace(10);
        let win = ws.open_window(None).unwrap();
        let first = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::Split(Direction::Down), first).unwrap());
        assert!(ws.perform(Action::Split(Direction::Right), first).unwrap());
        let second = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::ZoomPaneGroup, first).unwrap());
        let group = ws.snapshot(win).unwrap().tabs[0].zoomed_split;
        assert!(group.is_some());

        assert!(ws.perform(Action::ClosePane, second).unwrap());
        assert_eq!(ws.snapshot(win).unwrap().tabs[0].zoomed_split, None);
        assert!(ws.perform(Action::UndoClose, first).unwrap());
        let tab = &ws.snapshot(win).unwrap().tabs[0];
        assert_eq!(tab.zoomed_split, group);
        assert_eq!(tab.focused, second);
    }

    #[test]
    fn undo_close_restores_split_pane_with_live_session() {
        let (mut ws, _) = test_workspace(10);
        let win = ws.open_window(None).unwrap();
        let left = ws.focused_pane(win).unwrap();
        assert!(!ws.can_undo_close());
        let info = ws.action_info(Action::UndoClose, left);
        assert!(!info.enabled);
        assert_eq!(info.unavailable, Some(Unavailable::NothingToUndo));

        assert!(ws.perform(Action::Split(Direction::Right), left).unwrap());
        let right = ws.focused_pane(win).unwrap();
        let pid = ws.session(right).unwrap().child_pid();
        assert!(pid > 0);
        ws.poll_events();

        // Close right pane via user action: it disappears from layout, stays alive for undo.
        assert!(ws.perform(Action::ClosePane, right).unwrap());
        assert!(ws.session(right).is_none());
        assert_eq!(ws.snapshot(win).unwrap().tabs[0].nodes.len(), 1);
        assert!(ws.can_undo_close());
        assert!(ws.action_info(Action::UndoClose, left).enabled);

        // Undo brings back the exact pane, split layout and still-running process.
        assert!(ws.perform(Action::UndoClose, left).unwrap());
        assert!(!ws.can_undo_close());
        assert_eq!(ws.focused_pane(win), Some(right));
        assert_eq!(ws.session(right).unwrap().child_pid(), pid);
        assert!(ws.session(right).unwrap().exit_status().is_none());
        assert_eq!(ws.snapshot(win).unwrap().tabs[0].nodes.len(), 3);
    }

    #[test]
    fn undo_close_restores_multi_pane_tab_and_custom_title() {
        let (mut ws, _) = test_workspace(10);
        let win = ws.open_window(None).unwrap();
        let tab1_pane = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::NewTab, tab1_pane).unwrap());
        let tab2_a = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::Split(Direction::Down), tab2_a).unwrap());
        let tab2_b = ws.focused_pane(win).unwrap();
        let tab2_id = ws.snapshot(win).unwrap().tabs[1].id;
        assert!(ws.set_tab_title(tab2_id, Some("logs".into())));
        let pid_a = ws.session(tab2_a).unwrap().child_pid();
        let pid_b = ws.session(tab2_b).unwrap().child_pid();

        // Closing the tab closes both panes atomically as one undo entry.
        assert!(ws.perform(Action::CloseTab, tab2_b).unwrap());
        assert_eq!(ws.snapshot(win).unwrap().tabs.len(), 1);
        assert!(ws.session(tab2_a).is_none());
        assert!(ws.session(tab2_b).is_none());

        // One UndoClose restores the entire tab, its split, both live sessions and its title.
        assert!(ws.perform(Action::UndoClose, tab1_pane).unwrap());
        let snap = ws.snapshot(win).unwrap();
        assert_eq!(snap.tabs.len(), 2);
        assert_eq!(snap.active_tab, 1);
        assert_eq!(snap.tabs[1].id, tab2_id);
        assert_eq!(snap.tabs[1].title, "logs");
        assert_eq!(snap.tabs[1].nodes.len(), 3);
        assert_eq!(ws.session(tab2_a).unwrap().child_pid(), pid_a);
        assert_eq!(ws.session(tab2_b).unwrap().child_pid(), pid_b);
    }

    #[test]
    fn undo_close_restores_pinned_pane_and_promoted_dock() {
        let (mut ws, _) = test_workspace(10);
        let win = ws.open_window(None).unwrap();
        let pinned_pane = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::PinPane, pinned_pane).unwrap());
        assert_eq!(ws.pinned_panes(win), vec![pinned_pane]);
        let tab_pane = ws.snapshot(win).unwrap().tabs[0]
            .nodes
            .iter()
            .find_map(|n| match n.kind {
                crate::layout::LayoutNodeKind::Pane(p) if p != pinned_pane => Some(p),
                _ => None,
            })
            .expect("replacement tab pane");

        // Close the pinned pane, then undo it back into the dock.
        assert!(ws.perform(Action::ClosePane, pinned_pane).unwrap());
        assert!(ws.pinned_panes(win).is_empty());
        assert!(ws.perform(Action::UndoClose, tab_pane).unwrap());
        assert_eq!(ws.pinned_panes(win), vec![pinned_pane]);
        assert_eq!(ws.focused_pane(win), Some(pinned_pane));

        // Close the only tab (promoting the pinned pane to a tab), then undo restores both.
        assert!(ws.perform(Action::CloseTab, tab_pane).unwrap());
        assert!(ws.pinned_panes(win).is_empty());
        assert_eq!(ws.snapshot(win).unwrap().tabs.len(), 1);
        assert!(ws.perform(Action::UndoClose, pinned_pane).unwrap());
        assert_eq!(ws.pinned_panes(win), vec![pinned_pane]);
        assert_eq!(ws.snapshot(win).unwrap().tabs.len(), 1);
        assert_eq!(ws.focused_pane(win), Some(tab_pane));
    }

    #[test]
    fn undo_close_restores_window_and_remaps_earlier_tab_undo() {
        let (mut ws, _) = test_workspace(10);
        let win = ws.open_window(None).unwrap();
        let pane1 = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::NewTab, pane1).unwrap());
        let pane2 = ws.focused_pane(win).unwrap();
        ws.poll_events();

        // Close tab 2, then close the whole window.
        assert!(ws.perform(Action::CloseTab, pane2).unwrap());
        assert!(ws.perform(Action::CloseWindow, pane1).unwrap());
        assert!(ws.windows().is_empty());
        ws.poll_events();

        // Undo works even with no open window (target PaneId 0, as on macOS).
        assert!(ws.perform(Action::UndoClose, PaneId::from_raw(0)).unwrap());
        let windows = ws.windows();
        assert_eq!(windows.len(), 1);
        let restored_win = windows[0];
        assert_ne!(restored_win, win, "fresh WindowId avoids native collisions");
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::WindowOpened(restored_win)));
        assert!(events.contains(&WorkspaceEvent::ActivateWindow(restored_win)));
        assert_eq!(ws.snapshot(restored_win).unwrap().tabs.len(), 1);

        // Second undo puts the earlier closed tab back into the restored window.
        assert!(ws.perform(Action::UndoClose, pane1).unwrap());
        assert_eq!(ws.windows().len(), 1);
        assert_eq!(ws.snapshot(restored_win).unwrap().tabs.len(), 2);
        assert_eq!(ws.focused_pane(restored_win), Some(pane2));
    }

    #[test]
    fn undo_close_expires_and_closes_session_via_timer() {
        let (mut ws, signal) = test_workspace(10);
        ws.set_undo_timeout_for_test(Some(Duration::from_millis(80)));
        let win = ws.open_window(None).unwrap();
        let left = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::Split(Direction::Right), left).unwrap());
        let right = ws.focused_pane(win).unwrap();
        let handle = ws.session_handle(right).unwrap();
        ws.poll_events();

        let seen = signal.count();
        assert!(ws.perform(Action::ClosePane, right).unwrap());
        assert!(ws.can_undo_close());

        // Wait for the background timer thread to wake the workspace after 80 ms.
        let deadline = Instant::now() + Duration::from_secs(5);
        while ws.can_undo_close() {
            let count = signal.count();
            ws.poll_events();
            if !ws.can_undo_close() {
                break;
            }
            if count == seen {
                signal.wait_past(count, deadline);
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        ws.poll_events();
        assert!(!ws.can_undo_close());
        assert!(!ws.undo_close());

        // The expired session was closed and its child exited.
        let exit_deadline = Instant::now() + Duration::from_secs(5);
        while handle.exit_status().is_none() {
            assert!(
                Instant::now() < exit_deadline,
                "expired undo session did not exit"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn undo_close_disabled_when_timeout_is_zero() {
        let (mut ws, _) = test_workspace(0);
        let win = ws.open_window(None).unwrap();
        let left = ws.focused_pane(win).unwrap();
        assert!(ws.perform(Action::Split(Direction::Right), left).unwrap());
        let right = ws.focused_pane(win).unwrap();
        let handle = ws.session_handle(right).unwrap();

        assert!(ws.perform(Action::ClosePane, right).unwrap());
        assert!(!ws.can_undo_close());
        assert!(!ws.undo_close());

        let deadline = Instant::now() + Duration::from_secs(5);
        while handle.exit_status().is_none() {
            assert!(
                Instant::now() < deadline,
                "session did not close immediately when undo_close_seconds = 0"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
