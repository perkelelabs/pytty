//! What an agent shows only on its screen: what it does now, and how much of the limits of the
//! account is used, and the keys that send a waiting message at once.

use pytty_core::{KeyCode, KeyEvent, Mods};
use serde_json::{Value, json};

use super::Agent;

/// The rows at the end of the screen that can have the line of the work: the prompt, a list of
/// tasks and queued messages can be below it.
const WORK_ROWS: usize = 40;
/// The rows at the end that can have the status line.
const STATUS_ROWS: usize = 8;
/// The most characters of the line of the work.
const MAX_WORK: usize = 80;

/// The rows at the end of the screen that can have a prompt or selection hint.
const BLOCKED_ROWS: usize = 16;

/// Whether the terminal screen shows a prompt or selection UI waiting for the user.
pub fn blocked(agent: Agent, screen: &str) -> bool {
    let mut rows = screen
        .trim_end()
        .lines()
        .rev()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .take(BLOCKED_ROWS);
    match agent {
        Agent::Antigravity | Agent::Claude | Agent::Codex => rows.any(is_prompt_row),
    }
}

fn is_prompt_row(row: &str) -> bool {
    let lower = row.to_ascii_lowercase();
    let hints = [
        "esc to cancel",
        "enter to confirm",
        "enter to select",
        "enter to submit",
        "space to select",
        "allow once",
        "always allow",
        "allow for this session",
        "don't allow",
        "do you want to proceed",
        "do you want to run",
    ];
    if hints.iter().any(|hint| lower.contains(hint)) {
        return true;
    }
    ["[y/n]", "(y/n)"].iter().any(|tag| lower.ends_with(tag))
}

/// The words of the agent for its work and what it adds to them: `Transmuting…`, `12s · ↓ 1k
/// tokens`.
pub fn work(agent: Agent, screen: &str) -> Option<(String, String)> {
    let rows = screen.trim_end().lines().rev().take(WORK_ROWS);
    rows.map(str::trim).find_map(|row| match agent {
        Agent::Claude => claude(row),
        Agent::Codex => codex(row),
        Agent::Antigravity => antigravity(row),
    })
}

/// The row without the sign of a spinner at its start.
fn after_sign(row: &str, is_sign: impl Fn(char) -> bool) -> Option<&str> {
    let mut chars = row.chars();
    chars.next().filter(|c| is_sign(*c))?;
    chars.as_str().strip_prefix(' ').map(str::trim_start)
}

fn whole(text: &str, about: &str) -> Option<(String, String)> {
    let fits = !text.is_empty() && text.chars().count() <= MAX_WORK;
    fits.then(|| (text.to_owned(), about.trim().to_owned()))
}

/// `✽ Transmuting… (14m 24s · ↓ 5.0k tokens)`
fn claude(row: &str) -> Option<(String, String)> {
    let row = after_sign(row, |c| "·✢✳✶✻✽*".contains(c))?;
    let end = row.find('…')? + '…'.len_utf8();
    let (text, rest) = row.split_at(end);
    let rest = rest.trim();
    // Other text can have such a start and an ellipsis too, but it goes on after it.
    let about = match rest.strip_prefix('(') {
        Some(about) => about.strip_suffix(')').unwrap_or(about),
        None if rest.is_empty() => "",
        None => return None,
    };
    whole(text, &without_hint(about))
}

/// `• Working (5s • esc to interrupt)`
fn codex(row: &str) -> Option<(String, String)> {
    let row = after_sign(row, |c| !c.is_alphanumeric())?;
    let (text, about) = row.split_once(" (")?;
    let about = about.split_once(')').map_or(about, |(about, _)| about);
    about.contains("to interrupt").then_some(())?;
    whole(text, &without_hint(about))
}

/// `⣾ Running command... 18s`
fn antigravity(row: &str) -> Option<(String, String)> {
    let row = after_sign(row, |c| !c.is_alphanumeric()).unwrap_or(row);
    let (text, about) = row.split_once("...").or_else(|| row.split_once('…'))?;
    let about = about.trim().trim_matches(['(', ')']);
    let is_time = |word: &str| {
        word.ends_with(['h', 'm', 's']) && word.starts_with(|c: char| c.is_ascii_digit())
    };
    let is_work = text.starts_with(char::is_uppercase) && about.split(' ').all(is_time);
    (is_work || (about.is_empty() && WAITS.contains(&text))).then_some(())?;
    whole(&format!("{text}…"), about)
}

/// The lines of Antigravity that can come without a time.
const WAITS: [&str; 3] = ["Generating", "Thinking", "Working"];

/// The keys of the terminal are not those of the chat.
fn without_hint(about: &str) -> String {
    let parts = about.split(['·', '•']).map(str::trim);
    let kept: Vec<&str> = parts
        .filter(|part| !part.contains("to interrupt"))
        .collect();
    kept.join(" · ")
}

/// The keys that make the agent read the messages that wait at once, as its screen names them:
/// they can be other ones in the settings of the agent, and Claude Code has others for a terminal
/// that cannot report Ctrl+Enter. `None` when no message waits.
pub fn send_now(agent: Agent, screen: &str) -> Option<Vec<KeyEvent>> {
    let rows = screen.trim_end().lines().rev().take(WORK_ROWS);
    let keys = rows.map(str::trim).find_map(|row| match agent {
        // `⎿  Queued · ctrl+enter to send now`
        Agent::Claude => {
            let hint = row.strip_prefix('⎿')?.trim().strip_prefix("Queued · ")?;
            hint.strip_suffix(" to send now")
        }
        // `Messages to be submitted after next tool call (press esc to interrupt and send
        // immediately)`
        Agent::Codex => {
            let (before, _) = row.split_once(" to interrupt and send immediately")?;
            Some(before.rsplit_once("press ")?.1)
        }
        // `▸ the message (alt+m to send immediately)`
        Agent::Antigravity => {
            let hint = row.strip_suffix(" to send immediately)")?;
            Some(hint.rsplit_once('(')?.1)
        }
    })?;
    keys.split_whitespace().map(chord).collect()
}

/// `ctrl+enter`, `alt+m`
fn chord(name: &str) -> Option<KeyEvent> {
    let name = name.to_lowercase();
    let mut parts: Vec<&str> = name.split('+').collect();
    let key = parts.pop()?;
    let mut mods = Mods::empty();
    for part in parts {
        mods |= match part {
            "ctrl" | "control" => Mods::CTRL,
            "alt" | "option" | "opt" | "meta" => Mods::ALT,
            "shift" => Mods::SHIFT,
            _ => return None,
        };
    }
    let code = match key {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Escape,
        "tab" => KeyCode::Tab,
        letter if letter.len() == 1 => {
            let code = KeyCode::from_w3c(&format!("Key{}", letter.to_uppercase()))?;
            return Some(KeyEvent::text(code, mods, letter));
        }
        _ => return None,
    };
    Some(KeyEvent::press(code, mods))
}

/// The limits in a status line that shows them as `5h ▉░░░ 12% ↻3h31m` or `5h 12% resets in
/// 3h31m`, with the name
/// of a group of models before the window for some agents: `gemini:7d`.
pub fn limits(screen: &str) -> Vec<Value> {
    let mut rows: Vec<&str> = screen.trim_end().lines().rev().take(STATUS_ROWS).collect();
    rows.reverse();
    let words: Vec<&str> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    let mut found = Vec::new();
    for (at, name) in words.iter().enumerate() {
        if !["5h", "7d"].contains(&name.rsplit(':').next().unwrap_or("")) {
            continue;
        }
        // A bar can be between the name and the number.
        let next = words[at + 1..].iter().take(2);
        let used = next.enumerate().find_map(|(i, word)| {
            let used: f64 = word.strip_suffix('%')?.parse().ok()?;
            Some((at + 1 + i, used))
        });
        let Some((at, used)) = used else { continue };
        let reset = match words.get(at + 1..at + 4) {
            Some(["resets", "in", time]) => Some(*time),
            _ => words.get(at + 1).and_then(|word| word.strip_prefix('↻')),
        };
        found.push(json!({ "name": name, "used": used, "reset": reset }));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_of(agent: Agent, screen: &str) -> Option<(String, String)> {
        work(agent, screen)
    }

    fn pair(text: &str, about: &str) -> Option<(String, String)> {
        Some((text.to_owned(), about.to_owned()))
    }

    #[test]
    fn the_words_of_claude() {
        let screen = "● Done… (not this)\n\n❯ next\n  ⎿  Queued · ctrl+enter to send now\n\n\
            ✽ Transmuting… (14m 24s · ↓ 5.0k tokens)\n  ⎿  Tip: Use /btw\n\n────\n❯ Press up\n────\n  ~ │ x\n";
        let is = pair("Transmuting…", "14m 24s · ↓ 5.0k tokens");
        assert_eq!(work_of(Agent::Claude, screen), is);
        let hint = "✻ Fixing the bug… (3s · esc to interrupt)";
        assert_eq!(work_of(Agent::Claude, hint), pair("Fixing the bug…", "3s"));
        assert_eq!(work_of(Agent::Claude, "* Musing…"), pair("Musing…", ""));
        assert_eq!(work_of(Agent::Claude, "✻ Worked for 3m 2s"), None);
        assert_eq!(work_of(Agent::Claude, "* a list… that goes on"), None);
    }

    #[test]
    fn the_words_of_codex_and_antigravity() {
        let codex = "• Ran ls (ok)\n\n◦ Exploring the code (1m 05s • esc to interrupt)\n\n› Ask";
        assert_eq!(
            work_of(Agent::Codex, codex),
            pair("Exploring the code", "1m 05s")
        );
        assert_eq!(work_of(Agent::Codex, "• Ran ls (ok)"), None);
        let agy = "⣾ Running command... 1m 18s\n> ";
        assert_eq!(
            work_of(Agent::Antigravity, agy),
            pair("Running command…", "1m 18s")
        );
        assert_eq!(
            work_of(Agent::Antigravity, "Generating..."),
            pair("Generating…", "")
        );
        assert_eq!(work_of(Agent::Antigravity, "Wait... what is this"), None);
    }

    #[test]
    fn the_keys_that_send_now() {
        let keys = |agent, screen: &str| {
            let events = send_now(agent, screen)?.into_iter();
            Some(events.map(|e| (e.code, e.mods, e.text)).collect::<Vec<_>>())
        };
        let claude = "❯ next\n  ⎿  Queued · ctrl+enter to send now\n────\n❯ \n";
        let enter = (KeyCode::Enter, Mods::CTRL, None);
        assert_eq!(keys(Agent::Claude, claude), Some(vec![enter]));
        let two = "❯ next\n  ⎿  Queued · ctrl+x ctrl+s to send now\n";
        let letter = |code, text: &str| (code, Mods::CTRL, Some(text.to_owned()));
        assert_eq!(
            keys(Agent::Claude, two),
            Some(vec![letter(KeyCode::KeyX, "x"), letter(KeyCode::KeyS, "s")])
        );
        let agy = "▸ Say (it) now. (alt+m to send immediately)\n────\n>";
        assert_eq!(
            keys(Agent::Antigravity, agy),
            Some(vec![(KeyCode::KeyM, Mods::ALT, Some("m".to_owned()))])
        );
        let codex = "• Messages to be submitted after next tool call (press esc to interrupt and \
            send immediately)\n  ↳ next";
        assert_eq!(
            keys(Agent::Codex, codex),
            Some(vec![(KeyCode::Escape, Mods::empty(), None)])
        );
        // A text about it is not a message that waits.
        assert_eq!(keys(Agent::Claude, "press ctrl+enter to send now"), None);
        assert_eq!(
            keys(Agent::Codex, "• Working (5s • esc to interrupt)"),
            None
        );
    }

    #[test]
    fn the_limits_of_a_status_line() {
        let claude = "a 5h trip costs 9%\n1\n2\n3\n4\n5\n6\n7\n  Opus │ ▉▉ 77% 307k/1M │ 5h ▉░░░ 12% resets in 3h31m · 7d ▉▉░░ 40% resets in 4d18h │ $6";
        assert_eq!(
            limits(claude),
            [
                json!({ "name": "5h", "used": 12.0, "reset": "3h31m" }),
                json!({ "name": "7d", "used": 40.0, "reset": "4d18h" }),
            ]
        );
        let agy = "G │ 3p:5h ░░░ 0% · gemini:7d ▉▉░ 60% resets in 3d8h";
        assert_eq!(
            limits(agy),
            [
                json!({ "name": "3p:5h", "used": 0.0, "reset": null }),
                json!({ "name": "gemini:7d", "used": 60.0, "reset": "3d8h" }),
            ]
        );
        assert_eq!(
            limits("Opus │ 77% 307k/1M\n5h 12% ↻3h11m · 7d 40%"),
            [
                json!({ "name": "5h", "used": 12.0, "reset": "3h11m" }),
                json!({ "name": "7d", "used": 40.0, "reset": null }),
            ]
        );
        assert!(limits("in 5h we meet").is_empty());
    }

    #[test]
    fn prompts_on_the_screen() {
        let prompt = "Run command: rm -rf build\n  Allow once\n  Always allow\n  Esc to cancel";
        assert!(blocked(Agent::Antigravity, prompt));
        assert!(blocked(Agent::Claude, "Do you want to proceed? (y/n)"));
        assert!(!blocked(Agent::Antigravity, "Running command... 5s\n> "));
        assert!(!blocked(Agent::Antigravity, "Sure, I can help.\n> "));
    }
}
