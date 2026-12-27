//! Move a tab to another machine (ADR 0038). A program cannot move while it runs. So the move
//! command of the machine (`[[hosts]] move_command`) ends the programs of the tab, brings what
//! they need to the other machine, and says which command continues each of them there. The tab
//! opens there with the same splits, and closes here. A tab with only shells needs no command:
//! new shells start in the same directories.
//!
//! A pytty with no move command, such as the one of a phone, asks another member of its cluster
//! that has one (docs/cluster.md). That member moves the tab, and all members see the result.
//!
//! The command runs on a worker thread, and `poll_events` takes its answer. Until then the tab
//! stays, also when its programs end.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::ExitStatus;
use serde::{Deserialize, Serialize};

use super::restore::{PaneCommandMeta, RestoredCommand, capture_live_pane};
use super::{AgentPaneState, SpawnOptions, Unavailable, Workspace, WorkspaceEvent};
use crate::cluster::net::{MoveAnswer, MoveAsk, MoveNote};
use crate::layout::{Node, PaneId, Space, SpaceId, SplitId, Tab, TabId, TabPlace, WindowId};
use crate::session::Session;

/// How long the look at the programs of a pane can take.
const CAPTURE: Duration = Duration::from_secs(3);

/// Where the move of a tab to another machine is ([`WorkspaceEvent::TabMove`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabMoveState {
    Started,
    /// The tab is in `space` of the other machine.
    Done {
        space: SpaceId,
    },
    /// The tab stays, for this reason (a sentence for people).
    Failed(String),
}

/// The moves that did not end yet.
#[derive(Default)]
pub(super) struct TabMoves {
    moves: Vec<Move>,
    /// What the worker threads found.
    finished: Arc<Mutex<Vec<(TabId, Outcome)>>>,
    /// The number of the last question to another member.
    asked: u64,
}

/// Another member that has a part in a move.
#[derive(Clone)]
enum Partner {
    /// It does the move for this pytty: its id, the number of the connection and of the question.
    Does { id: String, link: u64, number: u64 },
    /// It asked for the move: its id and the number of the question.
    Asked { id: String, number: u64 },
}

struct Move {
    tab: TabId,
    /// The title of the tab at the start, for people.
    title: String,
    /// The window that gets the tab.
    window: WindowId,
    machine: Option<String>,
    /// The space that the user chose.
    space: Option<SpaceId>,
    /// The panes of the answer, in their order.
    panes: Vec<PaneId>,
    /// The panes whose program ended during the move.
    ended: Vec<(PaneId, ExitStatus)>,
    partner: Option<Partner>,
}

/// What the move command said: a pane of the answer for each pane of the question.
struct Outcome {
    panes: Vec<MovedPane>,
    failed: Option<String>,
}

/// The question to the move command, on its stdin.
#[derive(Debug, Serialize)]
struct Question {
    /// The names of the machines; none for this computer.
    from: Option<String>,
    to: Option<String>,
    panes: Vec<PaneQuestion>,
}

#[derive(Debug, Serialize)]
struct PaneQuestion {
    /// The first process of the pane, on the machine of the pane; none when it ended.
    pid: Option<u32>,
    /// The `tyttyy` session of the pane.
    session: Option<String>,
    cwd: Option<PathBuf>,
    /// The program that runs in the shell of the pane, when pytty knows it.
    command: Vec<String>,
}

/// The answer of the move command, on its stdout.
#[derive(Debug, Deserialize)]
struct Answer {
    panes: Vec<MovedPane>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct MovedPane {
    /// The directory on the other machine.
    cwd: Option<PathBuf>,
    /// The command that continues the program there; none starts a shell.
    command: Option<Vec<String>>,
    /// After a failure: the command that continues the ended program where it was.
    back: Option<Vec<String>>,
}

/// What the worker thread reads of a pane.
struct PaneSource {
    session: Arc<Session>,
    cwd: Option<PathBuf>,
    meta: PaneCommandMeta,
    remote: bool,
}

impl PaneSource {
    fn question(self) -> PaneQuestion {
        let runs = self.session.exit_status().is_none();
        let pid = Some(self.session.child_pid()).filter(|&pid| runs && pid != 0);
        let tyttyy = self.session.tyttyy_running_identity().map(|(_, id)| id);
        let (cwd, command) = if self.remote {
            // The process is on the other machine: only the move command can look at it.
            (self.session.cwd().map(|cwd| cwd.path), Vec::new())
        } else {
            let deadline = Instant::now() + CAPTURE;
            let (cwd, saved, _) =
                capture_live_pane(&self.session, self.cwd, &self.meta, true, &[], deadline);
            (cwd, saved.command)
        };
        PaneQuestion {
            pid,
            session: tyttyy,
            cwd,
            command,
        }
    }
}

/// The last line of `stderr` that says something.
fn last_line(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().filter(|c| !c.is_control()).collect())
}

/// Ask the move command `argv`, or answer for shells when there is none.
fn ask(argv: Option<&[String]>, question: &Question) -> Outcome {
    let Some(argv) = argv else {
        let panes = question.panes.iter().map(|pane| MovedPane {
            cwd: pane.cwd.clone(),
            ..MovedPane::default()
        });
        return Outcome {
            panes: panes.collect(),
            failed: None,
        };
    };
    let failed = |reason: String| Outcome {
        panes: Vec::new(),
        failed: Some(reason),
    };
    let run = || -> std::io::Result<std::process::Output> {
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // A command that does not read its stdin closes the pipe: its answer decides.
            let _ = stdin.write_all(&serde_json::to_vec(question)?);
        }
        child.wait_with_output()
    };
    let output = match run() {
        Ok(output) => output,
        Err(err) => return failed(format!("The move command cannot start: {err}")),
    };
    let answer = serde_json::from_slice::<Answer>(&output.stdout)
        .ok()
        .filter(|answer| answer.panes.len() == question.panes.len());
    if !output.status.success() {
        return Outcome {
            panes: answer.map(|a| a.panes).unwrap_or_default(),
            failed: Some(
                last_line(&output.stderr)
                    .unwrap_or_else(|| format!("The move command failed ({})", output.status)),
            ),
        };
    }
    match answer {
        Some(answer) => Outcome {
            panes: answer.panes,
            failed: None,
        },
        None => failed("The answer of the move command is not valid".to_owned()),
    }
}

/// The split tree `node` with the panes of `new` in the place of its own.
fn with_panes(node: &Node, new: &HashMap<PaneId, PaneId>) -> Option<Node> {
    match node {
        Node::Pane(pane) => new.get(pane).copied().map(Node::Pane),
        Node::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => match (with_panes(first, new), with_panes(second, new)) {
            (Some(first), Some(second)) => Some(Node::Split {
                id: SplitId::new(),
                axis: *axis,
                ratio: *ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (first, second) => first.or(second),
        },
    }
}

impl Workspace {
    /// Why `tab` cannot move to `machine` (`None`: this computer) in `window`; `None` when it
    /// can. A tab with a program needs the move command of the machine.
    pub fn move_tab_to_machine_unavailable(
        &self,
        tab: TabId,
        window: WindowId,
        machine: Option<&str>,
    ) -> Option<Unavailable> {
        let Some((_, here)) = self.space_of_tab(tab) else {
            return Some(Unavailable::NotNow);
        };
        if !self.has_machines(window) {
            let reason = self.spaces_unavailable(window);
            return Some(reason.unwrap_or(Unavailable::NoMachines));
        }
        if self.is_tmux_tab(tab) {
            return Some(Unavailable::TmuxTab);
        }
        if self.moves.moves.iter().any(|m| m.tab == tab) {
            return Some(Unavailable::Moving);
        }
        let from = self.machine_of_space(here);
        if from.as_deref() == machine {
            return Some(Unavailable::SameMachine);
        }
        // A restored pane of another machine has no process until the machine answers. A move
        // that does not know the program would lose it.
        let waits = |pane: &PaneId| {
            self.session(*pane)
                .is_some_and(|s| s.exit_status().is_none() && s.child_pid() == 0)
        };
        let panes = self.find_tab(tab).map(Tab::panes).unwrap_or_default();
        if panes.iter().any(waits) {
            return Some(Unavailable::NotNow);
        }
        let can = self.move_command(from.as_deref(), machine).is_some()
            || self.mover(tab, from.as_deref(), machine).is_some();
        (!can && !self.programs_of_tab(tab).is_empty()).then_some(Unavailable::NoMoveCommand)
    }

    /// What to ask the user before the move of `tab` to `machine`: a program works, or it is
    /// not an agent, so nobody knows if it can continue there. `None` moves with no question.
    pub fn move_tab_to_machine_question(
        &self,
        tab: TabId,
        machine: Option<&str>,
    ) -> Option<String> {
        if !self.config.window.confirm_close {
            return None;
        }
        let busy = self.programs_of_tab(tab).into_iter();
        let names: Vec<String> = busy
            .filter_map(|pane| match self.agent_pane(pane) {
                Some(agent) => (agent.state == AgentPaneState::Working).then_some(agent.name),
                None => {
                    let program = self.session(pane)?.foreground_process();
                    Some(program.map(|p| p.name).unwrap_or_default())
                }
            })
            .collect();
        if names.is_empty() {
            return None;
        }
        let running = super::format_running_programs(self.platform, &names, names.len());
        let name = self.machine_name(machine);
        Some(format!(
            "{running} The move ends what runs now. A conversation of an agent continues on \
             {name}, and any other program does not."
        ))
    }

    /// Move `tab` to `machine` (`None`: this computer) in `window`: to `space`, else to the
    /// space with the name of its space there, or a new one with that name. A tab of a space
    /// with no name goes to the space of the machine that showed last. The window shows the same
    /// space as before. It takes some seconds: [`WorkspaceEvent::TabMove`] says how it goes.
    /// `false` when [`Workspace::move_tab_to_machine_unavailable`] gives a reason.
    pub fn move_tab_to_machine(
        &mut self,
        tab: TabId,
        window: WindowId,
        machine: Option<&str>,
        space: Option<SpaceId>,
    ) -> bool {
        let reason = self.move_tab_to_machine_unavailable(tab, window, machine);
        if reason.is_some() {
            return false;
        }
        let Some((_, here)) = self.space_of_tab(tab) else {
            return false;
        };
        let Some((title, panes)) = self.find_tab(tab).map(|t| (self.tab_title(t), t.panes()))
        else {
            return false;
        };
        let from = self.machine_of_space(here);
        let command = self.move_command(from.as_deref(), machine);
        if command.is_none()
            && let Some((id, link, shared)) = self.mover(tab, from.as_deref(), machine)
        {
            return self.ask_mover(tab, window, machine, space, (id, link), shared);
        }
        let sources: Vec<(PaneId, PaneSource)> = panes
            .into_iter()
            .filter_map(|pane| {
                let p = self.panes.get(&pane)?;
                let source = PaneSource {
                    session: p.session.clone(),
                    cwd: p.cwd.clone(),
                    meta: self.pane_command_meta(p),
                    remote: from.is_some(),
                };
                Some((pane, source))
            })
            .collect();
        let (panes, sources): (Vec<_>, Vec<_>) = sources.into_iter().unzip();
        let to = machine.map(str::to_owned);
        let finished = self.moves.finished.clone();
        let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
        let work = move || {
            let panes = sources.into_iter().map(PaneSource::question).collect();
            let outcome = ask(command.as_deref(), &Question { from, to, panes });
            finished.lock().push((tab, outcome));
            super::space_name::wake(&notifier, &pending);
        };
        let thread = std::thread::Builder::new().name("pytty-tab-move".into());
        if let Err(err) = thread.spawn(work) {
            log::warn!("a tab cannot move: {err}");
            return false;
        }
        let moving = Move {
            tab,
            title,
            window,
            machine: machine.map(str::to_owned),
            space,
            panes,
            ended: Vec::new(),
            partner: None,
        };
        self.push_move(&moving, TabMoveState::Started);
        self.moves.moves.push(moving);
        true
    }

    /// The member of the cluster that can move `tab` between the two machines: its id, the number
    /// of the connection, and the id of the tab there.
    pub(super) fn mover(
        &self,
        tab: TabId,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Option<(String, u64, String)> {
        let node = self.cluster_node()?;
        let shared = self.shared_id_of_tab(tab)?;
        let (id, link) = node.mover(&self.shared_machine(from), &self.shared_machine(to))?;
        Some((id, link, shared))
    }

    fn ask_mover(
        &mut self,
        tab: TabId,
        window: WindowId,
        machine: Option<&str>,
        space: Option<SpaceId>,
        (id, link): (String, u64),
        shared: String,
    ) -> bool {
        let Some((title, panes)) = self.find_tab(tab).map(|t| (self.tab_title(t), t.panes()))
        else {
            return false;
        };
        self.moves.asked += 1;
        let number = self.moves.asked;
        let ask = MoveAsk {
            number,
            tab: shared,
            machine: self.shared_machine(machine),
            space: space.and_then(|space| self.shared_id_of_space(space)),
        };
        let node = self.cluster_node();
        if !node.is_some_and(|node| node.tell(&id, MoveNote::Ask(ask))) {
            return false;
        }
        let moving = Move {
            tab,
            title,
            window,
            machine: machine.map(str::to_owned),
            space,
            panes,
            ended: Vec::new(),
            partner: Some(Partner::Does { id, link, number }),
        };
        self.push_move(&moving, TabMoveState::Started);
        self.moves.moves.push(moving);
        true
    }

    /// Do the move that the member `from` asks for.
    fn move_for(&mut self, from: &str, ask: &MoveAsk) -> Result<(), String> {
        let gone = || "The tab is not there any more".to_owned();
        let tab = self.tab_of_shared(&ask.tab).ok_or_else(gone)?;
        let (window, here) = self.space_of_tab(tab).ok_or_else(gone)?;
        let machine = self.machine_of_shared(&ask.machine);
        let machine = machine.ok_or_else(|| format!("{} is not known here", ask.machine))?;
        let machine = machine.as_deref();
        let here = self.machine_of_space(here);
        // Never pass the question on: two members could ask each other for ever.
        if self.move_command(here.as_deref(), machine).is_none() {
            return Err(Unavailable::NoMoveCommand.to_string());
        }
        if let Some(reason) = self.move_tab_to_machine_unavailable(tab, window, machine) {
            return Err(reason.to_string());
        }
        let space = ask.space.as_deref().and_then(|id| self.space_of_shared(id));
        // The user of the other member sees how it goes, not the one here.
        let before = self.events.len();
        if !self.move_tab_to_machine(tab, window, machine, space) {
            return Err(Unavailable::NotNow.to_string());
        }
        self.events.truncate(before);
        if let Some(m) = self.moves.moves.last_mut() {
            m.partner = Some(Partner::Asked {
                id: from.to_owned(),
                number: ask.number,
            });
        }
        Ok(())
    }

    /// The questions of other members, and their answers to those of this one.
    fn take_move_notes(&mut self) {
        let Some(node) = self.cluster_node().cloned() else {
            return;
        };
        for (member, note) in node.take_notes() {
            match note {
                MoveNote::Ask(ask) => {
                    if let Err(reason) = self.move_for(&member, &ask) {
                        let answer = MoveAnswer {
                            number: ask.number,
                            space: None,
                            failed: Some(reason),
                        };
                        node.tell(&member, MoveNote::Answer(answer));
                    }
                }
                MoveNote::Answer(answer) => {
                    let ours = |m: &Move| {
                        matches!(&m.partner, Some(Partner::Does { id, number, .. })
                            if *id == member && *number == answer.number)
                    };
                    if let Some(at) = self.moves.moves.iter().position(ours) {
                        let m = self.moves.moves.remove(at);
                        self.mover_answered(&m, answer);
                    }
                }
            }
        }
        // The answer can be lost with the connection.
        let lost = |m: &Move| {
            matches!(&m.partner, Some(Partner::Does { id, link, .. })
                if node.link(id) != Some(*link))
        };
        while let Some(at) = self.moves.moves.iter().position(lost) {
            let m = self.moves.moves.remove(at);
            let answer = MoveAnswer {
                number: 0,
                space: None,
                failed: Some(
                    "The connection to the computer that moves the tab ended. It can still finish \
                     the move."
                        .to_owned(),
                ),
            };
            self.mover_answered(&m, answer);
        }
    }

    fn mover_answered(&mut self, m: &Move, answer: MoveAnswer) {
        let state = match answer.failed {
            Some(reason) => {
                self.continue_here(m, &HashMap::new());
                TabMoveState::Failed(reason)
            }
            None => {
                let panes = self.find_tab(m.tab).map(Tab::panes).unwrap_or_default();
                for pane in panes.into_iter().filter(|pane| m.panes.contains(pane)) {
                    self.close_pane(pane);
                }
                let space = answer.space.and_then(|id| self.space_of_shared(&id));
                let space = space.or(m.space);
                let space = space.or_else(|| self.space_of_machine(m.window, m.machine.as_deref()));
                TabMoveState::Done {
                    // The space can be new, and come with the next look at the shared state.
                    space: space.unwrap_or_else(|| SpaceId::from_raw(0)),
                }
            }
        };
        self.push_move(m, state);
    }

    /// Whether `tab` waits for the end of its move.
    pub(super) fn moves_tab(&self, tab: TabId) -> bool {
        self.moves.moves.iter().any(|m| m.tab == tab)
    }

    fn push_move(&mut self, m: &Move, state: TabMoveState) {
        self.push(WorkspaceEvent::TabMove {
            window: m.window,
            tab: m.tab,
            title: m.title.clone(),
            machine: self.machine_name(m.machine.as_deref()),
            state,
        });
    }

    fn machine_of_space(&self, space: SpaceId) -> Option<String> {
        let layout = &self.window(self.window_of_space(space)?)?.layout;
        let space = &layout.spaces()[layout.space_index(space)?];
        space.machine().map(str::to_owned)
    }

    /// The panes of `tab` with a program that a new shell does not replace.
    fn programs_of_tab(&self, tab: TabId) -> Vec<PaneId> {
        let panes = self.find_tab(tab).map(Tab::panes).unwrap_or_default();
        let busy = |pane: &PaneId| {
            self.panes.get(pane).is_some_and(|p| {
                let given = p.launch_command.is_some() || p.restored_foreground.is_some();
                p.session.is_busy() || (given && p.session.exit_status().is_none())
            })
        };
        panes.into_iter().filter(busy).collect()
    }

    /// The command that moves programs between the two machines, as it starts here. Between two
    /// remote machines it is the one of the target.
    fn move_command(&self, from: Option<&str>, to: Option<&str>) -> Option<Vec<String>> {
        let host = to.or(from)?;
        let host = self.config.hosts.iter().find(|h| h.name.trim() == host)?;
        let command = host.move_command.clone().filter(|c| !c.is_empty())?;
        Some(if pytty_pty::in_flatpak_sandbox() {
            super::processes::wrap_host_path(command)
        } else {
            command
        })
    }

    /// The program of `pane` ended. During the move of its tab the pane stays: the end of the
    /// move closes it, or starts the program again.
    pub(super) fn ended_in_move(&mut self, pane: PaneId, status: ExitStatus) -> bool {
        let mut moves = self.moves.moves.iter_mut();
        let Some(m) = moves.find(|m| m.panes.contains(&pane)) else {
            return false;
        };
        m.ended.push((pane, status));
        true
    }

    /// Whether a tab waits for its move command.
    pub(super) fn moves_tabs(&self) -> bool {
        !self.moves.moves.is_empty()
    }

    /// In `poll_events`: open the tabs whose move command answered.
    pub(super) fn take_tab_moves(&mut self) {
        self.take_move_notes();
        let finished = std::mem::take(&mut *self.moves.finished.lock());
        for (tab, outcome) in finished {
            let Some(at) = self.moves.moves.iter().position(|m| m.tab == tab) else {
                continue;
            };
            let m = self.moves.moves.remove(at);
            // The user closed it in the meantime.
            if self.find_tab(tab).is_none() {
                self.answer_asker(&m, &Err("The tab closed".to_owned()));
                continue;
            }
            let answers: HashMap<PaneId, MovedPane> =
                m.panes.iter().copied().zip(outcome.panes).collect();
            let result = match outcome.failed {
                Some(reason) => Err(reason),
                None => self.open_moved(&m, &answers),
            };
            if result.is_err() {
                self.continue_here(&m, &answers);
            }
            if self.answer_asker(&m, &result) {
                continue;
            }
            let state = match result {
                Ok(space) => TabMoveState::Done { space },
                Err(reason) => TabMoveState::Failed(reason),
            };
            self.push_move(&m, state);
        }
    }

    /// Tell the member that asked for the move how it ended. `false`: the user here did.
    fn answer_asker(&self, m: &Move, result: &Result<SpaceId, String>) -> bool {
        let Some(Partner::Asked { id, number }) = &m.partner else {
            return false;
        };
        let answer = MoveAnswer {
            number: *number,
            space: (result.as_ref().ok()).and_then(|&space| self.shared_id_of_space(space)),
            failed: result.as_ref().err().cloned(),
        };
        if let Some(node) = self.cluster_node() {
            node.tell(id, MoveNote::Answer(answer));
        }
        true
    }

    /// Open the tab of `m` on its machine and close it here.
    fn open_moved(
        &mut self,
        m: &Move,
        answers: &HashMap<PaneId, MovedPane>,
    ) -> Result<SpaceId, String> {
        let gone = || "The window closed".to_owned();
        let tab = self.find_tab(m.tab).ok_or_else(gone)?;
        let (old, focused, title) = (tab.panes(), tab.focused(), tab.title.clone());
        let favorite = tab.favorite;
        let root = tab.root().clone();
        let (_, here) = self.space_of_tab(m.tab).ok_or_else(gone)?;
        if !self.has_machines(m.window) {
            return Err(gone());
        }
        if let Some(machine) = &m.machine
            && !self.machine_is_ready(machine)
        {
            return Err(format!("{machine} does not answer"));
        }
        let mut new = HashMap::new();
        for pane in old.iter().copied() {
            let answer = answers.get(&pane).cloned().unwrap_or_default();
            match self.start_moved(m, pane, answer) {
                Ok(started) => {
                    new.insert(pane, started);
                }
                Err(err) => {
                    for started in new.into_values() {
                        self.drop_pane(started);
                    }
                    return Err(err.to_string());
                }
            }
        }
        let root = with_panes(&root, &new).ok_or_else(gone)?;
        let mut moved = Tab::from_root(root, new.get(&focused).copied(), None);
        moved.title = title;
        moved.favorite = favorite;

        let (target, name) = self.space_for_move(m, here);
        let machine = m.machine.clone();
        let mut landed = None;
        self.change_layout(m.window, |layout| {
            let known = target.and_then(|space| layout.space_index(space));
            landed = Some(match known {
                Some(space) => {
                    let tab = layout.spaces()[space].tabs().len();
                    layout.insert_tab(TabPlace { space, tab }, moved);
                    layout.spaces()[space].id()
                }
                None => {
                    let mut space = Space::new(moved).on_machine(machine);
                    space.name = name;
                    let id = space.id();
                    layout.insert_space(usize::MAX, space);
                    id
                }
            });
            true
        });
        for pane in old {
            self.close_pane(pane);
        }
        landed.ok_or_else(gone)
    }

    /// The space of the machine that gets the tab of `m`, which is in `here`: none makes a new
    /// one, with the name.
    fn space_for_move(&self, m: &Move, here: SpaceId) -> (Option<SpaceId>, Option<String>) {
        let name = self.window_of_space(here).and_then(|window| {
            let layout = &self.window(window)?.layout;
            layout.spaces()[layout.space_index(here)?].name.clone()
        });
        let machine = m.machine.as_deref();
        let Some(layout) = self.window(m.window).map(|w| &w.layout) else {
            return (None, name);
        };
        let of_machine = layout.spaces_of_machine(machine).into_iter();
        let mut spaces = of_machine.map(|at| &layout.spaces()[at]);
        if let Some(space) = m.space.filter(|&s| spaces.clone().any(|x| x.id() == s)) {
            return (Some(space), name);
        }
        let space = match &name {
            Some(name) => spaces
                .find(|space| {
                    let other = space.name.as_deref().unwrap_or_default();
                    other.trim().to_lowercase() == name.trim().to_lowercase()
                })
                .map(Space::id),
            None => self.space_of_machine(m.window, machine),
        };
        (space, name)
    }

    /// A new pane on the machine of `m` that continues `pane`.
    fn start_moved(
        &mut self,
        m: &Move,
        pane: PaneId,
        answer: MovedPane,
    ) -> crate::session::Result<PaneId> {
        let (size, profile) = self.panes.get(&pane).map_or_else(
            || (pytty_vt::GridSize::new(80, 24), None),
            |p| (p.session.pane_size(), p.profile.clone()),
        );
        let usual = SpawnOptions {
            cwd: answer.cwd,
            profile,
            host: m.machine.clone(),
            ..SpawnOptions::default()
        };
        let command = answer.command.filter(|c| !c.is_empty());
        let spawn = SpawnOptions {
            command: command.clone(),
            ..usual.clone()
        };
        let new = self.spawn_pane(m.machine.clone(), m.window, size, None, &spawn)?;
        if let Some(command) = command {
            self.continues(new, usual, command);
        }
        let look = self
            .panes
            .get(&pane)
            .map(|p| (p.badge.clone(), p.timestamps, p.font_size));
        if let (Some(look), Some(p)) = (look, self.panes.get_mut(&new)) {
            (p.badge, p.timestamps, p.font_size) = look;
            if let Some(on) = p.timestamps {
                p.session.set_timestamps(on);
            }
        }
        self.refresh_badge(new);
        Ok(new)
    }

    /// `pane` runs `command`, and `usual` starts in its place when it ends.
    fn continues(&mut self, pane: PaneId, usual: SpawnOptions, command: Vec<String>) {
        self.mark_resumed(pane, usual, &command);
        if let Some(p) = self.panes.get_mut(&pane) {
            p.launch_command = None;
            p.restored_foreground = Some(RestoredCommand {
                command,
                ..RestoredCommand::default()
            });
        }
    }

    /// The move of `m` failed: start the programs again that the move command ended, and let
    /// the other panes whose program ended do what they do without a move.
    fn continue_here(&mut self, m: &Move, answers: &HashMap<PaneId, MovedPane>) {
        for &pane in &m.panes {
            let back = answers.get(&pane).and_then(|answer| answer.back.clone());
            let Some(p) = self.panes.get(&pane) else {
                continue;
            };
            if let Some(command) = back.filter(|c| !c.is_empty()) {
                let machine = self
                    .space_showing(pane)
                    .and_then(|space| self.machine_of_space(space));
                let usual = SpawnOptions {
                    cwd: answers[&pane].cwd.clone().or_else(|| p.cwd.clone()),
                    profile: p.profile.clone(),
                    host: machine,
                    ..SpawnOptions::default()
                };
                let spawn = SpawnOptions {
                    command: Some(command.clone()),
                    ..usual.clone()
                };
                match self.replace_pane(pane, &spawn) {
                    Ok(new) => {
                        self.continues(new, usual, command);
                        continue;
                    }
                    Err(err) => log::warn!("a program does not continue after a move: {err}"),
                }
            }
            if let Some(&(_, status)) = m.ended.iter().find(|(ended, _)| *ended == pane) {
                self.program_ended(pane, status);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn question(panes: usize) -> Question {
        let pane = || PaneQuestion {
            pid: Some(7),
            session: Some("s-1".into()),
            cwd: Some("/work".into()),
            command: vec!["vim".into()],
        };
        Question {
            from: None,
            to: Some("main".into()),
            panes: std::iter::repeat_with(pane).take(panes).collect(),
        }
    }

    fn script(text: &str) -> Vec<String> {
        vec!["/bin/sh".into(), "-c".into(), text.into()]
    }

    #[test]
    fn a_tab_with_shells_needs_no_command() {
        let outcome = ask(None, &question(2));
        assert_eq!(outcome.failed, None);
        assert_eq!(outcome.panes.len(), 2);
        assert_eq!(outcome.panes[0].cwd, Some("/work".into()));
        assert_eq!(outcome.panes[0].command, None);
    }

    #[test]
    fn the_command_reads_the_question_and_answers_for_each_pane() {
        let wanted = r#"{"from":null,"to":"main","panes":[{"pid":7,"session":"s-1","cwd":"/work","command":["vim"]}]}"#;
        let command = format!(
            "test \"$(cat)\" = '{wanted}' || exit 3
             echo '{{\"panes\":[{{\"cwd\":\"/there\",\"command\":[\"vim\",\"-r\"]}}]}}'"
        );
        let outcome = ask(Some(&script(&command)), &question(1));
        assert_eq!(outcome.failed, None);
        let moved = MovedPane {
            cwd: Some("/there".into()),
            command: Some(vec!["vim".into(), "-r".into()]),
            back: None,
        };
        assert_eq!(outcome.panes, [moved]);
    }

    #[test]
    fn a_failure_says_the_last_line_and_what_continues_here() {
        let command = "echo first >&2; echo 'main is asleep' >&2; echo >&2
            echo '{\"panes\":[{\"back\":[\"vim\"]}]}'; exit 1";
        let outcome = ask(Some(&script(command)), &question(1));
        assert_eq!(outcome.failed.as_deref(), Some("main is asleep"));
        assert_eq!(outcome.panes[0].back, Some(vec!["vim".into()]));

        let silent = ask(Some(&script("exit 4")), &question(1));
        assert!(silent.failed.unwrap().contains("The move command failed"));
        let missing = ask(Some(&["/no/such/program".into()]), &question(1));
        assert!(missing.failed.unwrap().contains("cannot start"));
        // An answer for another number of panes would mix them up.
        let short = ask(Some(&script("echo '{\"panes\":[]}'")), &question(1));
        assert!(short.failed.unwrap().contains("not valid"));
    }
}
