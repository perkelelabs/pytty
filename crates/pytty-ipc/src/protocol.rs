//! The wire protocol: JSON lines. Each request is one line,
//! `{"v":1,"id":7,"cmd":"new-tab","cwd":"/tmp"}`, answered by one line,
//! `{"v":1,"id":7,"ok":true,"result":{...}}` or `{"v":1,"id":7,"ok":false,"error":"..."}`.
//! Requests on one connection are answered in order. See `docs/scripting.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The protocol version this build speaks. Servers reject other versions.
pub const PROTOCOL_VERSION: u32 = 1;

/// The name in `capabilities` of `hello` of a server that knows the space commands
/// (`new-space`, `rename-space`) and the `space` field of `new-tab` and `focus`. An older
/// server ignores a field that it does not know, so a client checks this name first.
pub const SPACES_CAPABILITY: &str = "spaces";

/// One request line.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Request {
    /// Protocol version.
    pub v: u32,
    /// Echoed in the response.
    #[serde(default)]
    pub id: u64,
    #[serde(flatten)]
    pub command: Command,
}

/// What to do. Pane, tab and window ids are the numbers `list` reports; a missing pane
/// means the focused pane of the focused window.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    /// Server and protocol version, and `capabilities`: the names of what the server
    /// knows past the first protocol ([`SPACES_CAPABILITY`]).
    Hello,
    /// Every window, tab and pane.
    List,
    /// The panes that need the user, failed, finished or work, or that have desktop
    /// notifications, in the order of the activity list.
    Activity,
    NewWindow {
        #[serde(flatten)]
        spawn: Spawn,
    },
    /// A new tab in the space of `pane`, or in `space`. It is the active tab of its space,
    /// and the window shows the same space as before.
    NewTab {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<u64>,
        #[serde(flatten)]
        spawn: Spawn,
    },
    /// A new space in the window of `pane`, with one tab, on screen. `name` is the name of
    /// the user; without it the name follows the directory.
    NewSpace {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(flatten)]
        spawn: Spawn,
    },
    /// Set the name of `space`, or of the space of `pane`; `null` follows the directory
    /// again.
    RenameSpace {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<u64>,
        name: Option<String>,
    },
    /// Split `pane`; `direction` is where the new pane goes (default right).
    Split {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default)]
        direction: SplitDirection,
        #[serde(flatten)]
        spawn: Spawn,
    },
    /// Type `text` into the pane (as if typed), or paste it (bracketed) with `paste`.
    SendText {
        #[serde(default)]
        pane: Option<u64>,
        text: String,
        #[serde(default)]
        paste: bool,
    },
    /// Focus a pane (selecting its tab and its space) and raise its window. With `space`:
    /// show that space, with the focus in the pane that had it there.
    Focus {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<u64>,
    },
    /// Set the title of the pane's tab; `null` follows the terminal title again.
    SetTitle {
        #[serde(default)]
        pane: Option<u64>,
        title: Option<String>,
    },
    /// Set a dynamic reported title on the pane itself (shown in pane title bars, automatic
    /// tab titles, and the agents list); `null` clears it back to the terminal title.
    SetPaneTitle {
        #[serde(default)]
        pane: Option<u64>,
        title: Option<String>,
    },
    /// Set the pane's badge; `null` removes it.
    SetBadge {
        #[serde(default)]
        pane: Option<u64>,
        badge: Option<String>,
    },
    /// Override the command saved for restoring the pane when its process is gone; `null`
    /// (or empty) clears the override. When `pid` is given, the override applies only while
    /// that process is still the pane's live root or foreground process.
    SetRestoreCommand {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default)]
        command: Option<Vec<String>>,
        #[serde(default)]
        pid: Option<u32>,
    },
    /// The pane's text: the visible screen, or with `scrollback` everything.
    GetText {
        #[serde(default)]
        pane: Option<u64>,
        #[serde(default)]
        scrollback: bool,
    },
    /// Options with their values (one with `key`).
    GetConfig {
        #[serde(default)]
        key: Option<String>,
    },
    /// Set one option in the config file (comments are kept); `null` resets it.
    SetConfig {
        key: String,
        value: serde_json::Value,
    },
    /// Run an action by id (`split:down`, `clear_scrollback`...) on a pane.
    Perform {
        #[serde(default)]
        pane: Option<u64>,
        action: String,
    },
    ToggleHotkeyWindow,
    /// A desktop notification.
    Notify {
        #[serde(default)]
        title: String,
        body: String,
    },
    /// Runtime diagnostics: process memory/CPU, slow operations, recent stalls, and per-pane stats.
    Diagnostics {
        #[serde(default)]
        reset: bool,
    },
    /// The state of the program in `pane`, for a hook that has no terminal: the root record
    /// of an OSC 7501 report, with the same checks and end rules. `pane` is necessary,
    /// because a report to a wrong pane is worse than none: a report never goes to the
    /// focused pane.
    Report {
        pane: u64,
        state: ReportState,
        /// With `blocked` only; dropped with another state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<ReportKind>,
        /// The program name for the agents list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        /// One line of plain text: what the program does, waits for or finished.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        msg: Option<String>,
    },
    /// Live-migrate local persistent sessions between `pytty-ptyd` and `tyttyy`.
    Migrate {
        target: MigrateTarget,
    },
}

/// Target backend for `pytty migrate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MigrateTarget {
    Tyttyy,
    Ptyd,
}

/// The `state` of `report`: the states of OSC 7501. `clear` removes the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Clear,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Permission,
    Question,
    Auth,
}

/// How to start a new pane's program.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Spawn {
    /// Starting directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Program and arguments instead of the login shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Profile for the new session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Extra environment variables for the new session.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Environment variables to unset for the new session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_remove: Vec<String>,
    /// Target `tyttyy` host (`"local"` or a configured `[[hosts]]` / SSH host name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Existing `tyttyy` session id or name to attach to on `host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Attach as read-only viewer instead of writer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub viewer: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitDirection {
    #[default]
    Right,
    Down,
    Left,
    Up,
}

/// One response line.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Response {
    pub v: u32,
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn new(id: u64, result: Result<serde_json::Value, String>) -> Self {
        match result {
            Ok(value) => Self {
                v: PROTOCOL_VERSION,
                id,
                ok: true,
                result: Some(value),
                error: None,
            },
            Err(error) => Self {
                v: PROTOCOL_VERSION,
                id,
                ok: false,
                result: None,
                error: Some(error),
            },
        }
    }
}

/// `list` result.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct WindowInfo {
    pub id: u64,
    pub focused: bool,
    /// The spaces of the window in their order. An app from before the spaces sends none.
    #[serde(default)]
    pub spaces: Vec<SpaceInfo>,
    /// The window shows its sidebar: with two or more spaces, or after `toggle_sidebar`. An
    /// app from before the sidebar sends none.
    #[serde(default)]
    pub sidebar: bool,
    /// The tabs of all spaces in one flat list, space by space (ADR 0030).
    pub tabs: Vec<TabInfo>,
}

/// A space of a window. Its id is new at each start of the app: after a restart, find a
/// space by its name or its number.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct SpaceInfo {
    pub id: u64,
    /// The name for people: the name that the user gave, else the name from its directory.
    pub name: String,
    /// Its machine: the name of a `[[hosts]]` entry or an SSH host. Not there for this
    /// computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Its position among the spaces of its machine in the window, from 1.
    pub number: usize,
    /// The space on screen: one space in each window.
    pub active: bool,
    /// The most urgent state of its panes: `blocked`, `error`, `done`, `working` or `idle`.
    /// Not there when no pane of the space reports a state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct TabInfo {
    pub id: u64,
    pub title: String,
    /// The tab on screen: one tab in each window.
    pub active: bool,
    /// The id of its space. An app from before the spaces sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<u64>,
    /// The active tab of its space: one tab in each space. The space shows this tab when
    /// it comes on screen. An app from before the spaces does not send it.
    #[serde(default)]
    pub active_in_space: bool,
    pub panes: Vec<PaneInfo>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct PaneInfo {
    pub id: u64,
    pub title: String,
    pub focused: bool,
    /// Shown in every tab of its window (`pin_pane`), so listed under each.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub pid: u32,
    pub columns: u16,
    pub rows: u16,
    /// The profile an automatic switching rule applied, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// The shell reported a prompt (OSC 133): shell integration works in this pane.
    #[serde(default)]
    pub prompt_marks: bool,
    /// The name of the agent program, when the pane is an agent pane (it is in the agents list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The state of the agent pane: `blocked`, `error`, `done`, `working`, `idle` or
    /// `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_state: Option<String>,
}

/// One pane of the `activity` result.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ActivityInfo {
    pub pane: u64,
    pub window: u64,
    /// `None` for a pinned pane, which shows in every tab of its window.
    pub tab: Option<u64>,
    /// The space of the tab; `None` for a pinned pane, and from an app from before the
    /// spaces.
    pub space: Option<u64>,
    /// Why the pane is in the list: `blocked`, `error`, `done`, `working` or
    /// `notifications`.
    pub group: String,
    pub title: String,
    /// For people: the group, the place and the directory (`Needs you · Tab 3 · /src`).
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_flat_json() {
        let request: Request =
            serde_json::from_str(r#"{"v":1,"id":3,"cmd":"split","direction":"down","cwd":"/tmp"}"#)
                .unwrap();
        assert_eq!(
            request.command,
            Command::Split {
                pane: None,
                direction: SplitDirection::Down,
                spawn: Spawn {
                    cwd: Some("/tmp".into()),
                    ..Spawn::default()
                },
            }
        );
        let line = serde_json::to_string(&Request {
            v: 1,
            id: 1,
            command: Command::SendText {
                pane: Some(4),
                text: "ls\n".into(),
                paste: false,
            },
        })
        .unwrap();
        assert_eq!(
            line,
            r#"{"v":1,"id":1,"cmd":"send-text","pane":4,"text":"ls\n","paste":false}"#
        );
        assert!(serde_json::from_str::<Request>(r#"{"v":1,"cmd":"fly"}"#).is_err());
        let ok =
            serde_json::to_string(&Response::new(1, Ok(serde_json::json!({"pane": 2})))).unwrap();
        assert_eq!(ok, r#"{"v":1,"id":1,"ok":true,"result":{"pane":2}}"#);
    }

    #[test]
    fn a_report_names_its_pane_and_a_known_state() {
        let line = r#"{"v":1,"id":1,"cmd":"report","pane":12,"state":"blocked","kind":"permission","app":"codex","msg":"approve Bash: ls"}"#;
        let request: Request = serde_json::from_str(line).unwrap();
        assert_eq!(
            request.command,
            Command::Report {
                pane: 12,
                state: ReportState::Blocked,
                kind: Some(ReportKind::Permission),
                app: Some("codex".into()),
                msg: Some("approve Bash: ls".into()),
            }
        );
        assert_eq!(serde_json::to_string(&request).unwrap(), line);
        let done = r#"{"v":1,"id":2,"cmd":"report","pane":3,"state":"done"}"#;
        let request: Request = serde_json::from_str(done).unwrap();
        assert_eq!(serde_json::to_string(&request).unwrap(), done);

        let bad = |line: &str| serde_json::from_str::<Request>(line).is_err();
        assert!(bad(r#"{"v":1,"cmd":"report","state":"done"}"#), "no pane");
        assert!(bad(r#"{"v":1,"cmd":"report","pane":3,"state":"busy"}"#));
        assert!(bad(r#"{"v":1,"cmd":"report","pane":3}"#), "no state");
        assert!(bad(
            r#"{"v":1,"cmd":"report","pane":3,"state":"blocked","kind":"later"}"#
        ));
    }
}
