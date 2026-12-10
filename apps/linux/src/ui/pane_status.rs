//! The mark of the most urgent status of some panes, for the indicator of a tab. The status
//! comes from OSC 7501 and OSC 21337 records and OSC 9;4 progress (`kukka_core::PaneStatus`).
//! The rows of the sidebar take their state from the core (`AgentPaneState`) and show it
//! with the same icons ([`state_icon`]).

use kukka_core::{
    AgentPaneState, PaneId, PaneStatus, ProgramRecord, ProgramState, Progress, Workspace,
};

/// The icon of a state of the core: the icon of the tab indicator for the same status, and
/// for `Idle` an icon that the tab indicator does not have. `Unknown` has no icon.
pub fn state_icon(state: AgentPaneState) -> Option<&'static str> {
    match state {
        AgentPaneState::Blocked => Some(BLOCKED),
        AgentPaneState::Error => Some(ERROR),
        AgentPaneState::Done => Some(DONE),
        AgentPaneState::Working => Some(WORKING),
        AgentPaneState::Idle => Some("weather-clear-night-symbolic"),
        AgentPaneState::Unknown => None,
    }
}

const BLOCKED: &str = "dialog-question-symbolic";
const ERROR: &str = "dialog-error-symbolic";
const DONE: &str = "emblem-ok-symbolic";
const WORKING: &str = "content-loading-symbolic";

/// An icon and its tooltip. A lower `rank` is more urgent: 0 blocked, 1 error, 2 done,
/// 3 working.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusMark {
    pub rank: u8,
    pub icon: &'static str,
    pub tooltip: String,
}

impl StatusMark {
    /// Blocked, error and done ask for attention while they do not show.
    pub fn needs_attention(&self) -> bool {
        self.rank <= 2
    }
}

/// The mark of the most urgent status of `panes`; `None` when no pane reports one.
///
/// Working and progress use a static symbolic icon, not `AdwTabPage::set_loading(true)`:
/// libadwaita's `AdwSpinnerPaintable` ticks at the display refresh rate for every busy tab,
/// which forces full repaints and Wayland commits while the terminals are idle.
pub fn most_urgent(ws: &Workspace, panes: &[PaneId]) -> Option<StatusMark> {
    let statuses = panes
        .iter()
        .filter_map(|p| ws.session(*p).map(|s| s.status()));
    statuses
        .filter_map(|status| mark(&status))
        .min_by_key(|mark| mark.rank)
}

fn mark(status: &PaneStatus) -> Option<StatusMark> {
    let describe = |r: &ProgramRecord, fallback: &str| {
        let parts: Vec<&str> = [r.app.as_deref(), r.title.as_deref(), r.msg.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if parts.is_empty() {
            fallback.to_owned()
        } else {
            parts.join(": ")
        }
    };
    let (rank, icon, tooltip) = match (status.attention(), status.progress) {
        (Some(r), _) if r.state == ProgramState::Blocked => {
            (0, BLOCKED, describe(r, "Waiting for you"))
        }
        (Some(r), _) if r.state == ProgramState::Error => (1, ERROR, describe(r, "Failed")),
        (_, Some(Progress::Error(_))) => (1, ERROR, "Failed".to_owned()),
        (Some(r), _) if r.state == ProgramState::Done => (2, DONE, describe(r, "Done")),
        (Some(r), _) if r.state == ProgramState::Working => (3, WORKING, describe(r, "Working")),
        (_, Some(Progress::Set(n))) => (3, WORKING, format!("{n}%")),
        (_, Some(Progress::Indeterminate)) => (3, WORKING, "Working".to_owned()),
        // The core counts each progress as working, so the row of the space shows it too.
        (_, Some(Progress::Paused(_))) => (3, WORKING, "Paused".to_owned()),
        _ => return None,
    };
    Some(StatusMark {
        rank,
        icon,
        tooltip,
    })
}
