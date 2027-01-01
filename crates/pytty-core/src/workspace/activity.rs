//! The activity list: each pane that needs the user, failed, finished or works, or that has
//! desktop notifications the user has not seen, in all windows. The palette popup shows it
//! ([`Workspace::activity_items`], `show_activity`), and `pytty activity` prints it
//! ([`Workspace::activity`]).

use std::collections::HashMap;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use pytty_vt::{ProgramState, Progress};

use super::{Workspace, WorkspaceEvent};
use crate::layout::{PaneId, Pinned, SpaceId, TabId, WindowId};
use crate::palette::{self, PaletteItem, PaletteKind};
use crate::session::Event;
use crate::status::{AttentionGroup, PaneStatus};

/// Why a pane is in the activity list. The list shows the groups in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActivityGroup {
    /// A program waits for the user (OSC 7501 `blocked`).
    NeedsYou,
    /// A program failed (`error`), or the pane shows progress in the error state (OSC 9;4).
    Failed,
    /// A program finished, and the user did not go to the pane or act in it after that
    /// (`done`).
    Finished,
    /// A program works (`working`), or the pane shows progress (OSC 9;4).
    Working,
    /// Desktop notifications of the pane are still on the desktop
    /// ([`Workspace::register_notification`]).
    Notifications,
}

impl ActivityGroup {
    /// The group of a pane, `None` when it is not in the list. The first three groups come
    /// from the ranking that `window.tab_order = "attention"` uses. One difference: that
    /// ranking does not use OSC 9;4 progress, but here progress in the error state is
    /// `Failed`, as the tab indicator shows it.
    pub(super) fn of(status: &PaneStatus, notifications: bool) -> Option<Self> {
        let working = status
            .attention()
            .is_some_and(|r| r.state == ProgramState::Working)
            || status.progress.is_some();
        match (status.group(), status.progress) {
            (AttentionGroup::Blocked, _) => Some(Self::NeedsYou),
            (AttentionGroup::Error, _) | (_, Some(Progress::Error(_))) => Some(Self::Failed),
            (AttentionGroup::Done, _) => Some(Self::Finished),
            _ if working => Some(Self::Working),
            _ => notifications.then_some(Self::Notifications),
        }
    }

    /// For scripts: `blocked`, `error`, `done`, `working` or `notifications`.
    pub fn id(self) -> &'static str {
        match self {
            Self::NeedsYou => "blocked",
            Self::Failed => "error",
            Self::Finished => "done",
            Self::Working => "working",
            Self::Notifications => "notifications",
        }
    }

    /// For people: "Needs you", "Failed", "Finished", "Working" or "Notifications".
    pub fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Failed => "Failed",
            Self::Finished => "Finished",
            Self::Working => "Working",
            Self::Notifications => "Notifications",
        }
    }
}

/// One pane of the activity list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    pub pane: PaneId,
    pub window: WindowId,
    /// The tab of the pane; `None` for a pinned pane, which shows in every tab of its window.
    pub tab: Option<TabId>,
    /// The space of the tab; `None` for a pinned pane.
    pub space: Option<SpaceId>,
    pub group: ActivityGroup,
    /// The title of the program's record, else its message, else the title of the pane.
    pub title: String,
    /// Where the pane is, for people: `Tab 3`, `Tab 3 in window 2`, `Pinned`. In a window
    /// with two or more spaces it names the space, and the number of the tab is the number
    /// in its space: `Tab 3 of pytty`, `Tab 3 of pytty in window 2`.
    pub place: String,
    /// The directory of the pane, when its shell reports it (OSC 7).
    pub cwd: Option<PathBuf>,
}

impl ActivityEntry {
    /// The group, the place and the directory, with `~` for the home folder:
    /// `Needs you · Tab 3 · ~/src`.
    pub fn subtitle(&self) -> String {
        let mut subtitle = format!("{} \u{b7} {}", self.group.title(), self.place);
        if let Some(cwd) = &self.cwd {
            let home = etcetera::home_dir().ok();
            subtitle.push_str(&format!(" \u{b7} {}", tilde(cwd, home.as_deref())));
        }
        subtitle
    }
}

/// `path` with `~` for the folder `home`.
fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The title of the row that an empty activity list shows.
const EMPTY: &str = "No pane needs you";

impl Workspace {
    /// The panes of the activity list, in its order: by group ([`ActivityGroup`]); in a
    /// group, window by window, the spaces of a window in their order, the tabs of a space
    /// in the order of the tab bar, the panes of a tab in layout order, and the pinned
    /// panes of a window after its tabs.
    pub fn activity(&self) -> Vec<ActivityEntry> {
        let listed = self.listed_windows(None);
        let windows = listed.len();
        let mut entries = Vec::new();
        for (number, window) in listed.into_iter().enumerate() {
            let layout = &window.layout;
            let spaces = layout.spaces();
            for (at, space) in spaces.iter().enumerate() {
                let name = (spaces.len() > 1 || space.machine().is_some())
                    .then(|| self.full_name_of_space(layout, at));
                for (index, tab) in space.tabs().iter().enumerate() {
                    let place = palette::place(Some(index), name.as_deref(), number, windows);
                    let home = Some((space.id(), tab.id()));
                    for pane in tab.panes() {
                        entries.extend(self.activity_entry(pane, window.id, home, place.clone()));
                    }
                }
            }
            let place = palette::place(None, None, number, windows);
            for pane in layout.pinned().into_iter().flat_map(Pinned::panes) {
                entries.extend(self.activity_entry(pane, window.id, None, place.clone()));
            }
        }
        // A stable sort: in a group, the panes keep the order of the windows and tabs.
        entries.sort_by_key(|entry| entry.group);
        entries
    }

    /// The place of `pane` for people, as the activity list writes it: `Tab 3`, then the
    /// name of its space when its window has two or more spaces (`Tab 3 of pytty`, with
    /// the number of the tab in its space), then ` in window 2` when two or more windows
    /// are open; `Pinned` for a pinned pane. `None` when the pane is gone. A question
    /// about a pane names it with this text, because the pane can be in a space or a tab
    /// that does not show.
    pub fn pane_place(&self, pane: PaneId) -> Option<String> {
        let listed = self.listed_windows(None);
        let windows = listed.len();
        for (number, window) in listed.into_iter().enumerate() {
            let layout = &window.layout;
            let spaces = layout.spaces();
            for (at, space) in spaces.iter().enumerate() {
                let Some(index) = space.tabs().iter().position(|t| t.panes().contains(&pane))
                else {
                    continue;
                };
                let name = (spaces.len() > 1 || space.machine().is_some())
                    .then(|| self.full_name_of_space(layout, at));
                return Some(palette::place(
                    Some(index),
                    name.as_deref(),
                    number,
                    windows,
                ));
            }
            if layout
                .pinned()
                .into_iter()
                .flat_map(Pinned::panes)
                .any(|p| p == pane)
            {
                return Some(palette::place(None, None, number, windows));
            }
        }
        None
    }

    /// The activity list as rows of the palette popup that `show_activity` asks for
    /// ([`crate::workspace::AppUi::Activity`]): id `pane:<id>`
    /// ([`Workspace::run_palette_item`] goes to the pane), kind [`PaletteKind::Pane`], the
    /// subtitle of [`ActivityEntry::subtitle`]. A query filters and ranks the titles as
    /// [`Workspace::palette_items`] does. When no pane is in the list, the result is one
    /// disabled row "No pane needs you" with an empty id, for every query.
    pub fn activity_items(&self, query: &str) -> Vec<PaletteItem> {
        let row = |id: String, title: String, subtitle: String, enabled: bool| PaletteItem {
            id,
            title,
            subtitle,
            shortcut_label: None,
            kind: PaletteKind::Pane,
            matched: Vec::new(),
            enabled,
        };
        let entries = self.activity();
        if entries.is_empty() {
            return vec![row(String::new(), EMPTY.to_owned(), String::new(), false)];
        }
        let items = entries
            .into_iter()
            .map(|entry| {
                let subtitle = entry.subtitle();
                row(
                    format!("pane:{}", entry.pane.get()),
                    entry.title,
                    subtitle,
                    true,
                )
            })
            .collect();
        palette::filter_items(items, query, &HashMap::new())
    }

    /// A number that changes each time the activity list can change: a pane's program
    /// status, title or directory, the layout (tabs, panes, windows) or the desktop
    /// notifications of a pane changed. While the list shows, read it again when this
    /// number is different after [`Workspace::poll_events`] and the handling of its events.
    pub fn activity_revision(&self) -> u64 {
        self.activity_revision
    }

    fn activity_entry(
        &self,
        pane: PaneId,
        window: WindowId,
        tab: Option<(SpaceId, TabId)>,
        place: String,
    ) -> Option<ActivityEntry> {
        let session = self.session(pane)?;
        let status = session.status();
        let notifications = self.notifications.get(&pane).is_some_and(|n| !n.is_empty());
        let group = ActivityGroup::of(&status, notifications)?;
        // An idle record does not put the pane in the list, so its title does not name it.
        let record = status
            .attention()
            .filter(|record| record.state != ProgramState::Idle);
        let title = record
            .and_then(|record| record.title.as_ref().or(record.msg.as_ref()))
            .filter(|title| !title.is_empty())
            .cloned()
            .unwrap_or_else(|| self.pane_title(pane));
        Some(ActivityEntry {
            pane,
            window,
            tab: tab.map(|(_, tab)| tab),
            space: tab.map(|(space, _)| space),
            group,
            title,
            place,
            cwd: session.cwd().map(|cwd| cwd.path),
        })
    }
}

/// Whether `event` can change what the activity list shows.
pub(super) fn changes_list(event: &WorkspaceEvent) -> bool {
    match event {
        WorkspaceEvent::WindowOpened(_)
        | WorkspaceEvent::WindowClosed(_)
        | WorkspaceEvent::LayoutChanged(_)
        | WorkspaceEvent::WithdrawNotifications(_) => true,
        WorkspaceEvent::Pane { event, .. } => matches!(
            event,
            Event::StatusChanged(_) | Event::TitleChanged(_) | Event::CwdChanged(_)
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;

    #[test]
    fn without_windows_the_list_is_one_disabled_row() {
        let (ws, _) = Workspace::new(Config::default(), Arc::new(|_| {}));
        assert!(ws.activity().is_empty());
        let items = ws.activity_items("anything");
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].id.as_str(), items[0].title.as_str()), ("", EMPTY));
        assert!(!items[0].enabled);
    }

    #[test]
    fn groups_follow_the_ranking_of_the_tab_order() {
        let record = |state| crate::status::ProgramRecord {
            id: None,
            state,
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        };
        let status = |states: &[ProgramState]| PaneStatus {
            records: states.iter().map(|&s| record(s)).collect(),
            ..PaneStatus::default()
        };
        let of = ActivityGroup::of;
        use ProgramState::{Blocked, Done, Error, Idle, Working};
        assert_eq!(
            of(&status(&[Working, Blocked]), true),
            Some(ActivityGroup::NeedsYou)
        );
        assert_eq!(
            of(&status(&[Done, Error]), false),
            Some(ActivityGroup::Failed)
        );
        assert_eq!(
            of(&status(&[Done, Working]), true),
            Some(ActivityGroup::Finished)
        );
        assert_eq!(
            of(&status(&[Idle, Working]), true),
            Some(ActivityGroup::Working)
        );
        assert_eq!(of(&status(&[Idle]), false), None);
        assert_eq!(
            of(&status(&[Idle]), true),
            Some(ActivityGroup::Notifications)
        );
        assert_eq!(of(&PaneStatus::default(), false), None);
        // The order of the groups is the order of the list.
        assert!(ActivityGroup::NeedsYou < ActivityGroup::Failed);
        assert!(ActivityGroup::Failed < ActivityGroup::Finished);
        assert!(ActivityGroup::Finished < ActivityGroup::Working);
        assert!(ActivityGroup::Working < ActivityGroup::Notifications);
    }

    /// OSC 9;4 progress: the error state is `Failed`, as the tab indicator shows it, and
    /// ranks after a `blocked` record and before a `done` one. All other states are
    /// `Working`.
    #[test]
    fn progress_in_the_error_state_is_failed() {
        let with = |states: &[ProgramState], progress| PaneStatus {
            records: states
                .iter()
                .map(|&state| crate::status::ProgramRecord {
                    id: None,
                    state,
                    kind: None,
                    progress: None,
                    app: None,
                    title: None,
                    msg: None,
                })
                .collect(),
            progress: Some(progress),
            ..PaneStatus::default()
        };
        let of = |status| ActivityGroup::of(&status, false);
        use ProgramState::{Blocked, Done, Idle};
        let failed = Progress::Error(Some(30));
        assert_eq!(of(with(&[], failed)), Some(ActivityGroup::Failed));
        assert_eq!(of(with(&[Idle], failed)), Some(ActivityGroup::Failed));
        assert_eq!(of(with(&[Done], failed)), Some(ActivityGroup::Failed));
        assert_eq!(of(with(&[Blocked], failed)), Some(ActivityGroup::NeedsYou));
        for progress in [
            Progress::Set(40),
            Progress::Indeterminate,
            Progress::Paused(Some(40)),
            Progress::Paused(None),
        ] {
            assert_eq!(
                of(with(&[], progress)),
                Some(ActivityGroup::Working),
                "{progress:?}"
            );
        }
    }

    #[test]
    fn the_home_folder_is_a_tilde() {
        let home = Path::new("/home/me");
        let shown = |path: &Path| tilde(path, Some(home));
        assert_eq!(shown(home), "~");
        assert_eq!(
            shown(&home.join("src").join("pytty")),
            format!("~{MAIN_SEPARATOR}src{MAIN_SEPARATOR}pytty")
        );
        // Only whole folder names: a sibling whose name starts with the home name keeps its
        // full path, and so does a path outside the home folder.
        assert_eq!(shown(Path::new("/home/meow")), "/home/meow");
        assert_eq!(shown(Path::new("/srv/data")), "/srv/data");
        assert_eq!(tilde(home, None), "/home/me", "no home folder");

        let entry = |cwd| ActivityEntry {
            pane: PaneId::from_raw(1),
            window: WindowId::from_raw(1),
            tab: None,
            space: None,
            group: ActivityGroup::Working,
            title: "Build".into(),
            place: "Tab 2".into(),
            cwd,
        };
        assert_eq!(entry(None).subtitle(), "Working \u{b7} Tab 2");
        if let Ok(home) = etcetera::home_dir() {
            assert_eq!(
                entry(Some(home.join("src"))).subtitle(),
                format!("Working \u{b7} Tab 2 \u{b7} ~{MAIN_SEPARATOR}src")
            );
        }
    }
}
