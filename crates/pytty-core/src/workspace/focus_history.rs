//! The panes that had the keyboard focus, in all windows of the app (the hotkey window too).
//! `focus_last_pane` goes back to the pane before the current one; a second use comes back,
//! so the action changes between two panes.
//!
//! A pane goes into the history when it gets the keyboard focus by any path: a key, a click,
//! `pytty focus --pane`, the activity list or the activation of its window. The core sees
//! all of them in `sync_focus` and `set_window_focused`. A closed pane leaves the history,
//! also a pane that waits for Undo Close: when the undo brings it back, it gets the focus
//! and goes in again.
//!
//! The pane that the activation of a window records is provisional. A click that
//! activates a window comes after the activation, so the window first reports the pane
//! that it showed as focused, then the clicked pane gets the focus. The next focus change
//! in that window replaces the provisional entry, unless a key press or a click went to
//! the pane first.

use super::Workspace;
use crate::layout::PaneId;

/// The number of panes the history keeps. Each pane is in it once.
const MAX_ENTRIES: usize = 16;

#[derive(Default)]
pub(super) struct FocusHistory {
    /// Oldest first; the last one has the focus now (or had it last).
    panes: Vec<PaneId>,
    /// While set, focus changes do not go in ([`Workspace::set_focus_history_paused`]).
    paused: bool,
    /// The last entry, when the activation of its window recorded it and no key press or
    /// click went to it since.
    provisional: Option<PaneId>,
}

impl FocusHistory {
    fn record(&mut self, pane: PaneId) {
        if self.paused {
            return;
        }
        self.panes.retain(|&p| p != pane);
        self.panes.push(pane);
        if self.panes.len() > MAX_ENTRIES {
            self.panes.remove(0);
        }
    }

    fn forget(&mut self, pane: PaneId) {
        self.panes.retain(|&p| p != pane);
        if self.provisional == Some(pane) {
            self.provisional = None;
        }
    }

    /// The most recent pane that is not `current`.
    fn before(&self, current: PaneId) -> Option<PaneId> {
        self.panes.iter().rev().copied().find(|&p| p != current)
    }
}

impl Workspace {
    /// `pane` got the keyboard focus in its window. It replaces a provisional entry of the
    /// same window.
    pub(super) fn record_focus(&mut self, pane: PaneId) {
        if self.focus_history.paused {
            return;
        }
        if let Some(shown) = self.focus_history.provisional.take()
            && shown != pane
            && self.window_of(shown) == self.window_of(pane)
        {
            self.focus_history.forget(shown);
        }
        self.focus_history.record(pane);
    }

    /// The window of `pane` got the keyboard focus: `pane` goes in, provisional. A report
    /// for the pane that is the last entry changes nothing (macOS reports the focus of the
    /// window again at a change of the layout).
    pub(super) fn record_window_focus(&mut self, pane: PaneId) {
        let history = &mut self.focus_history;
        if history.paused || history.panes.last() == Some(&pane) {
            return;
        }
        history.record(pane);
        history.provisional = Some(pane);
    }

    /// A key press or a click went to `pane`: an entry of `pane` is no longer provisional.
    pub(super) fn confirm_focus(&mut self, pane: PaneId) {
        if self.focus_history.provisional == Some(pane) {
            self.focus_history.provisional = None;
        }
    }

    /// While navigation mode moves the focus through panes that the user only passes.
    pub(super) fn focus_history_paused(&self) -> bool {
        self.focus_history.paused
    }

    /// `pane` closed, or waits for Undo Close.
    pub(super) fn forget_focus(&mut self, pane: PaneId) {
        self.focus_history.forget(pane);
    }

    /// The pane that had the keyboard focus before `current`, in any tab and window: where
    /// `focus_last_pane` goes. `None` when no other open pane had the focus.
    pub fn last_pane(&self, current: PaneId) -> Option<PaneId> {
        self.focus_history.before(current)
    }

    /// Stop or start the recording of focus changes, for a mode that moves the focus
    /// through panes that the user only passes (navigation mode with a terminal area that
    /// follows the selection). The end of the pause records the pane that has the keyboard
    /// focus then, so only the pane where the mode ends goes in. The user also sees the
    /// result only of that pane ([`Workspace::see_result`]), and not a result that came while
    /// the user was in the pane: the mode started there, and the user did not leave it. When the mode ends in another
    /// window, give the first pane of the old window the focus again before the end of the
    /// pause: the old window keeps the keyboard focus until the other window comes to the
    /// front (navigation mode does this).
    pub fn set_focus_history_paused(&mut self, paused: bool) {
        self.focus_history.paused = paused;
        if !paused {
            for pane in self.keyboard_focus(&self.all_windows()) {
                self.record_focus(pane);
                if !self.done_in_focus(pane) {
                    self.see_result(pane);
                }
            }
        }
    }

    /// `focus_last_pane` on `current`. A pane in another window gets the focus as with
    /// `pytty focus --pane`: its window comes to the front ([`Workspace::activate_pane`]).
    pub(super) fn focus_last_pane(&mut self, current: PaneId) -> bool {
        let Some(pane) = self.last_pane(current) else {
            return false;
        };
        if self.window_of(pane) == self.window_of(current) {
            self.focus_pane(pane)
        } else {
            self.activate_pane(pane)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_keeps_each_pane_once_and_a_bounded_number() {
        let mut history = FocusHistory::default();
        let pane = PaneId::from_raw;
        history.record(pane(1));
        history.record(pane(2));
        history.record(pane(1));
        assert_eq!(history.panes, [pane(2), pane(1)]);
        assert_eq!(history.before(pane(1)), Some(pane(2)));
        for n in 3..=40 {
            history.record(pane(n));
        }
        assert_eq!(history.panes.len(), MAX_ENTRIES);
        assert_eq!(
            history.panes.first(),
            Some(&pane(40 - MAX_ENTRIES as u64 + 1))
        );
        history.forget(pane(39));
        assert_eq!(history.before(pane(40)), Some(pane(38)));
    }
}

#[cfg(all(test, unix))]
mod workspace_tests {
    use crate::action::{Action, Direction};
    use crate::config::Config;
    use crate::layout::{PaneId, WindowId};
    use crate::workspace::{Notifier, Unavailable, Workspace, WorkspaceEvent};
    use pytty_vt::{KeyCode, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent};
    use std::sync::Arc;

    fn workspace() -> Workspace {
        let notifier: Notifier = Arc::new(|_| {});
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.window.undo_close_seconds = 10;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (ws, warnings) = Workspace::new(config, notifier);
        assert!(warnings.is_empty(), "{warnings:?}");
        ws
    }

    fn split(ws: &mut Workspace, pane: PaneId) -> PaneId {
        assert!(ws.perform(Action::Split(Direction::Right), pane).unwrap());
        let window = ws.window_of(pane).unwrap();
        ws.focused_pane(window).unwrap()
    }

    fn last_pane(ws: &mut Workspace, current: PaneId) -> bool {
        ws.perform(Action::FocusLastPane, current).unwrap()
    }

    /// The frontend moves the keyboard focus from window `from` to window `to`.
    fn move_window_focus(ws: &mut Workspace, from: WindowId, to: WindowId) {
        ws.set_window_focused(from, false);
        ws.set_window_focused(to, true);
    }

    #[test]
    fn last_pane_changes_between_two_panes() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let left = ws.focused_pane(window).unwrap();
        let right = split(&mut ws, left);

        assert!(last_pane(&mut ws, right));
        assert_eq!(ws.focused_pane(window), Some(left));
        assert!(last_pane(&mut ws, left));
        assert_eq!(ws.focused_pane(window), Some(right));
        assert!(last_pane(&mut ws, right));
        assert_eq!(ws.focused_pane(window), Some(left));
    }

    #[test]
    fn last_pane_goes_to_another_tab() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();

        assert!(last_pane(&mut ws, second));
        assert_eq!(ws.focused_pane(window), Some(first));
        assert_eq!(ws.snapshot(window).unwrap().active_tab, 0);
    }

    #[test]
    fn last_pane_skips_a_closed_pane() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let b = split(&mut ws, a);
        let c = split(&mut ws, b);

        ws.close_pane(b);
        assert_eq!(ws.focused_pane(window), Some(c));
        assert_eq!(ws.last_pane(c), Some(a));
        assert!(last_pane(&mut ws, c));
        assert_eq!(ws.focused_pane(window), Some(a));
    }

    #[test]
    fn without_a_previous_pane_the_action_tells_why() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let only = ws.focused_pane(window).unwrap();

        let info = ws.action_info(Action::FocusLastPane, only);
        assert!(!info.enabled);
        assert_eq!(info.unavailable, Some(Unavailable::NoLastPane));
        assert!(!last_pane(&mut ws, only));

        let other = split(&mut ws, only);
        assert!(ws.action_info(Action::FocusLastPane, other).enabled);
    }

    #[test]
    fn last_pane_in_another_window_activates_that_window() {
        let mut ws = workspace();
        let first_window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(first_window).unwrap();
        let second_window = ws.open_window(None).unwrap();
        let b = ws.focused_pane(second_window).unwrap();
        ws.set_window_focused(first_window, false);
        ws.poll_events();

        assert!(last_pane(&mut ws, b));
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::ActivateWindow(first_window))
        );
        // The frontend brings the window to the front: its pane goes in.
        move_window_focus(&mut ws, second_window, first_window);
        assert_eq!(ws.last_pane(a), Some(b));

        assert!(last_pane(&mut ws, a));
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::ActivateWindow(second_window))
        );
    }

    #[test]
    fn last_pane_goes_to_the_hotkey_window() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let main = ws.focused_pane(window).unwrap();
        let hotkey = ws.open_hotkey_window().unwrap();
        let quick = ws.focused_pane(hotkey).unwrap();
        // The hotkey window hides; the main window has the focus again.
        move_window_focus(&mut ws, hotkey, window);
        ws.poll_events();

        assert_eq!(ws.last_pane(main), Some(quick));
        assert!(last_pane(&mut ws, main));
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::ActivateWindow(hotkey))
        );
    }

    /// Window A with `a`; window B with `b1` focused and `b2` beside it. A has the focus.
    fn two_windows(ws: &mut Workspace) -> (WindowId, PaneId, WindowId, PaneId, PaneId) {
        let window_a = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window_a).unwrap();
        let window_b = ws.open_window(None).unwrap();
        let b1 = ws.focused_pane(window_b).unwrap();
        let b2 = split(ws, b1);
        assert!(ws.focus_pane(b1));
        move_window_focus(ws, window_b, window_a);
        (window_a, a, window_b, b1, b2)
    }

    #[test]
    fn a_click_that_activates_a_window_records_the_clicked_pane_only() {
        let mut ws = workspace();
        let (window_a, a, window_b, b1, b2) = two_windows(&mut ws);

        // The frontend reports the activation first, then the click on `b2`.
        move_window_focus(&mut ws, window_a, window_b);
        let press = MouseEvent {
            action: MouseAction::Press,
            button: Some(MouseButton::Left),
            mods: Mods::empty(),
            x: 1.0,
            y: 1.0,
        };
        ws.mouse(b2, &press).unwrap();

        assert_eq!(ws.focused_pane(window_b), Some(b2));
        assert_eq!(
            ws.last_pane(b2),
            Some(a),
            "not {b1:?}, which was only shown"
        );
    }

    #[test]
    fn a_key_in_the_pane_of_an_activated_window_records_that_pane() {
        let mut ws = workspace();
        let (window_a, _, window_b, b1, b2) = two_windows(&mut ws);

        // Alt+Tab to window B, then typing in `b1`.
        move_window_focus(&mut ws, window_a, window_b);
        let typed = KeyEvent::text(KeyCode::KeyX, Mods::empty(), "x");
        ws.key(b1, &typed).unwrap();
        // A frontend can report the focus of the window again (macOS does so at a change
        // of the layout): `b1` stays recorded.
        ws.set_window_focused(window_b, true);
        assert!(ws.focus_pane(b2));

        assert_eq!(ws.last_pane(b2), Some(b1));
    }

    #[test]
    fn a_pane_that_undo_close_brings_back_is_the_current_one() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let left = ws.focused_pane(window).unwrap();
        let right = split(&mut ws, left);

        assert!(ws.perform(Action::ClosePane, right).unwrap());
        assert_eq!(ws.focused_pane(window), Some(left));
        assert_eq!(ws.last_pane(left), None, "the closed pane waits for undo");

        assert!(ws.perform(Action::UndoClose, left).unwrap());
        assert_eq!(ws.focused_pane(window), Some(right));
        assert!(last_pane(&mut ws, right));
        assert_eq!(ws.focused_pane(window), Some(left));
    }

    #[test]
    fn a_paused_history_records_only_the_pane_where_the_pause_ends() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let b = split(&mut ws, a);
        let c = split(&mut ws, b);

        ws.set_focus_history_paused(true);
        assert!(ws.focus_pane(a));
        assert!(ws.focus_pane(b));
        ws.set_focus_history_paused(false);

        // `a` was only passed: the pane before `b` is `c`.
        assert_eq!(ws.last_pane(b), Some(c));
        assert!(last_pane(&mut ws, b));
        assert_eq!(ws.focused_pane(window), Some(c));
    }
}
