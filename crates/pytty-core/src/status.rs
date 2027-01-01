//! What the programs in a pane say about their state, for tab indicators and "which pane
//! waits for me": OSC 7501 Program Status Protocol records, iTerm2's OSC 21337 status and
//! OSC 9;4 progress. Records live as long as the protocol says: `working` and `blocked`
//! until the next prompt or the program's exit, `done` until the user has seen it (the user
//! went to the pane, or acted in it), `error` until the user typed in the pane.

use pytty_frame::Rgb;
use pytty_vt::{
    BlockedKind, ProgramState, ProgramStatusReport, Progress, SemanticMark, SessionStatusReport,
    VtEvent,
};

/// Records kept per pane; the least recently updated goes first.
const MAX_RECORDS: usize = 256;

/// A pane's status as plain data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneStatus {
    /// OSC 7501 records: the root one (`id` `None`) first, then by id.
    pub records: Vec<ProgramRecord>,
    /// OSC 21337 subtitle (`Working`, `Waiting`...), its colour and the tab dot's colour.
    pub label: Option<String>,
    pub label_color: Option<Rgb>,
    pub indicator: Option<Rgb>,
    /// OSC 21337 extra text.
    pub detail: Option<String>,
    /// OSC 9;4 progress until it is removed.
    pub progress: Option<Progress>,
}

impl PaneStatus {
    /// The record that needs the user most: blocked, then error, done, working, idle.
    pub fn attention(&self) -> Option<&ProgramRecord> {
        self.records.iter().min_by_key(|r| {
            (
                AttentionGroup::from(r.state),
                r.state != ProgramState::Working,
            )
        })
    }

    pub(crate) fn group(&self) -> AttentionGroup {
        self.attention().map(|r| r.state.into()).unwrap_or_default()
    }

    /// [`Self::group`] of the records that are not `done`.
    pub(crate) fn group_without_done(&self) -> AttentionGroup {
        let states = self.records.iter().map(|r| r.state);
        states
            .filter(|&state| state != ProgramState::Done)
            .map(AttentionGroup::from)
            .min()
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum AttentionGroup {
    Blocked,
    Error,
    Done,
    #[default]
    Other,
}

impl From<ProgramState> for AttentionGroup {
    fn from(state: ProgramState) -> Self {
        match state {
            ProgramState::Blocked => Self::Blocked,
            ProgramState::Error => Self::Error,
            ProgramState::Done => Self::Done,
            ProgramState::Working | ProgramState::Idle | ProgramState::Clear => Self::Other,
        }
    }
}

/// One OSC 7501 record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramRecord {
    /// `deploy/eu-west`; `None` for the root record.
    pub id: Option<String>,
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    /// 0 to 100; `None` while working or blocked means indeterminate.
    pub progress: Option<u8>,
    /// The program, from the nearest record up the id path that names one.
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

#[derive(Default)]
pub(crate) struct StatusTracker {
    /// Records with the order they were last updated in.
    records: Vec<(u64, ProgramStatusReport)>,
    updates: u64,
    /// The program ended (a new prompt, or its exit) after the last report.
    ended: bool,
    iterm: SessionStatusReport,
    progress: Option<Progress>,
}

impl StatusTracker {
    /// Follow an engine event; returns whether the status changed.
    pub(crate) fn apply(&mut self, event: &VtEvent) -> bool {
        match event {
            VtEvent::ProgramStatus(report) => self.report(report),
            VtEvent::SessionStatus(report) => self.iterm_status(report),
            VtEvent::Progress(progress) => {
                let progress = (*progress != Progress::Remove).then_some(*progress);
                std::mem::replace(&mut self.progress, progress) != progress
            }
            VtEvent::Semantic(SemanticMark::PromptStart { .. }) => self.program_ended(),
            VtEvent::FullReset => self.reset(),
            _ => false,
        }
    }

    fn report(&mut self, report: &ProgramStatusReport) -> bool {
        if report.state == ProgramState::Clear {
            let before = self.records.len();
            match &report.id {
                None => self.records.clear(),
                Some(id) => self
                    .records
                    .retain(|(_, r)| !r.id.as_deref().is_some_and(|r| within(r, id))),
            }
            return self.records.len() != before;
        }
        self.updates += 1;
        self.ended = false;
        let updated = (self.updates, report.clone());
        match self.records.iter_mut().find(|(_, r)| r.id == report.id) {
            Some(record) => *record = updated,
            None => {
                if self.records.len() >= MAX_RECORDS
                    && let Some(oldest) = (0..self.records.len()).min_by_key(|&i| self.records[i].0)
                {
                    self.records.remove(oldest);
                }
                self.records.push(updated);
            }
        }
        true
    }

    fn iterm_status(&mut self, report: &SessionStatusReport) -> bool {
        let before = self.iterm.clone();
        let merge = |field: &mut Option<String>, value: &Option<String>| {
            if let Some(value) = value {
                *field = Some(value.clone()).filter(|v| !v.is_empty());
            }
        };
        merge(&mut self.iterm.status, &report.status);
        merge(&mut self.iterm.indicator, &report.indicator);
        merge(&mut self.iterm.status_color, &report.status_color);
        merge(&mut self.iterm.detail, &report.detail);
        self.iterm != before
    }

    /// A new prompt or the program's exit ends what was working, blocked or idle.
    pub(crate) fn program_ended(&mut self) -> bool {
        self.ended = true;
        let before = self.records.len();
        self.records.retain(|(_, r)| {
            !matches!(
                r.state,
                ProgramState::Working | ProgramState::Blocked | ProgramState::Idle
            )
        });
        self.records.len() != before
    }

    /// Whether a `done` record already exists for `id`.
    pub(crate) fn has_done(&self, id: Option<&str>) -> bool {
        self.records
            .iter()
            .any(|(_, r)| r.id.as_deref() == id && r.state == ProgramState::Done)
    }

    /// The user is back in the pane: finished and failed work has been seen. See
    /// [`Self::end_seen`] for the result.
    pub(crate) fn seen(&mut self) -> Option<ProgramStatusReport> {
        self.end_seen(|state| matches!(state, ProgramState::Done | ProgramState::Error))
    }

    /// The user went to the pane or acted in it: finished work has been seen. Failed work
    /// stays until the user types in the pane. See [`Self::end_seen`] for the result.
    pub(crate) fn viewed(&mut self) -> Option<ProgramStatusReport> {
        self.end_seen(|state| state == ProgramState::Done)
    }

    /// End the records in a state that `ends`. `None` when there are none; else the report
    /// that says what is left, for a `tyttyy` session, which keeps only the last report: the
    /// newest record, or `idle` for a program that still runs, or `clear`.
    fn end_seen(&mut self, ends: impl Fn(ProgramState) -> bool) -> Option<ProgramStatusReport> {
        let newest = |records: &[(u64, ProgramStatusReport)]| {
            let newest = records.iter().max_by_key(|(updated, _)| *updated);
            newest.map(|(_, report)| report.clone())
        };
        let last = newest(&self.records)?;
        let before = self.records.len();
        self.records.retain(|(_, r)| !ends(r.state));
        if self.records.len() == before {
            return None;
        }
        Some(newest(&self.records).unwrap_or(ProgramStatusReport {
            state: if self.ended {
                ProgramState::Clear
            } else {
                ProgramState::Idle
            },
            kind: None,
            progress: None,
            msg: None,
            ..last
        }))
    }

    /// The `tyttyy` session keeps the report `kept` now. When the user saw a result on another
    /// device, that is what [`Self::end_seen`] gave there: `idle` with the id of the result,
    /// or no report when the program ended. Returns whether a record ended.
    pub(crate) fn seen_elsewhere(&mut self, kept: Option<&ProgramStatusReport>) -> bool {
        let ended = self.ended;
        let before = self.records.len();
        self.records.retain(|(_, r)| {
            let is_seen = match kept {
                Some(kept) => kept.state == ProgramState::Idle && kept.id == r.id,
                None => ended,
            };
            !(is_seen && matches!(r.state, ProgramState::Done | ProgramState::Error))
        });
        self.records.len() != before
    }

    /// The records come from old output, which has also the results that the user saw. The
    /// session keeps the report that is true now: `kept`.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn resume(&mut self, kept: Option<&ProgramStatusReport>) -> bool {
        if self.records.is_empty() {
            return false;
        }
        let ended = self.ended;
        self.records.clear();
        if let Some(kept) = kept {
            self.report(kept);
        }
        if ended {
            self.program_ended();
        }
        true
    }

    pub(crate) fn reset(&mut self) -> bool {
        let changed = !self.records.is_empty()
            || self.iterm != SessionStatusReport::default()
            || self.progress.is_some();
        *self = Self::default();
        changed
    }

    pub(crate) fn snapshot(&self) -> PaneStatus {
        let mut reports: Vec<&ProgramStatusReport> = self.records.iter().map(|(_, r)| r).collect();
        reports.sort_by(|a, b| a.id.cmp(&b.id));
        let app_of = |id: &Option<String>| -> Option<String> {
            let mut path = id.clone();
            loop {
                let found = reports
                    .iter()
                    .find(|r| r.id == path)
                    .and_then(|r| r.app.clone());
                if found.is_some() {
                    return found;
                }
                path = path?.rsplit_once('/').map(|(parent, _)| parent.to_owned());
            }
        };
        let color = |text: &Option<String>| text.as_deref().and_then(pytty_vt::parse_color);
        PaneStatus {
            records: reports
                .iter()
                .map(|r| ProgramRecord {
                    id: r.id.clone(),
                    state: r.state,
                    kind: r.kind,
                    progress: r.progress,
                    app: app_of(&r.id),
                    title: r.title.clone(),
                    msg: r.msg.clone(),
                })
                .collect(),
            label: self.iterm.status.clone(),
            label_color: color(&self.iterm.status_color),
            indicator: color(&self.iterm.indicator),
            detail: self.iterm.detail.clone(),
            progress: self.progress,
        }
    }
}

/// `id` is `ancestor` or beneath it.
fn within(id: &str, ancestor: &str) -> bool {
    id == ancestor
        || id
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: Option<&str>, state: ProgramState, app: Option<&str>) -> VtEvent {
        VtEvent::ProgramStatus(ProgramStatusReport {
            id: id.map(str::to_owned),
            state,
            kind: None,
            progress: None,
            app: app.map(str::to_owned),
            title: None,
            msg: None,
        })
    }

    #[test]
    fn keeps_records_for_as_long_as_the_protocol_says() {
        let mut status = StatusTracker::default();
        assert!(status.apply(&report(None, ProgramState::Working, Some("deploy"))));
        assert!(status.apply(&report(Some("eu-west"), ProgramState::Blocked, None)));
        assert!(status.apply(&report(Some("eu-west/db"), ProgramState::Done, None)));
        let snapshot = status.snapshot();
        assert_eq!(snapshot.records.len(), 3);
        assert_eq!(snapshot.records[0].id, None, "root first");
        // Children take `app` from their ancestors; blocked needs the user most.
        assert!(
            snapshot
                .records
                .iter()
                .all(|r| r.app.as_deref() == Some("deploy"))
        );
        assert_eq!(snapshot.attention().unwrap().state, ProgramState::Blocked);
        // A new prompt ends working and blocked work; done stays until seen.
        let prompt = VtEvent::Semantic(SemanticMark::PromptStart { aid: None });
        assert!(status.apply(&prompt));
        let left: Vec<_> = status
            .snapshot()
            .records
            .into_iter()
            .map(|r| r.state)
            .collect();
        assert_eq!(left, [ProgramState::Done]);
        let kept = status.seen().unwrap();
        assert_eq!(kept.state, ProgramState::Clear, "the program ended");
        assert!(status.snapshot().records.is_empty());
    }

    /// What a look on one device leaves in the session ends the result on another device.
    #[test]
    fn a_result_seen_elsewhere_ends_here() {
        let prompt = VtEvent::Semantic(SemanticMark::PromptStart { aid: None });
        for state in [ProgramState::Done, ProgramState::Error] {
            for program_ended in [false, true] {
                let (mut there, mut here) = (StatusTracker::default(), StatusTracker::default());
                for status in [&mut there, &mut here] {
                    status.apply(&report(None, state, Some("claude")));
                    if program_ended {
                        status.apply(&prompt);
                    }
                }
                let left = there.seen().unwrap();
                // A session keeps no report after `clear`.
                let kept = Some(&left).filter(|left| left.state != ProgramState::Clear);
                assert_eq!(kept.is_none(), program_ended);
                assert!(here.seen_elsewhere(kept));
                assert!(here.snapshot().records.is_empty());
                assert!(!here.seen_elsewhere(kept));
            }
        }
    }

    #[test]
    fn other_reports_of_the_session_end_no_result() {
        let kept = |id: Option<&str>, state| match report(id, state, None) {
            VtEvent::ProgramStatus(report) => report,
            _ => unreachable!(),
        };
        let mut status = StatusTracker::default();
        status.apply(&report(Some("eu-west"), ProgramState::Done, None));
        for state in [
            ProgramState::Working,
            ProgramState::Blocked,
            ProgramState::Done,
            ProgramState::Error,
        ] {
            assert!(!status.seen_elsewhere(Some(&kept(Some("eu-west"), state))));
        }
        // The result of another part of the work.
        assert!(!status.seen_elsewhere(Some(&kept(None, ProgramState::Idle))));
        // The program runs: it removed another record itself.
        assert!(!status.seen_elsewhere(None));
        assert_eq!(status.snapshot().records[0].state, ProgramState::Done);
    }

    /// A look at the pane ends a `done` record. An `error` record stays until a key press.
    #[test]
    fn a_look_ends_done_and_an_error_waits_for_a_key() {
        let mut status = StatusTracker::default();
        status.apply(&report(None, ProgramState::Done, Some("claude")));
        status.apply(&report(Some("lint"), ProgramState::Error, None));
        status.apply(&report(Some("test"), ProgramState::Working, None));
        let states = |status: &StatusTracker| -> Vec<ProgramState> {
            status
                .snapshot()
                .records
                .into_iter()
                .map(|r| r.state)
                .collect()
        };
        let kept = status.viewed().unwrap();
        assert_eq!(kept.id.as_deref(), Some("test"), "the newest record");
        assert_eq!(kept.state, ProgramState::Working);
        assert_eq!(
            states(&status),
            [ProgramState::Error, ProgramState::Working]
        );
        assert_eq!(status.viewed(), None, "no `done` record is left");
        assert!(status.seen().is_some());
        assert_eq!(states(&status), [ProgramState::Working]);
    }

    /// A program that still runs is at rest after the user saw its result.
    #[test]
    fn a_seen_result_leaves_an_idle_report() {
        let mut status = StatusTracker::default();
        status.apply(&report(None, ProgramState::Done, Some("claude")));
        let kept = status.viewed().unwrap();
        assert_eq!(kept.state, ProgramState::Idle);
        assert_eq!(kept.app.as_deref(), Some("claude"));
    }

    /// Old output has a result that the user saw. A program that ended leaves no `idle`.
    #[test]
    fn the_kept_report_replaces_those_of_old_output() {
        let mut status = StatusTracker::default();
        let done = report(None, ProgramState::Done, Some("claude"));
        status.apply(&done);
        let idle = status.viewed();
        assert!(!status.resume(idle.as_ref()), "no record to replace");

        status.apply(&done);
        assert!(status.resume(idle.as_ref()));
        assert_eq!(status.snapshot().records[0].state, ProgramState::Idle);

        status.apply(&done);
        status.apply(&VtEvent::Semantic(SemanticMark::PromptStart { aid: None }));
        assert!(status.resume(idle.as_ref()));
        assert!(status.snapshot().records.is_empty());
    }

    /// A program that waited for work and ended leaves no `idle` record: else its pane
    /// stays in the agents list after the program ends.
    #[test]
    fn a_new_prompt_ends_an_idle_record() {
        let mut status = StatusTracker::default();
        assert!(status.apply(&report(None, ProgramState::Idle, Some("claude"))));
        let prompt = VtEvent::Semantic(SemanticMark::PromptStart { aid: None });
        assert!(status.apply(&prompt));
        assert!(status.snapshot().records.is_empty());
    }

    #[test]
    fn clearing_removes_a_record_and_its_children() {
        let mut status = StatusTracker::default();
        for id in ["build", "build/test", "builder", "lint"] {
            status.apply(&report(Some(id), ProgramState::Working, None));
        }
        assert!(status.apply(&report(Some("build"), ProgramState::Clear, None)));
        let ids: Vec<_> = status
            .snapshot()
            .records
            .into_iter()
            .filter_map(|r| r.id)
            .collect();
        assert_eq!(ids, ["builder", "lint"]);
        assert!(status.apply(&report(None, ProgramState::Clear, None)));
        assert!(status.snapshot().records.is_empty());
    }

    #[test]
    fn caps_the_number_of_records() {
        let mut status = StatusTracker::default();
        for i in 0..=MAX_RECORDS {
            status.apply(&report(Some(&format!("r{i}")), ProgramState::Working, None));
        }
        let ids: Vec<_> = status
            .snapshot()
            .records
            .into_iter()
            .filter_map(|r| r.id)
            .collect();
        assert_eq!(ids.len(), MAX_RECORDS);
        assert!(!ids.contains(&"r0".to_owned()), "the oldest went");
    }

    #[test]
    fn merges_iterm2_status_and_progress() {
        let mut status = StatusTracker::default();
        let iterm = |status: Option<&str>, indicator: Option<&str>| {
            VtEvent::SessionStatus(SessionStatusReport {
                status: status.map(str::to_owned),
                indicator: indicator.map(str::to_owned),
                ..SessionStatusReport::default()
            })
        };
        assert!(status.apply(&iterm(Some("Working"), Some("#ffa500"))));
        assert!(
            status.apply(&iterm(Some(""), None)),
            "an empty value clears"
        );
        assert!(status.apply(&VtEvent::Progress(Progress::Set(40))));
        let snapshot = status.snapshot();
        assert_eq!(snapshot.label, None);
        assert_eq!(snapshot.indicator, Some(Rgb::new(0xff, 0xa5, 0x00)));
        assert_eq!(snapshot.progress, Some(Progress::Set(40)));
        assert!(status.apply(&VtEvent::FullReset));
        assert_eq!(status.snapshot(), PaneStatus::default());
    }
}
