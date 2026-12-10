//! The spaces of a window: the level between a window and its tabs (ADR 0030). A space owns
//! its tabs ([`crate::layout::Space`]), and a window shows the tabs of its active space.
//! [`Workspace::snapshot`] reads those tabs; [`Workspace::spaces`] reads all spaces.
//!
//! Each window has one space until an action makes a second one.

use super::Workspace;
use crate::layout::{SpaceId, TabSnapshot, WindowId};

/// All spaces of a window as plain data, with the tabs that the window does not show
/// ([`Workspace::spaces`]).
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpaces {
    pub id: WindowId,
    /// The index of the space on screen: [`crate::WindowSnapshot`] has its tabs.
    pub active_space: usize,
    pub spaces: Vec<SpaceSnapshot>,
}

/// A space as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceSnapshot {
    pub id: SpaceId,
    /// The name for people ([`Workspace::space_name`]).
    pub name: String,
    /// The name that the user gave; without it, `name` follows the directory of the first
    /// tab.
    pub custom_name: Option<String>,
    /// The index of its active tab in `tabs`.
    pub active_tab: usize,
    pub tabs: Vec<TabSnapshot>,
}

impl Workspace {
    /// The frontend shows the spaces of a window: it has a control that selects a space.
    /// Call it one time at start, before a restore. Without it, a restore puts all tabs of
    /// a window into one space ([`Workspace::restore_session`]), because the tabs of a
    /// space that is not on screen would have no tab button.
    pub fn set_shows_spaces(&mut self, shows: bool) {
        self.shows_spaces = shows;
    }

    /// All spaces of a window with their tabs, in the order of the spaces. The palette,
    /// the activity list and scripting read it: they name tabs that the window does not
    /// show. A frontend that shows only tabs reads [`Workspace::snapshot`].
    pub fn spaces(&self, window: WindowId) -> Option<WindowSpaces> {
        let w = self.window(window)?;
        let spaces = w.layout.spaces().iter().enumerate();
        Some(WindowSpaces {
            id: w.id,
            active_space: w.layout.active_space_index(),
            spaces: spaces
                .map(|(index, space)| SpaceSnapshot {
                    id: space.id(),
                    name: self.name_of_space(space, index),
                    custom_name: space.name.clone(),
                    active_tab: space.active_index(),
                    tabs: self.tab_snapshots(w, index),
                })
                .collect(),
        })
    }
}

/// Space changes for tests: no action makes or selects a space yet.
#[cfg(all(test, unix))]
impl Workspace {
    /// Move the tabs of the active space of `window` from index `from` on into a new space
    /// after the other spaces. The space on screen stays.
    pub(crate) fn split_off_space(&mut self, window: WindowId, from: usize) -> SpaceId {
        let mut id = None;
        self.change_layout(window, |layout| {
            let mut tabs = Vec::new();
            while let Some(tab) = layout.take_tab(from) {
                tabs.push(tab);
            }
            let space = crate::layout::Space::from_tabs(tabs, 0).expect("tabs to move");
            id = Some(space.id());
            layout.insert_space(usize::MAX, space);
            true
        });
        id.expect("the window is open")
    }

    pub(crate) fn show_space(&mut self, window: WindowId, index: usize) -> bool {
        self.change_layout(window, |layout| layout.select_space(index))
    }

    pub(crate) fn name_space(&mut self, window: WindowId, index: usize, name: &str) {
        self.change_layout(window, |layout| {
            let space = layout.space_mut(index).expect("the space");
            space.name = Some(name.to_owned());
            true
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::action::{Action, Direction};
    use crate::config::Config;
    use crate::layout::{LayoutNodeKind, PaneId, Rect};
    use crate::workspace::{Broadcast, WorkspaceEvent};

    fn workspace_with(undo_seconds: u32) -> Workspace {
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.window.undo_close_seconds = undo_seconds;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (ws, problems) = Workspace::new(config, Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        ws
    }

    fn workspace() -> Workspace {
        workspace_with(10)
    }

    /// A window with two spaces: the tabs of `a` and `b` in the first (on screen, `b`
    /// selected) and the tab of `c` in the second.
    fn two_spaces(ws: &mut Workspace) -> (WindowId, [PaneId; 3]) {
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, b).unwrap());
        let c = ws.focused_pane(window).unwrap();
        ws.split_off_space(window, 2);
        ws.poll_events();
        (window, [a, b, c])
    }

    fn panes(tabs: &[TabSnapshot]) -> Vec<Vec<PaneId>> {
        let panes = |tab: &TabSnapshot| {
            let nodes = tab.nodes.iter();
            nodes
                .filter_map(|node| match node.kind {
                    LayoutNodeKind::Pane(pane) => Some(pane),
                    LayoutNodeKind::Split { .. } => None,
                })
                .collect()
        };
        tabs.iter().map(panes).collect()
    }

    /// The panes of each tab of each space of `window`.
    fn space_panes(ws: &Workspace, window: WindowId) -> Vec<Vec<Vec<PaneId>>> {
        let all = ws.spaces(window).unwrap();
        all.spaces.iter().map(|space| panes(&space.tabs)).collect()
    }

    fn active_space(ws: &Workspace, window: WindowId) -> usize {
        ws.spaces(window).unwrap().active_space
    }

    #[test]
    fn a_new_window_has_one_space() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let all = ws.spaces(window).unwrap();
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(all.id, window);
        assert_eq!(all.active_space, 0);
        assert_eq!(all.spaces.len(), 1);
        assert_eq!(all.spaces[0].custom_name, None);
        assert_eq!(all.spaces[0].tabs, snapshot.tabs);
        assert_eq!(all.spaces[0].active_tab, snapshot.active_tab);
    }

    #[test]
    fn the_snapshot_has_the_tabs_of_the_space_on_screen() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(panes(&snapshot.tabs), [[a], [b]]);
        assert_eq!(snapshot.active_tab, 1);
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.active_space, 0);
        assert_eq!(all.spaces[0].tabs, snapshot.tabs);
        assert_eq!(all.spaces[0].active_tab, 1);
        assert_eq!(panes(&all.spaces[1].tabs), [[c]]);
        assert_ne!(all.spaces[0].id, all.spaces[1].id);

        assert!(ws.show_space(window, 1));
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(panes(&snapshot.tabs), [[c]]);
        assert_eq!(snapshot.active_tab, 0);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn a_pane_of_a_space_that_does_not_show_is_not_in_view() {
        let mut ws = workspace();
        let (window, [_, b, c]) = two_spaces(&mut ws);
        assert!(ws.pane_in_view(b));
        assert!(
            !ws.pane_in_view(c),
            "the active tab of a space that does not show"
        );
        let id = ws.register_notification(c).unwrap();
        ws.poll_events();

        // To focus the pane shows its space: the pane comes into view.
        assert!(ws.focus_pane(c));
        assert_eq!(active_space(&ws, window), 1);
        assert!(ws.pane_in_view(c));
        assert!(!ws.pane_in_view(b));
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::WithdrawNotifications(vec![id])));
    }

    #[test]
    fn a_tab_of_another_space_is_found_by_its_id_and_by_its_pane() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let tab = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(ws.set_tab_title(tab, Some("logs".to_owned())));
        assert_eq!(ws.spaces(window).unwrap().spaces[1].tabs[0].title, "logs");
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert_eq!(
            ws.layout_rects(tab, area, 0.0, 24.0).unwrap().panes.len(),
            1
        );

        // An action on a pane of that space changes its tab, not the tab on screen.
        assert!(ws.perform(Action::Split(Direction::Right), c).unwrap());
        let all = space_panes(&ws, window);
        let d = all[1][0][1];
        assert_eq!(all, [vec![vec![a], vec![b]], vec![vec![c, d]]]);
        assert!(ws.perform(Action::ToggleZoom, c).unwrap());
        assert!(ws.spaces(window).unwrap().spaces[1].tabs[0].zoomed);
        assert!(!ws.snapshot(window).unwrap().tabs[1].zoomed);
        assert_eq!(active_space(&ws, window), 0);
        assert_eq!(ws.focused_pane(window), Some(b));

        // To select the tab shows its space.
        assert!(ws.select_tab(window, tab));
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn a_new_tab_opens_in_the_space_of_its_pane() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        // From a pane of a space that does not show (a script): the space stays hidden.
        assert!(ws.perform(Action::NewTab, c).unwrap());
        let all = ws.spaces(window).unwrap();
        let d = panes(&all.spaces[1].tabs)[1][0];
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c], vec![d]]]
        );
        assert_eq!(
            all.spaces[1].active_tab, 1,
            "the new tab is the active tab of its space"
        );
        assert_eq!(all.active_space, 0);
        assert_eq!(ws.focused_pane(window), Some(b));

        assert!(ws.perform(Action::NewTabAtStart, b).unwrap());
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.spaces[0].tabs.len(), 3);
        assert_eq!(all.spaces[0].active_tab, 0);
        assert_eq!(all.spaces[1].tabs.len(), 2);
    }

    #[test]
    fn the_last_tab_of_a_space_closes_the_space() {
        let mut ws = workspace_with(0);
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::CloseTab, c).unwrap());
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert!(ws.session(c).is_none());
        assert_eq!(ws.focused_pane(window), Some(b));
        // The last tab of the last space closes the window.
        assert!(ws.perform(Action::CloseTab, a).unwrap());
        assert!(ws.perform(Action::CloseTab, b).unwrap());
        assert!(ws.windows().is_empty());
    }

    #[test]
    fn undo_close_puts_a_tab_back_into_its_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        let id = ws.spaces(window).unwrap().spaces[1].id;

        // The space closed with its last tab: it comes back with its id and its name.
        assert!(ws.perform(Action::CloseTab, c).unwrap());
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 1);
        assert!(ws.undo_close());
        let all = ws.spaces(window).unwrap();
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(all.spaces[1].id, id);
        assert_eq!(all.spaces[1].custom_name.as_deref(), Some("logs"));
        assert_eq!(all.active_space, 1, "the tab that came back shows");
        assert_eq!(ws.focused_pane(window), Some(c));

        // A tab of a space that stayed open goes back to its index in that space.
        assert!(ws.perform(Action::CloseTab, a).unwrap());
        assert_eq!(space_panes(&ws, window), [vec![vec![b]], vec![vec![c]]]);
        assert!(ws.undo_close());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(active_space(&ws, window), 0);
        assert_eq!(ws.focused_pane(window), Some(a));
    }

    #[test]
    fn undo_close_puts_a_pane_back_into_its_tab_in_another_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::Split(Direction::Right), c).unwrap());
        let d = space_panes(&ws, window)[1][0][1];
        assert!(ws.perform(Action::ClosePane, d).unwrap());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(active_space(&ws, window), 0);

        assert!(ws.undo_close());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c, d]]]
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(d));
    }

    #[test]
    fn the_window_group_of_broadcast_has_the_panes_of_all_spaces() {
        let mut ws = workspace();
        let (window, [a, _, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::BroadcastWindow, a).unwrap());
        assert!(ws.is_broadcasting(c));
        assert_eq!(ws.broadcast_peers(a).len(), 2);
        assert_eq!(ws.broadcast_peers(c).len(), 2);

        // A group of tabs keeps a tab of a space that does not show.
        let tab = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(ws.set_broadcast(window, Some(Broadcast::tab(tab))));
        assert!(ws.perform(Action::NewTab, a).unwrap());
        assert_eq!(ws.broadcast(window), Some(&Broadcast::tab(tab)));
        assert!(ws.is_broadcasting(c));
        assert!(!ws.is_broadcasting(a));
    }

    /// The stand-in for `tmux -CC` of `tests/tmux.rs`, with what these tests need: one
    /// window `@1`, and one more window for each `new-window`. The key `1` in the pane `%1`
    /// makes `@2` the current window of the session, and the key `2` makes `%1` the active
    /// pane of `@1`, as another client of the session can do.
    const FAKE_TMUX: &str = r#"
stty raw -echo
printf '\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'
n=1
reply() { printf '%%begin 1 %d 1\n' "$n"; if [ -n "$1" ]; then printf '%s\n' "$1"; fi; printf '%%end 1 %d 1\n' "$n"; }
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    "display-message -p '#{version}'") reply 3.4 ;;
    list-windows*) reply '@1 1 b25d,40x10,0,0,1 b25d,40x10,0,0,1 0 first' ;;
    "display-message -p -t @"*) w=${line#*-t @}; w=${w%% *}; reply "@$w 0 b25d,40x10,0,0,$w b25d,40x10,0,0,$w 0 win$w" ;;
    "display-message -p -t %"*) reply '%0 6 1 0 0 9 0 0 1 0 0 0 0 0' ;;
    capture-pane*) reply 'hello' ;;
    new-window) reply ''; printf '%%window-add @2\n' ;;
    "send-keys -H -t %1 31") reply ''; printf '%%session-window-changed $0 @2\n' ;;
    "send-keys -H -t %1 32") reply ''; printf '%%window-pane-changed @1 %%1\n' ;;
    *) reply '' ;;
  esac
done
"#;

    /// A window with the two tabs of a tmux client in its first space, and a tab of kukka
    /// (the gateway pane) in its second space, which is on screen.
    struct TmuxInAHiddenSpace {
        ws: Workspace,
        woken: mpsc::Receiver<()>,
        window: WindowId,
        tmux_pane: PaneId,
        gateway: PaneId,
    }

    impl TmuxInAHiddenSpace {
        fn new() -> Self {
            let mut config = Config::default();
            config.terminal.command = vec!["/bin/sh".into(), "-c".into(), FAKE_TMUX.into()];
            let (wake, woken) = mpsc::channel();
            let (mut ws, _) = Workspace::new(
                config,
                Arc::new(move |_| {
                    let _ = wake.send(());
                }),
            );
            let gateway_window = ws.open_window(None).unwrap();
            let gateway = ws.focused_pane(gateway_window).unwrap();
            let window = WindowId::from_raw(0);
            let mut tmux = Self {
                ws,
                woken,
                window,
                tmux_pane: gateway,
                gateway,
            };
            tmux.wait("the tmux window", &|ws| ws.windows().len() == 2);
            let ws = &mut tmux.ws;
            let window = ws.windows()[1];
            let tmux_pane = ws.focused_pane(window).unwrap();

            // The window of tmux gets a second space with a tab of kukka, and shows it.
            let local = ws.snapshot(gateway_window).unwrap().tabs[0].id;
            assert_eq!(ws.move_tab_to(local, Some(window), 1), Some(window));
            ws.split_off_space(window, 1);
            assert!(ws.show_space(window, 1));
            assert_eq!(space_panes(ws, window), [[[tmux_pane]], [[gateway]]]);

            assert!(ws.perform(Action::NewTab, tmux_pane).unwrap());
            (tmux.window, tmux.tmux_pane) = (window, tmux_pane);
            tmux.wait("the second tmux window", &|ws| {
                ws.spaces(window).unwrap().spaces[0].tabs.len() == 2
            });
            tmux
        }

        fn wait(&mut self, what: &str, done: &dyn Fn(&Workspace) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.ws.poll_events();
                if done(&self.ws) {
                    return;
                }
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                let _ = self.woken.recv_timeout(Duration::from_millis(50));
            }
        }

        /// Type `key` in the first tmux pane, and wait until the first space has the
        /// active tab `active_tab`.
        fn key(&mut self, key: &str, active_tab: usize) {
            self.ws
                .session(self.tmux_pane)
                .unwrap()
                .write(key.as_bytes());
            let window = self.window;
            self.wait(
                &format!("the tab {active_tab} after the key {key}"),
                &|ws| ws.spaces(window).unwrap().spaces[0].active_tab == active_tab,
            );
        }
    }

    #[test]
    fn a_new_tmux_window_opens_in_the_space_of_the_other_tabs_of_its_client() {
        let TmuxInAHiddenSpace {
            ws,
            window,
            gateway,
            ..
        } = TmuxInAHiddenSpace::new();
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.spaces[0].tabs[1].title, "win2");
        assert_eq!(panes(&all.spaces[1].tabs), [[gateway]]);
        assert_eq!(all.active_space, 1, "the space on screen stays");
        assert_eq!(ws.focused_pane(window), Some(gateway));
    }

    #[test]
    fn a_tmux_event_does_not_show_a_space_that_is_not_on_screen() {
        let mut tmux = TmuxInAHiddenSpace::new();
        let (window, gateway) = (tmux.window, tmux.gateway);
        assert_eq!(tmux.ws.spaces(window).unwrap().spaces[0].active_tab, 0);
        // tmux makes its second window the current one: the tab is the active tab of its
        // space, and the user stays where they type.
        tmux.key("1", 1);
        assert_eq!(active_space(&tmux.ws, window), 1);
        assert_eq!(tmux.ws.focused_pane(window), Some(gateway));
        // tmux makes the pane of its first window the active one: the same rule.
        tmux.key("2", 0);
        assert_eq!(active_space(&tmux.ws, window), 1);
        assert_eq!(tmux.ws.focused_pane(window), Some(gateway));

        // In the space on screen, the two events select the tab, as before.
        assert!(tmux.ws.show_space(window, 0));
        tmux.key("1", 1);
        assert_eq!(active_space(&tmux.ws, window), 0);
        assert_ne!(tmux.ws.focused_pane(window), Some(tmux.tmux_pane));
        tmux.key("2", 0);
        assert_eq!(tmux.ws.focused_pane(window), Some(tmux.tmux_pane));
    }

    fn report(ws: &Workspace, pane: PaneId, state: &str) {
        let sink = ws.session(pane).unwrap().output_sink();
        sink.feed(format!("\x1b]7501;state={state}\x07").as_bytes());
    }

    /// The subtitles of the tab rows of the palette, without the directory.
    fn tab_places(ws: &Workspace) -> Vec<String> {
        let items = ws.palette_items("").into_iter();
        let tabs = items.filter(|item| item.kind == crate::PaletteKind::Tab);
        tabs.map(|item| item.subtitle.split(" - ").next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_palette_has_the_tabs_of_all_spaces_and_names_their_space() {
        let mut ws = workspace();
        let (window, [_, _, c]) = two_spaces(&mut ws);
        ws.name_space(window, 0, "kukka");
        ws.name_space(window, 1, "logs");
        // The tab number is the number in its space.
        assert_eq!(
            tab_places(&ws),
            ["Tab 1 of kukka", "Tab 2 of kukka", "Tab 1 of logs"]
        );
        let other = ws.open_window(None).unwrap();
        ws.set_window_focused(window, true);
        assert_eq!(
            tab_places(&ws),
            [
                "Tab 1 of kukka in window 1",
                "Tab 2 of kukka in window 1",
                "Tab 1 of logs in window 1",
                "Tab 1 in window 2"
            ]
        );
        assert_ne!(other, window);

        // A tab row of a space that does not show goes to its space.
        let hidden = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(
            ws.run_palette_item(&format!("tab:{}", hidden.get()))
                .unwrap()
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn the_activity_list_names_the_space_of_a_pane() {
        let mut ws = workspace();
        let (window, [a, _, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        let all = ws.spaces(window).unwrap();
        report(&ws, a, "blocked");
        report(&ws, c, "error");
        ws.poll_events();
        let entries = ws.activity();
        let found: Vec<_> = entries
            .iter()
            .map(|entry| (entry.pane, entry.space, entry.place.as_str()))
            .collect();
        let first = format!("Tab 1 of {}", all.spaces[0].name);
        assert_eq!(
            found,
            [
                (a, Some(all.spaces[0].id), first.as_str()),
                (c, Some(all.spaces[1].id), "Tab 1 of logs")
            ]
        );
        assert!(ws.activity_items("")[1].subtitle.contains("Tab 1 of logs"));

        // With one space the text does not name it; a pinned pane has no space.
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::PinPane, b).unwrap());
        let space = ws.spaces(window).unwrap().spaces[0].id;
        report(&ws, a, "blocked");
        report(&ws, b, "error");
        ws.poll_events();
        let entries = ws.activity();
        let found: Vec<_> = entries
            .iter()
            .map(|entry| (entry.pane, entry.space, entry.place.as_str()))
            .collect();
        assert_eq!(found, [(a, Some(space), "Tab 1"), (b, None, "Pinned")]);
    }
}
