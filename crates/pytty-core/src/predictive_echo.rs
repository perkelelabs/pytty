//! Predictive local echo, after the idea of mosh.
//!
//! On a slow connection to a `tyttyy` session the text that the user types shows before its
//! machine echoes it. This is only what the line of the cursor will look like: nothing is
//! written into the terminal, so a wrong guess goes by itself.
//!
//! - An [`Epoch`] is what the user types between two keys whose effect nobody knows (Enter, Tab,
//!   Escape, arrows). Its line is `base`, the text before the cursor at its start, and `typed`.
//! - It shows only when the program is known to echo: the terminal does it (`ECHO`), a part of
//!   `typed` came back at the cursor, or the text before the cursor ends like a prompt where
//!   that happened before. `ECHO` alone is not enough: the line editors of zsh and bash turn it
//!   off and echo themselves. A password comes back nowhere, so it never shows.
//! - What is drawn is the difference between the line that will be and the line that is.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long after the last acknowledgement a line that differs from the guess is still late and
/// not wrong. The acknowledgement can come a moment before the echo.
const SETTLE: Duration = Duration::from_millis(250);
/// Prompts that are remembered.
const PROMPTS: usize = 16;

/// Text to draw over the line of the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EchoOverlay {
    pub text: String,
    /// The caret as a byte offset into `text`; after it come blanks over deleted text.
    pub caret: usize,
    /// How many cells before the cursor it starts.
    pub back: u16,
}

#[derive(Debug, Default)]
struct Epoch {
    base: String,
    typed: String,
    /// The first and the last input of `typed`, also of a deletion.
    sent: Option<(u64, u64)>,
    /// The echo of it was seen.
    confirmed: bool,
    /// The input that ended it.
    closed: Option<u64>,
}

/// Pure tracker for one terminal session. A place in the input is the number of bytes that were
/// sent up to there.
#[derive(Debug)]
pub struct PredictiveEcho {
    threshold_ms: u32,
    rtt_ms: Option<f64>,
    echo_enabled: bool,
    alt_screen: bool,
    acked: u64,
    /// Where and when each input went out that is not acknowledged yet.
    in_flight: VecDeque<(u64, Instant)>,
    /// The first one shows. What comes after its end waits until that has done its work.
    epochs: VecDeque<Epoch>,
    /// Since when all is acknowledged.
    settled: Option<Instant>,
    /// The ends of prompts where an echo was seen.
    prompts: VecDeque<String>,
}

impl Default for PredictiveEcho {
    fn default() -> Self {
        Self::new(50)
    }
}

impl PredictiveEcho {
    pub fn new(threshold_ms: u32) -> Self {
        Self {
            threshold_ms,
            rtt_ms: None,
            echo_enabled: false,
            alt_screen: false,
            acked: 0,
            in_flight: VecDeque::new(),
            epochs: VecDeque::from([Epoch::default()]),
            settled: None,
            prompts: VecDeque::new(),
        }
    }

    pub fn set_rtt_ms(&mut self, rtt_ms: u32) {
        self.rtt_ms = Some(f64::from(rtt_ms));
    }

    pub fn set_echo_enabled(&mut self, echo_enabled: bool) {
        self.echo_enabled = echo_enabled;
    }

    pub fn set_alt_screen(&mut self, alt_screen: bool) {
        if self.alt_screen != alt_screen {
            self.alt_screen = alt_screen;
            self.epochs = VecDeque::from([Epoch::default()]);
        }
    }

    /// The connection is slow, or was good until now and does not answer at the moment.
    fn is_slow(&self, now: Instant) -> bool {
        let threshold = f64::from(self.threshold_ms);
        let waits = self
            .in_flight
            .front()
            .map(|(_, sent)| now.saturating_duration_since(*sent).as_secs_f64() * 1000.0);
        self.rtt_ms.is_some_and(|rtt| rtt >= threshold) || waits.is_some_and(|ms| ms >= threshold)
    }

    /// `bytes` went out; `end` is the number of all bytes with them. `typed`: from the user, and
    /// not an answer of the terminal to a program.
    pub fn on_input(&mut self, end: u64, bytes: &[u8], typed: bool, now: Instant) {
        self.in_flight.push_back((end, now));
        if self.in_flight.len() > 1024 {
            self.in_flight.pop_front();
        }
        if !typed {
            return;
        }
        self.settled = None;
        let Ok(text) = std::str::from_utf8(bytes) else {
            self.close(end);
            return;
        };
        for ch in text.chars() {
            let Some(epoch) = self.epochs.back_mut() else {
                return;
            };
            let first = epoch.sent.map_or(end, |(first, _)| first);
            match ch {
                '\x7f' | '\x08' if epoch.typed.pop().is_some() => {}
                ch if is_narrow(ch) => epoch.typed.push(ch),
                _ => {
                    // With an escape sequence come letters that are no text.
                    self.close(end);
                    return;
                }
            }
            epoch.sent = Some((first, end));
        }
    }

    /// Nobody knows what the line is after this input.
    fn close(&mut self, end: u64) {
        if let Some(epoch) = self.epochs.back_mut() {
            epoch.closed = Some(end);
        }
        self.epochs.push_back(Epoch::default());
        if self.epochs.len() > 256 {
            self.epochs.pop_front();
        }
    }

    /// The program got the first `acked` bytes, and had a moment to answer.
    pub fn on_ack(&mut self, acked: u64, now: Instant) {
        self.acked = self.acked.max(acked);
        let mut sample = None;
        while let Some(&(_, sent)) = self.in_flight.front().filter(|(end, _)| *end <= acked) {
            self.in_flight.pop_front();
            sample = Some(now.saturating_duration_since(sent).as_secs_f64() * 1000.0);
        }
        if let Some(sample) = sample {
            // Up at once and down slowly: a network that was slow just now is soon again.
            self.rtt_ms = Some(match self.rtt_ms {
                Some(old) if sample < old => old.mul_add(0.75, sample * 0.25),
                _ => sample,
            });
        }
        while (self.epochs.front())
            .is_some_and(|epoch| epoch.closed.is_some_and(|end| end <= acked))
        {
            self.epochs.pop_front();
        }
        if self.epochs.is_empty() {
            self.epochs.push_back(Epoch::default());
        }
    }

    /// Whether [`Self::overlay`] has to look at the terminal.
    pub fn wants_line(&self) -> bool {
        self.epochs.front().is_some_and(|epoch| {
            epoch.sent.is_some() || epoch.closed.is_some() || !self.in_flight.is_empty()
        })
    }

    /// Whether the overlay can change without news from the machine: draw again soon.
    pub fn wants_frame(&self, now: Instant) -> bool {
        let front = self.epochs.front();
        front.is_some_and(|epoch| epoch.sent.is_some())
            && (self.settled.is_some() || (!self.in_flight.is_empty() && !self.is_slow(now)))
    }

    /// What to draw over the line of the cursor. `line` is its text before the cursor now, or
    /// `None` when that is not known.
    pub fn overlay(&mut self, line: Option<&str>, now: Instant) -> Option<EchoOverlay> {
        let slow = self.is_slow(now);
        let trusts_terminal = self.echo_enabled && !self.alt_screen;
        let acked = self.acked;
        let epoch = self.epochs.front_mut()?;
        let Some(line) = line else {
            *epoch = Epoch {
                closed: epoch.closed,
                ..Epoch::default()
            };
            return None;
        };
        let Some((first, last)) = epoch.sent else {
            line.clone_into(&mut epoch.base);
            return None;
        };
        if acked < first {
            // Nothing of it can be on the screen yet: whatever came is in front of it.
            line.clone_into(&mut epoch.base);
        } else if !epoch.confirmed {
            // One character can be there by chance when it is not known where it began.
            let echoed = |least: usize| {
                let ends = epoch
                    .typed
                    .char_indices()
                    .map(|(at, ch)| at + ch.len_utf8());
                let mut ends = ends.skip(least - 1).collect::<Vec<_>>();
                ends.reverse();
                ends
            };
            let least = if self.alt_screen { 2 } else { 1 };
            let after = line.strip_prefix(&*epoch.base).unwrap_or_default();
            if echoed(least)
                .iter()
                .any(|&end| after == &epoch.typed[..end])
            {
                epoch.confirmed = true;
            } else if let Some(end) =
                (echoed(2).into_iter()).find(|&end| line.ends_with(&epoch.typed[..end]))
            {
                epoch.base = line[..line.len() - end].to_owned();
                epoch.confirmed = true;
            }
            if epoch.confirmed
                && !self.alt_screen
                && let Some(prompt) = prompt_end(&epoch.base)
                && !self.prompts.contains(&prompt)
            {
                self.prompts.push_back(prompt);
                if self.prompts.len() > PROMPTS {
                    self.prompts.pop_front();
                }
            }
        }
        let will_be = format!("{}{}", epoch.base, epoch.typed);
        if acked >= last {
            if line == will_be {
                self.settled = None;
                if epoch.typed.is_empty() {
                    epoch.sent = None;
                }
                return None;
            }
            let since = *self.settled.get_or_insert(now);
            if now.saturating_duration_since(since) >= SETTLE {
                // The program did something else with the keys.
                self.settled = None;
                *epoch = Epoch {
                    base: line.to_owned(),
                    closed: epoch.closed,
                    ..Epoch::default()
                };
                return None;
            }
        }
        let known = epoch.confirmed
            || trusts_terminal
            || (!self.alt_screen
                && prompt_end(&epoch.base).is_some_and(|end| self.prompts.contains(&end)));
        if !slow || !known {
            return None;
        }
        // The line left its place, such as after a wrap or a message of another program.
        if !line.starts_with(&*epoch.base) {
            return None;
        }
        let same: usize = (line.chars().zip(will_be.chars()))
            .take_while(|(a, b)| a == b)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        if !line[same..].chars().all(is_narrow) {
            return None;
        }
        let (old, new) = (line[same..].chars().count(), &will_be[same..]);
        if old == 0 && new.is_empty() {
            return None;
        }
        let blanks = old.saturating_sub(new.chars().count());
        Some(EchoOverlay {
            text: new.to_owned() + &" ".repeat(blanks),
            caret: new.len(),
            back: u16::try_from(old).ok()?,
        })
    }
}

/// Characters of one cell that stand alone. The others are left to the machine.
fn is_narrow(ch: char) -> bool {
    matches!(ch, ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{2ff}' | '\u{370}'..='\u{482}' | '\u{48a}'..='\u{52f}')
}

/// The end of `line` when it can be the prompt of a shell or an agent, such as `% ` or `❯ `. A
/// question for a secret must never count as one.
fn prompt_end(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    let secret = [
        "passw",
        "passphrase",
        "passcode",
        "secret",
        "token",
        "salasana",
    ];
    let end: Vec<char> = line.chars().rev().take(2).collect();
    let [' ' | '\u{a0}', mark] = end[..] else {
        return None;
    };
    let is_prompt = !mark.is_alphanumeric() && !matches!(mark, ' ' | ':' | '?');
    (is_prompt && !secret.iter().any(|word| lower.contains(word))).then(|| format!("{mark} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A user at a terminal whose answers the test gives.
    struct Slow {
        echo: PredictiveEcho,
        now: Instant,
        sent: u64,
    }

    impl Slow {
        fn new() -> Self {
            let mut echo = PredictiveEcho::new(50);
            echo.set_rtt_ms(3400);
            Self {
                echo,
                now: Instant::now(),
                sent: 0,
            }
        }

        /// Types one key at a time. Returns the place after it.
        fn types(&mut self, keys: &str) -> u64 {
            for key in keys.chars() {
                self.key(&key.to_string());
            }
            self.sent
        }

        fn key(&mut self, key: &str) -> u64 {
            self.sent += key.len() as u64;
            self.echo
                .on_input(self.sent, key.as_bytes(), true, self.now);
            self.sent
        }

        fn passes(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
        }

        /// The line as the user sees it when the terminal has `line`.
        fn sees(&mut self, line: &str) -> String {
            let Some(over) = self.echo.overlay(Some(line), self.now) else {
                return line.to_owned();
            };
            let kept = line.chars().count() - usize::from(over.back);
            let kept: String = line.chars().take(kept).collect();
            kept + &over.text[..over.caret]
        }

        /// The user worked at this prompt before.
        fn knows(mut self, prompt: &str) -> Self {
            self.sees(prompt);
            let end = self.types("ls");
            self.echo.on_ack(end, self.now);
            assert_eq!(self.sees(&format!("{prompt}ls")), format!("{prompt}ls"));
            let end = self.key("\r");
            self.echo.on_ack(end, self.now);
            self.echo.set_rtt_ms(3400);
            self
        }
    }

    #[test]
    fn a_line_shows_at_a_known_prompt_before_any_answer() {
        let mut user = Slow::new().knows("~ % ");
        assert_eq!(user.sees("~/x % "), "~/x % ");
        user.types("cd dev/perke");
        assert_eq!(user.sees("~/x % "), "~/x % cd dev/perke");
        let half = user.sent - 5;
        user.types("lelabs");
        user.passes(3400);
        user.echo.on_ack(half, user.now);
        assert_eq!(user.sees("~/x % cd dev/"), "~/x % cd dev/perkelelabs");
        // The acknowledgement is early, and nothing blinks.
        user.echo.on_ack(user.sent, user.now);
        assert_eq!(user.sees("~/x % cd dev/"), "~/x % cd dev/perkelelabs");
        assert_eq!(
            user.sees("~/x % cd dev/perkelelabs"),
            "~/x % cd dev/perkelelabs"
        );
        assert!(!user.echo.wants_frame(user.now));
    }

    #[test]
    fn a_new_prompt_shows_after_the_first_echo() {
        let mut user = Slow::new();
        user.sees("$ ");
        let first = user.types("g");
        user.types("it status");
        assert_eq!(user.sees("$ "), "$ ");
        user.echo.on_ack(first, user.now);
        assert_eq!(user.sees("$ g"), "$ git status");
    }

    #[test]
    fn a_deletion_shows_at_once_also_of_text_that_came_back() {
        let mut user = Slow::new().knows("$ ");
        user.sees("$ ");
        let typed = user.types("cd dve");
        user.echo.on_ack(typed, user.now);
        assert_eq!(user.sees("$ cd dve"), "$ cd dve");
        user.types("\x7f\x7f");
        assert_eq!(user.sees("$ cd dve"), "$ cd d");
        let over = user.echo.overlay(Some("$ cd dve"), user.now).unwrap();
        assert_eq!((&*over.text, over.caret, over.back), ("  ", 0, 2));
        user.types("ev");
        assert_eq!(user.sees("$ cd dve"), "$ cd dev");
        user.echo.on_ack(typed + 1, user.now);
        assert_eq!(user.sees("$ cd dv"), "$ cd dev");
    }

    #[test]
    fn a_password_never_shows() {
        let mut user = Slow::new().knows("$ ");
        user.sees("$ ");
        user.types("sudo ls\r");
        // Also what is typed before the question comes.
        user.types("hun");
        assert_eq!(user.sees("$ "), "$ sudo ls");
        user.echo.on_ack(user.sent - 3, user.now);
        assert_eq!(user.sees(""), "");
        assert_eq!(user.sees("Password: "), "Password: ");
        user.types("ter2");
        assert_eq!(user.sees("Password: "), "Password: ");
        user.echo.on_ack(user.sent - 2, user.now);
        for _ in 0..5 {
            assert_eq!(user.sees("Password: "), "Password: ");
            user.passes(200);
        }
        for line in ["Enter passphrase > ", "Password: ", "Token> ", "Go on? "] {
            assert_eq!(prompt_end(line), None, "{line}");
        }
    }

    #[test]
    fn a_line_stays_after_enter_and_the_next_waits_for_its_prompt() {
        let mut user = Slow::new().knows("$ ");
        user.sees("$ ");
        user.types("cd dev\rls");
        assert_eq!(user.sees("$ "), "$ cd dev");
        user.echo.on_ack(user.sent - 2, user.now);
        assert_eq!(user.sees(""), "");
        assert_eq!(user.sees("dev $ "), "dev $ ls");
    }

    #[test]
    fn a_wrong_guess_goes() {
        let mut user = Slow::new().knows("$ ");
        user.sees("$ ");
        user.types("abc");
        assert_eq!(user.sees("$ "), "$ abc");
        user.echo.on_ack(user.sent, user.now);
        assert_eq!(user.sees("$ "), "$ abc");
        assert!(user.echo.wants_frame(user.now));
        user.passes(300);
        assert_eq!(user.sees("$ "), "$ ");
        assert!(!user.echo.wants_frame(user.now));
    }

    #[test]
    fn keys_of_a_program_on_the_whole_screen_do_not_show() {
        let mut user = Slow::new().knows("$ ");
        user.echo.set_alt_screen(true);
        user.sees("text $ ");
        user.types("jjk");
        assert_eq!(user.sees("text $ "), "text $ ");
        user.echo.on_ack(user.sent, user.now);
        assert_eq!(user.sees("other"), "other");
        user.passes(300);
        user.sees("other");
        // In the insert mode they do.
        let first = user.types("he");
        user.types("llo");
        user.echo.on_ack(first, user.now);
        assert_eq!(user.sees("otherhe"), "otherhello");
        user.key("\x1b");
        user.types("dd");
        assert_eq!(user.sees("otherhe"), "otherhello");
    }

    #[test]
    fn a_fast_connection_shows_only_what_came_until_it_stalls() {
        let mut user = Slow::new().knows("$ ");
        user.echo.set_rtt_ms(10);
        user.sees("$ ");
        user.types("ls");
        assert_eq!(user.sees("$ "), "$ ");
        assert!(user.echo.wants_frame(user.now));
        user.passes(60);
        assert_eq!(user.sees("$ "), "$ ls");
        assert!(!user.echo.wants_frame(user.now));
    }

    #[test]
    fn a_terminal_that_echoes_needs_no_prompt() {
        let mut user = Slow::new();
        user.echo.set_echo_enabled(true);
        user.sees("");
        user.types("hi");
        assert_eq!(user.sees(""), "hi");
    }

    #[test]
    fn answers_of_the_terminal_do_not_end_a_line() {
        let mut user = Slow::new().knows("$ ");
        user.sees("$ ");
        user.types("ls");
        user.sent += 3;
        (user.echo).on_input(user.sent, b"\x1b[I", false, user.now);
        user.types(" -l");
        assert_eq!(user.sees("$ "), "$ ls -l");
    }
}
