//! The jump to a message of the user in the conversation of an agent. Agents draw on the whole
//! screen and keep the conversation themselves, so the terminal has neither a scrollback nor
//! prompt marks for it. The jump turns the mouse wheel, as the user does, and reads the screen:
//! the conversation moves, and the field for the next message and the status lines do not.

use std::time::{Duration, Instant};

/// How a message of the user starts: Claude Code, Codex, Antigravity.
const MARKS: [&str; 3] = ["❯", "›", ">"];
/// With no change on the screen for this time after a turn of the wheel, the conversation is at
/// its end.
const STILL: Duration = Duration::from_millis(400);
/// A program can draw one turn of the wheel in more than one step. The screen is read when it
/// stood still for `CALM`, and after `SETTLE` at the latest (a spinner changes it all the time).
const CALM: Duration = Duration::from_millis(36);
/// The message must stay at its place for this time: a late movement can follow.
const REST: Duration = Duration::from_millis(120);
const SETTLE: Duration = Duration::from_millis(150);
/// Turns to bring a found message to the top. Some programs move more lines for each notch when
/// the wheel turns fast, so one turn can be too much or too little.
const ALIGN_TURNS: u8 = 8;
const LIMIT: Duration = Duration::from_secs(20);
/// The message goes to one of the top rows. Row 0 can have a copy of the last message above the
/// view, which agents keep there.
const TOP: usize = 2;

pub(crate) fn is_message(row: &str) -> bool {
    MARKS.iter().any(|mark| {
        row.strip_prefix(mark)
            .is_some_and(|rest| rest.starts_with([' ', '\u{a0}']) && !rest.trim().is_empty())
    })
}

/// What to do now.
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Wait,
    /// Notches of the wheel, negative up.
    Wheel(i32),
    Done,
}

enum Phase {
    Search,
    /// The message is found: its first row, where that is (above the view: negative), and the
    /// turns that are left.
    Align(String, isize, u8),
}

pub(crate) struct MessageJump {
    up: bool,
    phase: Phase,
    /// The screen before the last turn of the wheel, and the one at the last step.
    before: Vec<String>,
    last: Vec<String>,
    turned: i32,
    /// Lines that one notch moves, as measured.
    lines: f64,
    start: Instant,
    /// The last turn of the wheel, and the first change after it.
    turn: Instant,
    changed: Option<Instant>,
    /// The last change of the screen.
    moved: Instant,
}

/// How far the rows moved from `a` to `b`, in the direction of `expected` (positive: down), and
/// the rows of `b` that belong to the part that moves. `None` when nothing moved.
fn shift(a: &[String], b: &[String], expected: f64) -> Option<(isize, std::ops::Range<usize>)> {
    let rows = a.len().min(b.len());
    let changed: Vec<usize> = (0..rows).filter(|&i| a[i] != b[i]).collect();
    let (first, last) = (*changed.first()?, *changed.last()?);
    let matches = |by: isize| {
        changed
            .iter()
            .filter(|&&i| {
                let to = i as isize + by;
                !a[i].trim().is_empty() && to >= 0 && b.get(to as usize) == Some(&a[i])
            })
            .count()
    };
    let found: Vec<(isize, usize)> = (1..=(last - first) as isize)
        .map(|by| if expected < 0.0 { -by } else { by })
        .map(|by| (by, matches(by)))
        .collect();
    let most = found.iter().map(|&(_, count)| count).max()?;
    if most < 2 && changed.len() > 4 || most == 0 {
        return None;
    }
    // Text that repeats itself fits in more than one way.
    let (by, _) = found
        .into_iter()
        .filter(|&(_, count)| count * 5 >= most * 4)
        .min_by_key(|&(by, _)| (by as f64 - expected).abs() as usize)?;
    Some((by, first..last + 1))
}

impl MessageJump {
    /// To the message above the screen (`up`) or to the one below its top. Returns the first turn
    /// of the wheel too.
    pub(crate) fn start(up: bool, rows: Vec<String>, now: Instant) -> (Self, i32) {
        let turned = if up { -1 } else { 1 };
        let jump = Self {
            up,
            phase: Phase::Search,
            before: rows.clone(),
            last: rows,
            turned,
            lines: 1.0,
            start: now,
            turn: now,
            changed: None,
            moved: now,
        };
        (jump, turned)
    }

    fn wheel(&mut self, lines: f64, now: Instant) -> Step {
        // Faster step by step: some programs move more lines for a notch when there are many.
        let most = f64::from(self.turned.abs() * 2);
        let notches = (lines.abs() / self.lines).floor().clamp(1.0, most) as i32;
        self.turned = if lines < 0.0 { -notches } else { notches };
        self.before.clone_from(&self.last);
        (self.turn, self.changed) = (now, None);
        Step::Wheel(self.turned)
    }

    pub(crate) fn step(&mut self, rows: Vec<String>, now: Instant) -> Step {
        if now.duration_since(self.start) > LIMIT || rows.len() != self.before.len() {
            return Step::Done;
        }
        if rows != self.last {
            self.last = rows;
            self.moved = now;
        }
        if self.changed.is_none() && self.last != self.before {
            self.changed = Some(now);
        }
        let ready = self.changed.is_some_and(|at| {
            now.duration_since(self.moved) >= CALM || now.duration_since(at) > SETTLE
        });
        let expected = -f64::from(self.turned) * self.lines;
        let moved = ready
            .then(|| shift(&self.before, &self.last, expected))
            .flatten();
        let Some((by, part)) = moved else {
            if now.duration_since(self.turn) <= STILL {
                return Step::Wait;
            }
            // Claude Code does not move for the first notch in the other direction: try two.
            // At the end of the conversation nothing moves.
            let again = match &self.phase {
                Phase::Search => self.turned.abs() == 1,
                Phase::Align(_, row, _) => *row <= 0 && self.turned.abs() == 1,
            };
            if again {
                return self.wheel(2.0 * self.lines * f64::from(self.turned), now);
            }
            return Step::Done;
        };
        self.lines = (by.unsigned_abs() as f64 / f64::from(self.turned.abs())).max(0.5);
        let messages = |range: std::ops::Range<usize>| {
            range
                .filter(|&i| i > 0 && self.last.get(i).is_some_and(|row| is_message(row)))
                .collect::<Vec<_>>()
        };
        let (message, row, turns) = match &self.phase {
            Phase::Search => {
                let found = if self.up {
                    // The copy on row 0 can hide a message, which comes out one row further down.
                    let end = part.start + by.unsigned_abs() + usize::from(part.start == 0);
                    messages(part.start..end.min(part.end)).last().copied()
                } else {
                    // Also one that was on the screen already, but below the top.
                    messages(TOP + 1..part.end).first().copied()
                };
                let Some(row) = found else {
                    let page = (part.len() as f64 * 0.6).max(1.0);
                    return self.wheel(if self.up { -page } else { page }, now);
                };
                (self.last[row].clone(), row as isize, ALIGN_TURNS)
            }
            Phase::Align(message, row, turns) => {
                let seen = (1..part.end).find(|&i| self.last[i] == *message);
                let row = seen.map_or((*row + by).min(0), |row| row as isize);
                (message.clone(), row, turns.saturating_sub(1))
            }
        };
        let lines = row as f64 - 1.0;
        // Also when one more notch moves it out of the view.
        if turns == 0 || (row > 0 && (row <= TOP as isize || lines < self.lines)) {
            return if now.duration_since(self.moved) < REST {
                Step::Wait
            } else {
                Step::Done
            };
        }
        self.phase = Phase::Align(message, row, turns);
        // Not all at once: with no row left of the screen before, the movement is unknown.
        let most = part.len() as f64 * 0.4;
        self.wheel(lines.clamp(-most, most), now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent with a conversation, a copy of the last message above the view on row 0, and a
    /// field for the next message.
    struct Agent {
        lines: Vec<String>,
        top: usize,
        notch: usize,
        /// A fast wheel moves twice as far.
        fast: bool,
        up: bool,
    }

    const HEIGHT: usize = 20;

    impl Agent {
        fn new(answers: &[usize], notch: usize) -> Self {
            let mut lines = vec!["Agent 1.0".to_owned(), String::new()];
            for (n, &answer) in answers.iter().enumerate() {
                lines.push(format!("❯ question {n}"));
                lines.push("  its second line".to_owned());
                lines.extend((0..answer).map(|i| format!("  answer {n} line {i}")));
                lines.push(String::new());
            }
            let top = lines.len().saturating_sub(HEIGHT);
            let fast = false;
            Self {
                lines,
                top,
                notch,
                fast,
                up: true,
            }
        }

        fn screen(&self) -> Vec<String> {
            let mut rows: Vec<String> = self.lines[self.top..]
                .iter()
                .take(HEIGHT)
                .cloned()
                .collect();
            rows.resize(HEIGHT, String::new());
            if let Some(message) = self.lines[..=self.top].iter().rfind(|l| is_message(l)) {
                rows[0].clone_from(message);
            }
            rows.extend(["─────", "❯ draft text", "─────", "  status"].map(str::to_owned));
            rows
        }

        fn turn(&mut self, notches: i32) {
            let end = self.lines.len().saturating_sub(HEIGHT);
            // Claude Code drops the first notch in the other direction.
            let turned = self.fast && self.up != (notches < 0);
            self.up = notches < 0;
            let notches = notches - notches.signum() * i32::from(turned);
            let twice = if self.fast && notches.abs() > 4 { 2 } else { 1 };
            let by = notches as isize * self.notch as isize * twice;
            self.top = self.top.saturating_add_signed(by).min(end);
        }

        /// The message at the top of the view after a jump.
        fn jump(&mut self, up: bool) -> Option<String> {
            let mut now = Instant::now();
            let (mut jump, first) = MessageJump::start(up, self.screen(), now);
            self.turn(first);
            loop {
                now += Duration::from_millis(12);
                match jump.step(self.screen(), now) {
                    Step::Wait => {}
                    Step::Wheel(notches) => self.turn(notches),
                    Step::Done => break,
                }
            }
            self.screen()[1..=TOP + 2]
                .iter()
                .find(|row| is_message(row))
                .cloned()
        }
    }

    #[test]
    fn goes_from_message_to_message_in_both_directions() {
        for (notch, fast) in [(1, false), (3, false), (1, true)] {
            let mut agent = Agent::new(&[30, 4, 3, 90, 47], notch);
            agent.fast = fast;
            for n in [4, 3, 2, 1, 0] {
                assert_eq!(agent.jump(true), Some(format!("❯ question {n}")), "{notch}");
            }
            for n in [1, 2, 3, 4] {
                assert_eq!(
                    agent.jump(false),
                    Some(format!("❯ question {n}")),
                    "{notch}"
                );
            }
            // After the last message comes the end.
            assert_eq!(agent.jump(false), None);
            assert_eq!(agent.top, agent.lines.len() - HEIGHT);
        }
    }

    #[test]
    fn ends_when_the_conversation_does_not_move() {
        let mut agent = Agent::new(&[3], 1);
        agent.jump(false);
        agent.jump(true);
        assert_eq!(agent.top, 0);
    }

    #[test]
    fn a_message_is_a_mark_and_text_at_the_start_of_a_row() {
        for row in ["❯ fix it", "› fix it", "> fix it"] {
            assert!(is_message(row), "{row}");
        }
        for row in ["❯\u{a0}", "> ", ">fix", "  > quoted", "fix > it"] {
            assert!(!is_message(row), "{row}");
        }
    }
}
