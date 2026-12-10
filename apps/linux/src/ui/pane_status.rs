//! The mark of the most urgent status of some panes: the indicator of a tab and the icon of
//! a space in the sidebar use the same rule, so they agree. The status comes from OSC 7501
//! and OSC 21337 records and OSC 9;4 progress (`kukka_core::PaneStatus`).

use kukka_core::{PaneId, PaneStatus, ProgramRecord, ProgramState, Progress, Workspace};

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
        (Some(r), _) if r.state == ProgramState::Blocked => (
            0,
            "dialog-question-symbolic",
            describe(r, "Waiting for you"),
        ),
        (Some(r), _) if r.state == ProgramState::Error => {
            (1, "dialog-error-symbolic", describe(r, "Failed"))
        }
        (_, Some(Progress::Error(_))) => (1, "dialog-error-symbolic", "Failed".to_owned()),
        (Some(r), _) if r.state == ProgramState::Done => {
            (2, "emblem-ok-symbolic", describe(r, "Done"))
        }
        (Some(r), _) if r.state == ProgramState::Working => {
            (3, "content-loading-symbolic", describe(r, "Working"))
        }
        (_, Some(Progress::Set(n))) => (3, "content-loading-symbolic", format!("{n}%")),
        (_, Some(Progress::Indeterminate)) => (3, "content-loading-symbolic", "Working".to_owned()),
        _ => return None,
    };
    Some(StatusMark {
        rank,
        icon,
        tooltip,
    })
}
