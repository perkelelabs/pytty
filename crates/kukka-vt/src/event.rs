//! Side effects the running program asks for through escape sequences.

/// Something the program did that the embedder may want to react to. Collected while
/// feeding output and drained with [`crate::Vt::take_events`], in stream order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VtEvent {
    /// OSC 0/2.
    TitleChanged(String),
    /// OSC 7, OSC 9;9 or OSC 1337 CurrentDir. Usually a `file://host/path` URL.
    PwdChanged(String),
    /// BEL.
    Bell,
    /// OSC 9 or OSC 777 desktop notification.
    Notification { title: String, body: String },
    /// OSC 9;4.
    Progress(Progress),
    /// OSC 52, OSC 1337 Copy or kitty OSC 5522 write. Reads are not supported yet.
    ClipboardWrite {
        target: ClipboardTarget,
        /// Empty clears the clipboard.
        text: String,
    },
    /// OSC 52 with `?`: the program asks for the clipboard's contents. Answer, if at all,
    /// with [`crate::clipboard_reply`].
    ClipboardRead { target: ClipboardTarget },
    /// OSC 133 shell integration.
    Semantic(SemanticMark),
    /// The command line the user ran, read off the screen between the end of the prompt
    /// (OSC 133 `B`) and the start of the output (`C`). Follows `CommandExecuted`.
    CommandLine(String),
    /// OSC 7501 program status report (Program Status Protocol), validated.
    ProgramStatus(crate::ProgramStatusReport),
    /// OSC 7577 program resume report (Program Resume Protocol): the body after `7577;`,
    /// as sent and not checked. Check it with [`crate::check_report`] and the pane's token.
    ProgramResume(Vec<u8>),
    /// OSC 21337 iTerm2 session status.
    SessionStatus(crate::SessionStatusReport),
    /// The program reset the terminal (RIS, `ESC c`).
    FullReset,
    /// OSC 1337 `Key=Value` (iTerm2 extensions), passed through for the core to act on.
    /// CurrentDir and Copy are also reported as [`VtEvent::PwdChanged`] and
    /// [`VtEvent::ClipboardWrite`], SetBadgeFormat as [`VtEvent::BadgeFormat`].
    ITerm2 { key: String, value: Option<String> },
    /// OSC 1337 SetBadgeFormat, decoded: the badge (iTerm2 format, `\(...)` interpolations
    /// left as they are); empty removes it.
    BadgeFormat(String),
    /// OSC 1337 File with `inline=0`: the program sends a file to be saved (iTerm2's
    /// `it2dl`). Ask the user before writing it anywhere.
    Download { name: String, data: Vec<u8> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardTarget {
    Standard,
    /// The X11/Wayland primary selection.
    Primary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Progress {
    Remove,
    /// Determinate progress, 0..=100.
    Set(u8),
    Error(Option<u8>),
    Indeterminate,
    Paused(Option<u8>),
}

/// OSC 133 marks (FinalTerm protocol with iTerm2/kitty extensions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticMark {
    /// `A`: a prompt starts at the cursor.
    PromptStart { aid: Option<String> },
    /// `B`: the prompt ended; the user types the command from here.
    CommandStart,
    /// `C`: the command was submitted; its output starts here.
    CommandExecuted,
    /// `D`: the command finished.
    CommandFinished {
        exit_code: Option<i32>,
        aid: Option<String>,
    },
}
