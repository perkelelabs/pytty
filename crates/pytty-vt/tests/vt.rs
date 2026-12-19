use std::time::Duration;

use pytty_vt::{
    CellFlags, CellPoint, ClipboardTarget, Dirty, GridSize, KeyCode, KeyEvent, Mods, MouseAction,
    MouseButton, MouseEvent, ProgramState, Progress, RenderView, Rgb, ScreenPoint, Scroll,
    SearchCase, SearchCover, SearchQuery, SearchStatus, SemanticMark, Vt, VtCell, VtColor, VtEvent,
};

/// Render every row and return the text of each, trailing blanks trimmed.
fn screen(vt: &mut Vt, view: &mut RenderView) -> Vec<String> {
    let mut lines = Vec::new();
    let mut frame = vt.begin_render(view).unwrap().finish().unwrap();
    frame
        .for_each_row(false, |row| {
            let line: String = row.cells.iter().map(cell_text).collect();
            lines.push(line.trim_end().to_owned());
        })
        .unwrap();
    frame.mark_clean().unwrap();
    lines
}

fn cell_text(cell: &VtCell) -> &str {
    if cell.text.is_empty() {
        " "
    } else {
        &cell.text
    }
}

fn row_cells(vt: &mut Vt, view: &mut RenderView, y: u16) -> Vec<VtCell> {
    let mut out = Vec::new();
    let mut frame = vt.begin_render(view).unwrap().finish().unwrap();
    frame
        .for_each_row(false, |row| {
            if row.y == y {
                out = row.cells.to_vec();
            }
        })
        .unwrap();
    out
}

#[test]
fn renders_text_and_styles() {
    let mut vt = Vt::new(20, 4).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(
        b"plain \x1b[1;31mred\x1b[0m \x1b[38;2;1;2;3;48;5;200mrgb\x1b[0m\r\nwide: \xe4\xb8\x96\r\n",
    );
    let lines = screen(&mut vt, &mut view);
    assert_eq!(lines[0], "plain red rgb");
    assert_eq!(lines[1], "wide: \u{4e16}");

    let cells = row_cells(&mut vt, &mut view, 0);
    assert_eq!(cells[6].fg, VtColor::Palette(1));
    assert!(cells[6].flags.contains(CellFlags::BOLD));
    assert_eq!(cells[10].fg, VtColor::Rgb(Rgb::new(1, 2, 3)));
    assert_eq!(cells[10].bg, VtColor::Palette(200));
    let cells = row_cells(&mut vt, &mut view, 1);
    assert_eq!(cells[6].width, pytty_frame::CellWidth::Wide);
    assert_eq!(cells[7].width, pytty_frame::CellWidth::Spacer);
}

#[test]
fn tracks_dirty_rows() {
    let mut vt = Vt::new(10, 4).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"a\r\nb\r\nc");
    screen(&mut vt, &mut view);
    vt.feed(b"\x1b[2;1Hx");
    let mut frame = vt.begin_render(&mut view).unwrap().finish().unwrap();
    assert_eq!(frame.dirty(), Dirty::Partial);
    let mut dirty = Vec::new();
    frame.for_each_row(true, |row| dirty.push(row.y)).unwrap();
    // The written row and the row the cursor left.
    assert_eq!(dirty, vec![1, 2]);
}

#[test]
fn reports_events_in_order() {
    let mut vt = Vt::new(40, 5).unwrap();
    vt.feed(b"\x1b]2;hello\x07\x07\x1b]7;file://host/tmp\x1b\\");
    vt.feed(b"\x1b]9;done\x07\x1b]777;notify;Title;Body\x07\x1b]9;4;1;42\x07");
    vt.feed(b"\x1b]52;c;aGk=\x07\x1b]133;A\x07$ \x1b]133;D;1\x07\x1b]1337;SetUserVar=x=eQ==\x07");
    assert_eq!(
        vt.take_events(),
        vec![
            VtEvent::TitleChanged("hello".into()),
            VtEvent::Bell,
            VtEvent::PwdChanged("file://host/tmp".into()),
            VtEvent::Notification {
                title: String::new(),
                body: "done".into()
            },
            VtEvent::Notification {
                title: "Title".into(),
                body: "Body".into()
            },
            VtEvent::Progress(Progress::Set(42)),
            VtEvent::ClipboardWrite {
                target: ClipboardTarget::Standard,
                text: "hi".into()
            },
            VtEvent::Semantic(SemanticMark::PromptStart { aid: None }),
            VtEvent::Semantic(SemanticMark::CommandFinished {
                exit_code: Some(1),
                aid: None
            }),
            VtEvent::ITerm2 {
                key: "SetUserVar".into(),
                value: Some("x=eQ==".into())
            },
        ]
    );
    assert_eq!(vt.title(), "hello");
    assert!(vt.take_events().is_empty());
}

#[test]
fn describes_the_screen_for_screen_readers() {
    let mut vt = Vt::new(10, 4).unwrap();
    // A wide emoji outside the BMP (two UTF-16 units), wide CJK, a prompt with the cursor
    // after its trailing space.
    vt.feed("a\u{1f600}b\r\n\u{65e5}\u{672c}x\r\n$ ".as_bytes());
    let a11y = vt.accessibility_text();
    assert_eq!(a11y.text, "a\u{1f600}b\n\u{65e5}\u{672c}x\n$ \n");
    assert_eq!(a11y.line_starts, [0, 4, 8, 11]);
    assert_eq!(a11y.line_starts_utf16, [0, 5, 9, 12]);
    assert_eq!((a11y.cursor, a11y.cursor_utf16), (Some(10), Some(11)));
    assert_eq!(a11y.selection, None);
    // Selecting the cells of 本x.
    vt.select_cells(ScreenPoint::new(2, 1), ScreenPoint::new(4, 1), false)
        .unwrap();
    assert_eq!(
        vt.selection_range(),
        Some((ScreenPoint::new(2, 1), ScreenPoint::new(4, 1), false))
    );
    let a11y = vt.accessibility_text();
    assert_eq!(
        (a11y.selection, a11y.selection_utf16),
        (Some(5..7), Some(6..8))
    );
    // The generation moves when the visible text may have changed, not otherwise.
    let generation = vt.content_generation();
    assert_eq!(vt.content_generation(), generation);
    vt.feed(b"y");
    assert!(vt.content_generation() > generation);
}

#[test]
fn right_prompts_are_not_part_of_command_lines() {
    let mut vt = Vt::new(40, 6).unwrap();
    // The prompt, then a right prompt drawn at the edge (cursor saved and restored around
    // it), the typed command, Enter.
    vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b7\x1b[1;33H\x1b]133;P;k=r\x07[12:00]\x1b8");
    vt.feed(b"ls -la\r\n\x1b]133;C\x07");
    let lines: Vec<_> = vt
        .take_events()
        .into_iter()
        .filter_map(|e| match e {
            VtEvent::CommandLine(line) => Some(line),
            VtEvent::Semantic(SemanticMark::PromptStart { .. }) => Some("prompt".into()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        ["prompt", "ls -la"],
        "one prompt, the command without the clock"
    );

    // fish 4 reports the command line, and its right prompt comes without a mark.
    vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo \xc3\xa4\x1b[1;33H[12:00]\x1b[2;8H\r\n");
    vt.feed(b"\x1b]133;C;cmdline_url=echo%20%C3%A4\x07");
    let lines: Vec<_> = vt
        .take_events()
        .into_iter()
        .filter_map(|e| match e {
            VtEvent::CommandLine(line) => Some(line),
            _ => None,
        })
        .collect();
    assert_eq!(lines, ["echo \u{e4}"]);
}

#[test]
fn reads_command_lines_and_selects_output() {
    let mut vt = Vt::new(20, 8).unwrap();
    let command = |line: &str, output: &str, code: u8| {
        format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07{line}\r\n\x1b]133;C\x07{output}\r\n\x1b]133;D;{code}\x07"
        )
    };
    vt.feed(command("echo one", "one", 0).as_bytes());
    // A command line long enough to wrap.
    vt.feed(command("printf '%s\\n' two three", "two\r\nthree", 1).as_bytes());
    let events = vt.take_events();
    let lines: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            VtEvent::CommandLine(line) => Some(line.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(lines, ["echo one", "printf '%s\\n' two three"]);
    let executed = events
        .iter()
        .position(|e| *e == VtEvent::Semantic(SemanticMark::CommandExecuted))
        .unwrap();
    assert_eq!(
        events[executed + 1],
        VtEvent::CommandLine("echo one".into())
    );
    // The last command's output, and the first one's by pointing at it.
    assert!(vt.select_command_output(None).unwrap());
    assert_eq!(vt.selection_text().as_deref(), Some("two\nthree"));
    assert!(
        vt.select_command_output(Some(CellPoint { col: 1, row: 1 }))
            .unwrap()
    );
    assert_eq!(vt.selection_text().as_deref(), Some("one"));
}

#[test]
fn reports_program_status() {
    let mut vt = Vt::new(20, 4).unwrap();
    // Feature detection is answered; reports arrive in order with the reset between them.
    vt.feed(b"\x1b]7501;?\x1b\\x\x1b]7501;state=working:app=cargo\x07\x1bc\x1b]21337;status=Waiting;indicator=#ffa500\x07");
    assert_eq!(vt.take_replies(), b"\x1b]7501;?\x1b\\");
    let events = vt.take_events();
    assert!(matches!(
        &events[0],
        VtEvent::ProgramStatus(report)
            if report.state == ProgramState::Working && report.app.as_deref() == Some("cargo")
    ));
    // The engine also reports the progress the reset removed.
    let reset = events
        .iter()
        .position(|e| *e == VtEvent::FullReset)
        .unwrap();
    let VtEvent::SessionStatus(status) = events.last().unwrap() else {
        panic!("{events:?}");
    };
    assert!(reset > 0 && reset < events.len() - 1, "{events:?}");
    assert_eq!(
        (status.status.as_deref(), status.indicator.as_deref()),
        (Some("Waiting"), Some("#ffa500"))
    );
}

/// Claude Code sends the probe and then DA1 as the end mark of its queries: an answer
/// after the DA1 answer counts as no answer.
#[test]
fn answers_the_program_status_probe_before_a_later_query() {
    let mut vt = Vt::new(80, 24).unwrap();
    vt.feed(b"\x1b]7501;?\x1b\\\x1b[c");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(
        replies.starts_with("\x1b]7501;?\x1b\\\x1b[?62;"),
        "{replies:?}"
    );
}

#[test]
fn reports_clipboard_reads_for_the_embedder_to_answer() {
    let mut vt = Vt::new(20, 4).unwrap();
    vt.feed(b"\x1b]52;c;?\x07\x1b]52;p;?\x1b\\\x1b]52;c;aGk=\x07");
    assert_eq!(
        vt.take_events(),
        [
            VtEvent::ClipboardRead {
                target: ClipboardTarget::Standard
            },
            VtEvent::ClipboardRead {
                target: ClipboardTarget::Primary
            },
            VtEvent::ClipboardWrite {
                target: ClipboardTarget::Standard,
                text: "hi".into()
            },
        ]
    );
    // The engine answers nothing by itself.
    assert!(vt.take_replies().is_empty());
    assert_eq!(
        pytty_vt::clipboard_reply(ClipboardTarget::Standard, "hi"),
        b"\x1b]52;c;aGk=\x1b\\"
    );
}

#[test]
fn restores_contents_from_a_snapshot() {
    let mut vt = Vt::new(20, 4).unwrap();
    for i in 0..10 {
        vt.feed(format!("line {i}\r\n").as_bytes());
    }
    // A program left mouse reporting and bracketed paste on, mid-line.
    vt.feed(b"\x1b[?1000h\x1b[?2004h$ partial");
    let snapshot = vt.snapshot().unwrap();
    let mut restored = Vt::restore(&snapshot).unwrap();
    let mut view = RenderView::new().unwrap();
    assert_eq!(screen(&mut restored, &mut view)[2], "$ partial");
    assert_eq!(restored.cursor(), CellPoint { col: 0, row: 3 });
    assert!(!restored.mouse_tracking() && !restored.bracketed_paste());
    let found = search_everything(&mut restored, &SearchQuery::literal("line 0"));
    assert_eq!(found.total_matches, 1, "the scrollback came along");
    // A full-screen program was running: back on the shell's screen.
    let mut vt = Vt::new(20, 4).unwrap();
    vt.feed(b"$ vim\r\n\x1b[?1049h\x1b[Hediting");
    let mut restored = Vt::restore(&vt.snapshot().unwrap()).unwrap();
    assert!(!restored.alt_screen());
    let lines = screen(&mut restored, &mut view);
    assert_eq!(lines[0], "$ vim");
    assert!(!lines.iter().any(|l| l.contains("editing")));
    // Not a snapshot: an error, not a panic.
    assert!(Vt::restore(b"nonsense").is_err());
}

/// The engine decodes only snapshots of its own format number. A Ghostty pin with another
/// number makes the snapshots of the running programs useless after an update: a shell
/// pane loses its older screen and scrollback. When this test fails after a new pin, the
/// commit of the pin must say so in its message (the release notes come from the
/// commits). Then change the number here.
#[test]
fn the_snapshot_format_is_version_1() {
    let snapshot = Vt::new(20, 4).unwrap().snapshot().unwrap();
    assert_eq!(&snapshot[..8], b"GHOSTSNP", "not an engine snapshot");
    let version = u16::from_le_bytes([snapshot[8], snapshot[9]]);
    assert_eq!(version, 1, "the snapshot format changed");
}

#[test]
fn restored_rows_have_no_time() {
    let mut vt = Vt::new(20, 4).unwrap();
    vt.feed(b"line 0\r\nline 1\r\n$ ");
    let mut restored = Vt::restore(&vt.snapshot().unwrap()).unwrap();
    assert!(restored.row_times().is_empty());
    // The new shell's prompt: the restored rows above it still have no time.
    restored.feed(b"$ ");
    let rows: Vec<u16> = restored.row_times().iter().map(|(row, _)| *row).collect();
    assert_eq!(rows, [3]);
}

#[test]
fn a_resumed_terminal_keeps_the_screen_and_modes() {
    // A full-screen program that runs on: alternate screen, mouse reporting, bracketed
    // paste, kitty keyboard flags.
    let mut vt = Vt::new(20, 4).unwrap();
    vt.feed(b"$ app\r\n\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[>1u\x1b[2;3Hdrawn");
    let snapshot = vt.snapshot().unwrap();
    let mut resumed = Vt::resume(&snapshot).unwrap();
    assert!(resumed.alt_screen());
    assert!(resumed.mouse_tracking() && resumed.bracketed_paste());
    let mut view = RenderView::new().unwrap();
    assert_eq!(screen(&mut resumed, &mut view)[1], "  drawn");
    assert_eq!(resumed.cursor(), CellPoint { col: 7, row: 1 });
    let mut out = Vec::new();
    resumed
        .encode_key(&KeyEvent::text(KeyCode::KeyA, Mods::CTRL, "a"), &mut out)
        .unwrap();
    assert_eq!(out, b"\x1b[97;5u");
    // The same snapshot for a new program: the defaults.
    let restored = Vt::restore(&snapshot).unwrap();
    assert!(!restored.alt_screen());
    assert!(!restored.mouse_tracking() && !restored.bracketed_paste());
    assert!(Vt::resume(b"nonsense").is_err());
}

#[test]
fn rows_restored_under_a_full_screen_program_get_no_time() {
    let mut vt = Vt::new(20, 10).unwrap();
    vt.feed(b"old 1\r\nold 2\r\n$ app\r\n\x1b[?1049h\x1b[2J\x1b[5;1Hfull-screen");
    let mut resumed = Vt::resume(&vt.snapshot().unwrap()).unwrap();
    resumed.feed(b"\x1b[7;1Hmore");
    assert!(resumed.row_times().is_empty());
    // The program ends and the shell prompts below the restored rows.
    resumed.feed(b"\x1b[?1049l$ ");
    let rows = |vt: &Vt| -> Vec<u16> { vt.row_times().iter().map(|(row, _)| *row).collect() };
    assert_eq!(rows(&resumed), [3]);
    resumed.feed(b"echo new\r\nnew\r\n$ ");
    assert_eq!(rows(&resumed), [3, 4, 5]);
}

/// What a click on the top left cell sends to the program.
fn click_report(vt: &mut Vt) -> Vec<u8> {
    vt.resize(GridSize {
        cell_width: 8,
        cell_height: 16,
        ..vt.size()
    })
    .unwrap();
    let click = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Mods::empty(),
        x: 1.0,
        y: 1.0,
    };
    let mut out = Vec::new();
    vt.encode_mouse(&click, true, &mut out).unwrap();
    out
}

#[test]
fn the_mode_sequences_give_a_new_terminal_the_same_modes() {
    let starts: [&[u8]; 3] = [
        // herdr: all mouse modes and two encodings; kitty flags on the alternate screen.
        b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1015h\x1b[?1006h\x1b[?2004h\
          \x1b[?1004h\x1b[?2031h\x1b[?7l\x1b[>7u",
        // nvim: one mouse mode and one encoding.
        b"\x1b[?1049h\x1b[?1h\x1b=\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[>3u",
        // No program: the defaults.
        b"",
    ];
    for start in starts {
        let mut vt = Vt::new(20, 4).unwrap();
        vt.feed(start);
        let mut new = Vt::new(20, 4).unwrap();
        new.apply_modes(&vt.modes().to_sequences());
        assert_eq!(new.modes(), vt.modes(), "{start:?}");
        let program = !start.is_empty();
        assert_eq!(
            (
                new.alt_screen(),
                new.mouse_tracking(),
                new.bracketed_paste()
            ),
            (program, program, program),
            "{start:?}"
        );
        assert_eq!(click_report(&mut new), click_report(&mut vt), "{start:?}");
        let ctrl_a = KeyEvent::text(KeyCode::KeyA, Mods::CTRL, "a");
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        new.encode_key(&ctrl_a, &mut ours).unwrap();
        vt.encode_key(&ctrl_a, &mut theirs).unwrap();
        assert_eq!(ours, theirs, "{start:?}");
    }
}

#[test]
fn modes_change_only_with_listed_modes() {
    let mut vt = Vt::new(20, 4).unwrap();
    let start = vt.modes();
    for unlisted in [&b"\x1b[?2026h"[..], b"\x1b[?12h", b"plain text\r\n"] {
        vt.feed(unlisted);
        assert_eq!(vt.modes(), start, "{unlisted:?}");
    }
    for listed in [&b"\x1b[?2004h"[..], b"\x1b=", b"\x1b[?25l"] {
        let before = vt.modes();
        vt.feed(listed);
        assert_ne!(vt.modes(), before, "{listed:?}");
    }
}

#[test]
fn applied_modes_make_no_line_times_or_events() {
    let mut shell = Vt::new(20, 4).unwrap();
    shell.feed(b"\x1b[?2004h\x1b[?1h$ ");
    let mut vt = Vt::new(20, 4).unwrap();
    vt.apply_modes(&shell.modes().to_sequences());
    assert!(vt.bracketed_paste());
    assert!(vt.row_times().is_empty());
    assert!(vt.take_replies().is_empty());
    assert!(vt.take_events().is_empty());
    // In-band resize: the engine reports the size at once, as to the program that set it.
    shell.feed(b"\x1b[?2048h");
    let mut vt = Vt::new(20, 4).unwrap();
    vt.apply_modes(&shell.modes().to_sequences());
    assert_eq!(vt.take_replies(), b"\x1b[48;4;20;0;0t");
}

#[test]
fn compresses_idle_scrollback_without_losing_it() {
    let mut vt = long_history(20_000);
    let mut steps = 0;
    while vt.compress_scrollback() {
        steps += 1;
        assert!(steps < 100_000, "compression never finishes");
    }
    // Finished: nothing to do until the terminal changes.
    assert!(!vt.compress_scrollback());
    // The history reads back as it was.
    let found = search_everything(&mut vt, &SearchQuery::literal("needle"));
    assert_eq!(found.total_matches, 200);
    vt.scroll(Scroll::Top);
    let mut view = RenderView::new().unwrap();
    assert_eq!(screen(&mut vt, &mut view)[0], "needle 0");
    vt.feed(b"more output\r\n");
    vt.compress_scrollback();
}

#[test]
fn answers_queries() {
    let mut vt = Vt::new(80, 24).unwrap();
    vt.feed(b"hello\x1b[6n\x1b[c\x1b[>q");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(replies.contains("\x1b[1;6R"), "{replies:?}");
    assert!(replies.contains("\x1b[?62;4;22;52c"), "{replies:?}");
    assert!(replies.contains("pytty"), "{replies:?}");
}

/// Programs that redraw their whole screen (Claude Code and other full-screen programs) ask
/// for synchronized output with DECRQM and hold rendering with DECSET 2026 while they clear
/// and repaint; without both the user sees the cleared and half-painted screens.
#[test]
fn reports_and_holds_synchronized_output() {
    let mut vt = Vt::new(80, 24).unwrap();
    vt.feed(b"\x1b[>0q\x1b[?2026$p");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(
        replies.contains("\x1bP>|pytty"),
        "XTVERSION, asked first by Claude Code: {replies:?}"
    );
    assert!(
        replies.contains("\x1b[?2026;2$y"),
        "mode 2026 is known and reset: {replies:?}"
    );
    assert!(!vt.render_held());

    vt.feed(b"\x1b[?2026h\x1b[2J\x1b[3J\x1b[Hhalf");
    assert!(
        vt.render_held(),
        "rendering is held while the program repaints"
    );
    vt.feed(b"\x1b[?2026$p");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(replies.contains("\x1b[?2026;1$y"), "{replies:?}");
    vt.feed(b" done\x1b[?2026l");
    assert!(!vt.render_held());
}

#[test]
fn render_hold_follows_synchronized_output() {
    let mut vt = Vt::new(10, 2).unwrap();
    vt.feed(b"\x1b[?2026h");
    assert!(vt.render_held());
    vt.feed(b"x\x1b[?2026l");
    assert!(!vt.render_held());
}

#[test]
fn encodes_keys_for_current_modes() {
    let mut vt = Vt::new(80, 24).unwrap();
    let mut out = Vec::new();
    vt.encode_key(&KeyEvent::press(KeyCode::ArrowUp, Mods::empty()), &mut out)
        .unwrap();
    assert_eq!(out, b"\x1b[A");
    out.clear();
    vt.feed(b"\x1b[?1h");
    vt.encode_key(&KeyEvent::press(KeyCode::ArrowUp, Mods::empty()), &mut out)
        .unwrap();
    assert_eq!(out, b"\x1bOA");
    out.clear();
    vt.encode_key(&KeyEvent::text(KeyCode::KeyC, Mods::CTRL, "c"), &mut out)
        .unwrap();
    assert_eq!(out, b"\x03");
    out.clear();
    vt.encode_key(&KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a"), &mut out)
        .unwrap();
    assert_eq!(out, b"a");
    out.clear();
    // Kitty keyboard protocol, disambiguate flag.
    vt.feed(b"\x1b[>1u");
    vt.encode_key(&KeyEvent::text(KeyCode::KeyA, Mods::CTRL, "a"), &mut out)
        .unwrap();
    assert_eq!(out, b"\x1b[97;5u");
}

#[test]
fn pastes_bracketed_and_refuses_unsafe_text() {
    let mut vt = Vt::new(80, 24).unwrap();
    assert!(matches!(
        vt.paste("rm -rf /\n", false),
        Err(pytty_vt::Error::UnsafePaste)
    ));
    assert!(vt.take_replies().is_empty());
    vt.paste("ls\n", true).unwrap();
    assert_eq!(vt.take_replies(), b"ls\r");
    vt.feed(b"\x1b[?2004h");
    vt.paste("a\nb", false).unwrap();
    assert_eq!(vt.take_replies(), b"\x1b[200~a\nb\x1b[201~");
}

#[test]
fn unbracketed_paste_refuses_control_characters() {
    let mut vt = Vt::new(80, 24).unwrap();
    for text in ["a\x01\x0bb", "a\rb", "a\x7fb", "a\x1b[Ab", "a\nb"] {
        assert!(!vt.paste_is_safe(text), "{text:?}");
        assert!(matches!(
            vt.paste(text, false),
            Err(pytty_vt::Error::UnsafePaste)
        ));
    }
    assert!(vt.take_replies().is_empty());
    assert!(vt.paste_is_safe("a\tb é"));
    // Bracketed, the program takes the text literally.
    vt.feed(b"\x1b[?2004h");
    assert!(vt.paste_is_safe("a\x01\x0bb\rc"));
}

#[test]
fn selects_words_and_lines() {
    let mut vt = Vt::new(20, 3).unwrap();
    vt.resize(GridSize {
        cell_width: 8,
        cell_height: 16,
        ..GridSize::new(20, 3)
    })
    .unwrap();
    vt.feed(b"hello world\r\nsecond line");
    let at = CellPoint { col: 7, row: 0 };
    let t0 = Duration::from_secs(10);
    let interval = Duration::from_millis(400);
    assert_eq!(
        vt.selection_press(at, (60.0, 8.0), t0, interval).unwrap(),
        1
    );
    // Past the middle of column 3, so it is included.
    vt.selection_drag(CellPoint { col: 3, row: 1 }, (31.0, 24.0), false)
        .unwrap();
    vt.selection_release(None).unwrap();
    assert_eq!(vt.selection_text().as_deref(), Some("orld\nseco"));

    // Double click selects the word.
    let later = t0 + Duration::from_secs(5);
    vt.selection_press(at, (60.0, 8.0), later, interval)
        .unwrap();
    vt.selection_release(Some(at)).unwrap();
    let count = vt
        .selection_press(
            at,
            (60.0, 8.0),
            later + Duration::from_millis(100),
            interval,
        )
        .unwrap();
    vt.selection_release(Some(at)).unwrap();
    assert_eq!(count, 2);
    assert_eq!(vt.selection_text().as_deref(), Some("world"));

    vt.clear_selection().unwrap();
    assert!(!vt.has_selection());
    vt.select_all().unwrap();
    assert_eq!(
        vt.selection_text().as_deref(),
        Some("hello world\nsecond line")
    );
}

/// Search highlights in the current viewport as (row, first column, last column, active).
/// Search and let the history search finish, as the session's worker does.
fn search_everything(vt: &mut Vt, query: &SearchQuery) -> SearchStatus {
    vt.search(query).unwrap();
    while vt.search_step() {}
    vt.search_progress()
}

fn highlights(vt: &mut Vt, view: &mut RenderView) -> Vec<(u16, u16, u16, bool)> {
    let frame = vt.begin_render(view).unwrap().finish().unwrap();
    let mut out: Vec<_> = frame
        .search_highlights()
        .iter()
        .map(|h| (h.row, h.start, h.end, h.active))
        .collect();
    out.sort_unstable();
    out
}

#[test]
fn searches_scrollback_with_smart_case() {
    let mut vt = Vt::new(20, 3).unwrap();
    for i in 0..30 {
        let word = if i % 2 == 0 { "needle" } else { "NEEDLE" };
        vt.feed(format!("line {i} {word}\r\n").as_bytes());
    }
    // Lowercase: case-insensitive. An uppercase letter makes it exact.
    let status = vt.search(&SearchQuery::literal("needle")).unwrap();
    assert_eq!((status.total_matches, status.complete), (30, true));
    assert_eq!(
        vt.search(&SearchQuery::literal("NEEDLE"))
            .unwrap()
            .total_matches,
        15
    );
    let sensitive = SearchQuery {
        case: SearchCase::Sensitive,
        ..SearchQuery::literal("needle")
    };
    assert_eq!(vt.search(&sensitive).unwrap().total_matches, 15);
    // Literal text is not a pattern.
    assert_eq!(
        vt.search(&SearchQuery::literal("l.ne"))
            .unwrap()
            .total_matches,
        0
    );
    assert_eq!(
        vt.search(&SearchQuery::literal("")).unwrap().total_matches,
        0
    );
    assert!(!vt.search_active());
}

#[test]
fn searches_with_regular_expressions() {
    let mut vt = Vt::new(40, 5).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"error 404 at /a\r\nok 200\r\nerror 500 at /b\r\n");
    let status = vt.search(&SearchQuery::regex(r"error \d+")).unwrap();
    assert_eq!(status.total_matches, 2);
    // Every match is highlighted, not only the selected one.
    assert_eq!(
        highlights(&mut vt, &mut view),
        vec![(0, 0, 8, false), (2, 0, 8, false)]
    );
    assert!(matches!(
        vt.search(&SearchQuery::regex("error (")),
        Err(pytty_vt::Error::InvalidPattern(_))
    ));
}

#[test]
fn matches_span_soft_wrapped_rows_and_wide_characters() {
    let mut vt = Vt::new(10, 4).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed("0123456789abcdef\r\n\u{65e5}\u{672c}\u{8a9e} x\r\n".as_bytes());
    assert_eq!(
        vt.search(&SearchQuery::literal("89ab"))
            .unwrap()
            .total_matches,
        1
    );
    assert_eq!(
        highlights(&mut vt, &mut view),
        vec![(0, 8, 9, false), (1, 0, 1, false)]
    );
    // Each wide character covers two columns.
    vt.search(&SearchQuery::literal("\u{8a9e} x")).unwrap();
    assert_eq!(highlights(&mut vt, &mut view), vec![(2, 4, 7, false)]);
}

#[test]
fn matches_across_a_wide_character_that_wrapped() {
    // The wide character does not fit in the last column and starts the next row.
    let mut vt = Vt::new(10, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed("012345678\u{65e5}x".as_bytes());
    assert_eq!(
        vt.search(&SearchQuery::literal("8\u{65e5}"))
            .unwrap()
            .total_matches,
        1
    );
    assert_eq!(
        highlights(&mut vt, &mut view),
        vec![(0, 8, 9, false), (1, 0, 1, false)]
    );
}

#[test]
fn matches_after_grapheme_clusters() {
    let line = "e\u{301}\u{2764}\u{fe0f}\u{1f468}\u{200d}\u{1f469} x";
    // Every codepoint with a width gets its own cells unless grapheme clustering (mode
    // 2027) is on, which makes the heart with VS16 and the ZWJ sequence one wide cell
    // each. The last line is printed with clustering, which is then turned off again.
    for (before, after, col) in [
        ("", "", 7),
        ("\x1b[?2027h", "", 6),
        ("\x1b[?2027h", "\x1b[?2027l", 6),
    ] {
        let mut vt = Vt::new(20, 3).unwrap();
        let mut view = RenderView::new().unwrap();
        vt.feed(format!("{before}{line}{after}").as_bytes());
        vt.search(&SearchQuery::literal("x")).unwrap();
        assert_eq!(
            highlights(&mut vt, &mut view),
            vec![(0, col, col, false)],
            "{before:?} {after:?}"
        );
    }
}

#[test]
fn follows_new_output_and_selects_matches() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"foo 1\r\n");
    assert_eq!(
        vt.search(&SearchQuery::literal("foo"))
            .unwrap()
            .total_matches,
        1
    );
    for i in 2..=20 {
        vt.feed(format!("filler\r\nfoo {i}\r\n").as_bytes());
    }
    let status = vt.search_progress();
    assert_eq!(status.total_matches, 20);

    // Walking towards older output starts at the newest match.
    let status = vt.search_select(true);
    assert_eq!(status.selected, Some(0));
    assert!(highlights(&mut vt, &mut view).iter().any(|h| h.3));
    // Wrapping from the oldest match back to the newest one.
    for _ in 0..19 {
        vt.search_select(true);
    }
    assert_eq!(vt.search_progress().selected, Some(19));
    vt.search_select(true);
    assert_eq!(vt.search_progress().selected, Some(0));
    // The oldest match scrolls into view when selected.
    vt.search_select(false);
    assert_eq!(vt.search_progress().selected, Some(19));
    assert!(
        vt.scrollbar().offset < 5,
        "scrolled to the top: {:?}",
        vt.scrollbar()
    );
    assert!(
        highlights(&mut vt, &mut view)
            .iter()
            .any(|&(_, _, _, active)| active)
    );

    // A reset clears everything; the search starts over on the empty screen.
    vt.reset();
    assert_eq!(vt.search_progress().total_matches, 0);
}

#[test]
fn follows_rows_rewritten_in_place() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"foo\r\nbar\r\nfoo");
    assert_eq!(
        vt.search(&SearchQuery::literal("foo"))
            .unwrap()
            .total_matches,
        2
    );
    assert_eq!(vt.search_select(true).selected, Some(0));
    // A program rewrites rows above the cursor; the selected match stays selected.
    vt.feed(b"\x1b[1;1Hqux");
    let status = vt.search_progress();
    assert_eq!((status.total_matches, status.selected), (1, Some(0)));
    vt.feed(b"\x1b[2;1Hfoo");
    assert_eq!(vt.search_progress().total_matches, 2);
    assert_eq!(
        highlights(&mut vt, &mut view),
        vec![(1, 0, 2, false), (2, 0, 2, true)]
    );
}

/// A grid of `cols` x `rows` cells of 10 x 20 device pixels with 4 pixels of padding, and a
/// find panel that covers its top two rows and its right ten columns (both in part).
fn find_panel_over(cols: u16, rows: u16) -> (Vt, SearchCover) {
    let mut vt = Vt::new(cols, rows).unwrap();
    vt.resize(GridSize {
        cell_width: 10,
        cell_height: 20,
        padding_x: 4,
        padding_y: 4,
        ..GridSize::new(cols, rows)
    })
    .unwrap();
    let cover = SearchCover {
        left: 4 + u32::from(cols - 10) * 10 + 5,
        bottom: 4 + 2 * 20 - 3,
    };
    (vt, cover)
}

#[test]
fn scrolls_the_selected_match_clear_of_the_find_panel() {
    let (mut vt, cover) = find_panel_over(40, 10);
    let mut view = RenderView::new().unwrap();
    vt.set_search_cover(Some(cover));
    for i in 0..50 {
        vt.feed(format!("line {i}\r\n").as_bytes());
    }
    // The match ends at the right edge of the top row of the screen, under the panel.
    vt.feed(format!("{:>40}\r\n", "needle").as_bytes());
    for i in 0..8 {
        vt.feed(format!("tail {i}\r\n").as_bytes());
    }
    vt.feed(b"$ ");
    let bottom = vt.scrollbar().offset;
    vt.search(&SearchQuery::literal("needle")).unwrap();
    assert_eq!(vt.search_select(true).selected, Some(0));
    // The view moved up by the two rows of the panel: the match is on the third row.
    assert_eq!(vt.scrollbar().offset, bottom - 2);
    assert_eq!(highlights(&mut vt, &mut view), vec![(2, 34, 39, true)]);
    assert!(!vt.search_match_covered());
}

#[test]
fn a_match_on_the_first_screen_stays_under_the_find_panel() {
    let (mut vt, cover) = find_panel_over(40, 10);
    vt.set_search_cover(Some(cover));
    // No scrollback above the match: the view cannot move.
    vt.feed(format!("{:>40}\r\n$ ", "needle").as_bytes());
    vt.search(&SearchQuery::literal("needle")).unwrap();
    assert_eq!(vt.search_select(true).selected, Some(0));
    assert_eq!(vt.scrollbar().offset, 0);
    assert!(vt.search_match_covered());
    // Closed, the panel covers nothing.
    vt.set_search_cover(None);
    assert!(!vt.search_match_covered());
}

#[test]
fn a_match_beside_the_find_panel_does_not_scroll() {
    let (mut vt, cover) = find_panel_over(40, 10);
    vt.set_search_cover(Some(cover));
    for i in 0..50 {
        vt.feed(format!("line {i}\r\n").as_bytes());
    }
    // On the top row, but left of the panel.
    vt.feed(b"needle at the left\r\n");
    for i in 0..8 {
        vt.feed(format!("tail {i}\r\n").as_bytes());
    }
    vt.feed(b"$ ");
    let bottom = vt.scrollbar().offset;
    vt.search(&SearchQuery::literal("needle")).unwrap();
    vt.search_select(true);
    assert_eq!(vt.scrollbar().offset, bottom);
    assert!(!vt.search_match_covered());
}

#[test]
fn a_match_out_of_view_comes_below_the_find_panel() {
    // Three rows: the middle row is under the panel, so the match comes to the last one.
    let (mut vt, cover) = find_panel_over(40, 3);
    let mut view = RenderView::new().unwrap();
    vt.set_search_cover(Some(cover));
    for i in 0..20 {
        vt.feed(format!("line {i}\r\n").as_bytes());
    }
    vt.feed(format!("{:>40}\r\n", "needle").as_bytes());
    for i in 0..20 {
        vt.feed(format!("tail {i}\r\n").as_bytes());
    }
    vt.search(&SearchQuery::literal("needle")).unwrap();
    vt.search_select(true);
    assert_eq!(highlights(&mut vt, &mut view), vec![(2, 34, 39, true)]);
    assert!(!vt.search_match_covered());
}

#[test]
fn matches_follow_dropped_scrollback() {
    let mut vt = Vt::new(20, 4).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.set_scrollback_limit(Some(1)).unwrap();
    let query = SearchQuery::regex(r"^x\d*7$");
    vt.search(&query).unwrap();
    let mut most = 0;
    for i in 0..20_000 {
        vt.feed(format!("\r\nx{i}").as_bytes());
        // Catch up now and then, as frames do, so the search follows incrementally.
        if i % 100 == 0 {
            most = most.max(vt.search_progress().total_matches);
        }
    }
    let total = vt.scrollbar().total;
    assert!(total < 20_000, "old scrollback was dropped: {total} rows");
    let kept = vt.search_progress();
    let kept_highlights = highlights(&mut vt, &mut view);
    // Searching afresh finds exactly the same.
    let fresh = search_everything(&mut vt, &query);
    assert_eq!(kept.total_matches, fresh.total_matches);
    assert_eq!(kept_highlights, highlights(&mut vt, &mut view));
    assert!(kept.total_matches > 0 && kept.total_matches <= most);
}

/// `count` lines, every hundredth with `needle <i>`.
fn long_history(count: u32) -> Vt {
    let mut vt = Vt::new(20, 5).unwrap();
    vt.set_scrollback_limit(None).unwrap();
    let mut text = String::new();
    for i in 0..count {
        if i % 100 == 0 {
            text.push_str(&format!("needle {i}\r\n"));
        } else {
            text.push_str(&format!("line {i}\r\n"));
        }
    }
    vt.feed(text.as_bytes());
    vt
}

#[test]
fn searches_long_history_in_the_background() {
    let mut vt = long_history(20_000);
    let query = SearchQuery::literal("needle");
    let first = vt.search(&query).unwrap();
    assert!(!first.complete && vt.search_pending(), "{first:?}");
    assert!(first.total_matches > 0 && first.total_matches < 200);
    assert_eq!(vt.take_search_update(), Some(first));
    assert_eq!(vt.take_search_update(), None);
    // The newest match stays selected while older ones are found.
    assert_eq!(vt.search_select(true).selected, Some(0));
    let mut steps = 0;
    while vt.search_step() {
        steps += 1;
    }
    let done = vt.search_progress();
    assert!(steps > 1, "{steps} steps");
    assert_eq!(
        (done.total_matches, done.complete, done.selected),
        (200, true, Some(0))
    );
    assert_eq!(vt.take_search_update(), Some(done));
}

#[test]
fn finding_older_searches_the_history_first() {
    let mut vt = long_history(20_000);
    let first = vt.search(&SearchQuery::literal("needle")).unwrap();
    assert!(!first.complete);
    // Walk from the newest match to the oldest: the history is searched on the way, so
    // nothing wraps around early.
    for k in 0..200 {
        let status = vt.search_select(true);
        assert_eq!(status.selected, Some(k));
    }
    let status = vt.search_progress();
    assert_eq!((status.total_matches, status.complete), (200, true));
    let preview = vt.search_preview(199).unwrap();
    assert_eq!(&preview.text[preview.range.clone()], "needle");
    assert_eq!(preview.text, "needle 0");
    // Then around to the newest again.
    assert_eq!(vt.search_select(true).selected, Some(0));
}

#[test]
fn selects_matches_by_index_and_previews_them() {
    let mut vt = long_history(1_000);
    let mut view = RenderView::new().unwrap();
    let status = vt.search(&SearchQuery::regex(r"needle \d+00")).unwrap();
    assert_eq!((status.total_matches, status.complete), (9, true));
    // Match 3 counted from the newest is "needle 600", far up in the scrollback.
    assert_eq!(vt.search_select_index(3).selected, Some(3));
    assert_eq!(screen(&mut vt, &mut view)[2], "needle 600");
    assert!(highlights(&mut vt, &mut view).contains(&(2, 0, 9, true)));
    let preview = vt.search_preview(3).unwrap();
    assert_eq!(
        (preview.text.as_str(), preview.range),
        ("needle 600", 0..10)
    );
    assert_eq!(vt.search_preview(9), None);
}

#[test]
fn a_flood_of_output_restarts_the_search_in_the_background() {
    let mut vt = long_history(100);
    let query = SearchQuery::literal("needle");
    assert_eq!(vt.search(&query).unwrap().total_matches, 1);
    // Far more output than a frame would search at once, with nothing rendered meanwhile.
    let mut text = String::new();
    for i in 0..30_000 {
        text.push_str(&format!("needle {i}\r\n"));
    }
    vt.feed(text.as_bytes());
    let now = vt.search_progress();
    assert!(!now.complete && now.total_matches < 1_000, "{now:?}");
    while vt.search_step() {}
    assert_eq!(vt.search_progress().total_matches, 30_001);
}

#[test]
fn grapheme_clustering_survives_resets() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    let x_column = |vt: &mut Vt, view: &mut RenderView| {
        row_cells(vt, view, 0).iter().position(|c| c.text == "x")
    };
    // Man, ZWJ, woman: one wide cell with clustering, two without.
    let line = "\u{1f468}\u{200d}\u{1f469}x";
    vt.feed(line.as_bytes());
    assert_eq!(x_column(&mut vt, &mut view), Some(4));
    vt.set_grapheme_clustering(true).unwrap();
    vt.reset();
    vt.feed(line.as_bytes());
    assert_eq!(x_column(&mut vt, &mut view), Some(2));
    // A program can still turn it off until the next reset.
    vt.feed(b"\x1b[?2027l\r\n");
    vt.feed(line.as_bytes());
    assert_eq!(
        row_cells(&mut vt, &mut view, 1)
            .iter()
            .position(|c| c.text == "x"),
        Some(4)
    );
    vt.reset();
    vt.feed(line.as_bytes());
    assert_eq!(x_column(&mut vt, &mut view), Some(2));
}

#[test]
fn reflows_on_resize() {
    let mut vt = Vt::new(10, 4).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"0123456789abcde");
    assert_eq!(screen(&mut vt, &mut view)[..2], ["0123456789", "abcde"]);
    vt.resize(GridSize::new(20, 4)).unwrap();
    assert_eq!(screen(&mut vt, &mut view)[0], "0123456789abcde");
}

#[test]
fn jumps_between_prompts() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    for i in 0..4 {
        vt.feed(format!("\x1b]133;A\x07$ cmd{i}\r\n\x1b]133;C\x07").as_bytes());
        for j in 0..5 {
            vt.feed(format!("out{i}.{j}\r\n").as_bytes());
        }
        vt.feed(b"\x1b]133;D;0\x07");
    }
    vt.scroll(Scroll::Prompt(-1));
    assert_eq!(screen(&mut vt, &mut view)[0], "$ cmd3");
    vt.scroll(Scroll::Prompt(-2));
    assert_eq!(screen(&mut vt, &mut view)[0], "$ cmd1");
    vt.scroll(Scroll::Prompt(1));
    assert_eq!(screen(&mut vt, &mut view)[0], "$ cmd2");
    let frame = vt.begin_render(&mut view).unwrap().finish().unwrap();
    assert_eq!(frame.prompt_marks(), &[(0, Some(0))]);
    drop(frame);
    vt.scroll(Scroll::Bottom);
    assert_eq!(
        vt.scrollbar().offset + vt.scrollbar().visible,
        vt.scrollbar().total
    );
}

fn prompt_marks(vt: &mut Vt, view: &mut RenderView) -> Vec<(u16, Option<i32>)> {
    let frame = vt.begin_render(view).unwrap().finish().unwrap();
    frame.prompt_marks().to_vec()
}

#[test]
fn primary_prompt_marks_do_not_show_on_the_alternate_screen() {
    let mut vt = Vt::new(20, 10).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\x1b]133;A\x07$ one\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
    vt.feed(b"\x1b]133;A\x07$ two\r\n\x1b]133;C\x07out\r\n\x1b]133;D;1\x07");
    let marks = [(0, Some(0)), (2, Some(1))];
    assert_eq!(prompt_marks(&mut vt, &mut view), marks);
    vt.feed(b"\x1b[?1049h");
    assert_eq!(prompt_marks(&mut vt, &mut view), []);
    vt.feed(b"\x1b[?1049l");
    assert_eq!(prompt_marks(&mut vt, &mut view), marks);
}

#[test]
fn alternate_prompt_marks_do_not_show_on_the_primary_screen() {
    let mut vt = Vt::new(20, 10).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\x1b[?1049h\x1b[4;1H\x1b]133;A\x07$ ");
    assert_eq!(prompt_marks(&mut vt, &mut view), [(3, None)]);
    vt.feed(b"\x1b[?1049l");
    assert_eq!(prompt_marks(&mut vt, &mut view), []);
}

#[test]
fn prompt_jumps_use_only_the_marks_of_the_active_screen() {
    let mut vt = Vt::new(20, 3).unwrap();
    vt.feed(b"\x1b]133;A\x07$ one\r\n\r\n\x1b]133;A\x07$ two\r\n\r\n\r\n\r\n\r\n\r\n");
    vt.feed(b"\x1b[?1049h\x1b[2;1H\x1b]133;A\x07$ alt");
    vt.scroll(Scroll::Prompt(2));
    assert_eq!(vt.viewport_top(), 0);
    vt.feed(b"\x1b[?1049l");
    // Prompts are on rows 0 and 2; the alternate screen has one on row 1.
    vt.scroll(Scroll::Prompt(-1));
    assert_eq!(vt.viewport_top(), 2);
    vt.scroll(Scroll::Prompt(-1));
    assert_eq!(vt.viewport_top(), 0);
}

#[test]
fn trigger_highlights_do_not_show_on_the_alternate_screen() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    let highlights = |vt: &mut Vt, view: &mut RenderView| -> Vec<(u16, u16, u16)> {
        let frame = vt.begin_render(view).unwrap().finish().unwrap();
        let highlights = frame.trigger_highlights();
        highlights.iter().map(|h| (h.row, h.start, h.end)).collect()
    };
    vt.feed(b"an error\r\n");
    let lines = vt.trigger_screen_lines(0..1);
    let red = Rgb { r: 255, g: 0, b: 0 };
    assert!(vt.add_trigger_highlight(&lines[0], 3..8, red, None));
    assert_eq!(highlights(&mut vt, &mut view), [(0, 3, 7)]);
    vt.feed(b"\x1b[?1049h");
    assert_eq!(highlights(&mut vt, &mut view), []);
    vt.feed(b"\x1b[?1049l");
    assert_eq!(highlights(&mut vt, &mut view), [(0, 3, 7)]);
}

#[test]
fn reports_hyperlinks() {
    let mut vt = Vt::new(20, 2).unwrap();
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ text");
    assert_eq!(
        vt.hyperlink_at(CellPoint { col: 1, row: 0 }).as_deref(),
        Some("https://example.com")
    );
    assert_eq!(vt.hyperlink_at(CellPoint { col: 6, row: 0 }), None);
    let cells = row_cells(&mut vt, &mut view, 0);
    assert!(cells[0].flags.contains(CellFlags::HYPERLINK));
    assert!(!cells[5].flags.contains(CellFlags::HYPERLINK));
    // The whole run of cells with the link.
    assert_eq!(
        vt.hyperlink_span(CellPoint { col: 2, row: 0 }),
        Some((
            "https://example.com".to_owned(),
            ScreenPoint::new(0, 0),
            ScreenPoint::new(3, 0)
        ))
    );
}

#[test]
fn maps_cells_to_line_text_and_back() {
    let mut vt = Vt::new(10, 4).unwrap();
    // A URL soft-wrapped over three rows, then wide characters.
    vt.feed("see https://ex.am/ple ok\r\n\u{65e5}\u{672c} x".as_bytes());
    let (line, byte) = vt.line_at(CellPoint { col: 5, row: 1 }).unwrap();
    assert_eq!(line.text(), "see https://ex.am/ple ok");
    assert_eq!(byte, 15);
    assert_eq!(
        vt.line_cells(&line, 4..21),
        Some((ScreenPoint::new(4, 0), ScreenPoint::new(0, 2)))
    );
    assert_eq!(vt.line_cells(&line, 4..4), None);
    // Both columns of a wide character map to it.
    let (line, byte) = vt.line_at(CellPoint { col: 3, row: 3 }).unwrap();
    assert_eq!((line.text(), byte), ("\u{65e5}\u{672c} x", 3));
    assert_eq!(vt.line_at(CellPoint { col: 5, row: 3 }).unwrap().1, 7);
    assert_eq!(vt.line_at(CellPoint { col: 8, row: 3 }), None);
    assert_eq!(
        vt.line_cells(&line, 3..6),
        Some((ScreenPoint::new(2, 3), ScreenPoint::new(3, 3)))
    );
    // Selecting the URL's cells copies it whole.
    vt.select_cells(ScreenPoint::new(4, 0), ScreenPoint::new(0, 2), false)
        .unwrap();
    assert_eq!(vt.selection_text().as_deref(), Some("https://ex.am/ple"));
    assert_eq!(
        vt.to_viewport(ScreenPoint::new(4, 2)),
        Some(CellPoint { col: 4, row: 2 })
    );
}

#[test]
fn appends_many_mouse_reports_to_one_buffer() {
    let mut vt = Vt::new(20, 3).unwrap();
    vt.resize(GridSize {
        cell_width: 8,
        cell_height: 16,
        ..GridSize::new(20, 3)
    })
    .unwrap();
    // X10 encoding: six bytes for each report.
    vt.feed(b"\x1b[?1000h");
    let wheel = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::WheelUp),
        mods: Mods::empty(),
        x: 0.0,
        y: 0.0,
    };
    let mut out = Vec::new();
    for _ in 0..5 {
        vt.encode_mouse(&wheel, false, &mut out).unwrap();
    }
    assert_eq!(out, b"\x1b[M`!!".repeat(5));
}

#[test]
fn copies_last_command_and_output() {
    let mut vt = Vt::new(40, 10).unwrap();
    assert!(!vt.has_last_command());
    assert_eq!(vt.last_command_text().unwrap(), None);

    // Basic command with output, followed by the next prompt.
    vt.feed(
        b"\x1b]133;A\x07$ \x1b]133;B\x07uptime\r\n\x1b]133;C\x0713:46 up 3 days\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
    );
    assert!(vt.has_last_command());
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ uptime\n13:46 up 3 days")
    );

    // Does not disturb an existing selection.
    vt.select_cells(ScreenPoint::new(0, 0), ScreenPoint::new(1, 0), false)
        .unwrap();
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ uptime\n13:46 up 3 days")
    );
    assert_eq!(vt.selection_text().as_deref(), Some("$"));

    // An empty Enter (as PowerShell sends 133;C on an empty prompt) keeps the previous command.
    vt.feed(b"\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ uptime\n13:46 up 3 days")
    );

    // A command with no output still returns the prompt and command line.
    vt.feed(b"true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(vt.last_command_text().unwrap().as_deref(), Some("$ true"));

    // Multi-line output while the command is still running (before 133;D).
    vt.feed(b"seq 2\r\n\x1b]133;C\x071\r\n2\r\n");
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ seq 2\n1\n2")
    );

    // Entering the alternate screen hides the primary-screen command until we return.
    vt.feed(b"\x1b[?1049h");
    assert!(!vt.has_last_command());
    assert_eq!(vt.last_command_text().unwrap(), None);
    vt.feed(b"\x1b[?1049l");
    assert!(vt.has_last_command());
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ seq 2\n1\n2")
    );

    // Clear scrollback at a prompt clears the tracked command.
    vt.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    assert!(vt.clear_scrollback());
    assert!(!vt.has_last_command());
    assert_eq!(vt.last_command_text().unwrap(), None);
}

#[test]
fn copies_last_command_with_wrapped_command_multiline_prompt_and_right_prompt() {
    let mut vt = Vt::new(30, 10).unwrap();

    // Multi-line prompt with a leading blank line (Starship add_newline) and a right prompt.
    vt.feed(
        b"\x1b]133;A\x07\r\n~/proj\r\n$ \x1b]133;B\x07echo hi\x1b[3;24H\x1b]133;P;k=r\x07[12:00]\r\n\x1b]133;C\x07hi\r\n\x1b]133;D;0\x07",
    );
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("~/proj\n$ echo hi\nhi")
    );

    // fish 4 reports cmdline_url= and draws an unmarked right prompt.
    vt.feed(
        b"\x1b]133;A\x07~> \x1b]133;B\x07echo ok\x1b[5;24H[12:01]\r\n\x1b]133;C;cmdline_url=echo%20ok\x07ok\r\n\x1b]133;D;0\x07",
    );
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("~> echo ok\nok")
    );

    // Wrapped command line is unwrapped.
    vt.feed(
        b"\x1b]133;A\x07$ \x1b]133;B\x07printf '%s\\n' alpha beta gamma delta\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07",
    );
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("$ printf '%s\\n' alpha beta gamma delta\nout")
    );

    // Full reset (RIS) drops the tracked command.
    vt.reset();
    assert!(!vt.has_last_command());
    assert_eq!(vt.last_command_text().unwrap(), None);
}

#[test]
fn copies_last_command_from_real_zsh_oh_my_zsh_stream() {
    let mut vt = Vt::new(80, 24).unwrap();
    // Exact stream captured from zsh 5.9 + oh-my-zsh (robbyrussell) + pytty-integration.zsh
    vt.feed(
        b"\x1b]133;A\x07\r\x1b[0m\x1b[27m\x1b[24m\x1b[J\x1b[01;32m\xe2\x9e\x9c  \x1b[36mpytty\x1b[00m \x1b[01;34mgit:(\x1b[31mmain\x1b[34m)\x1b[00m \x1b]133;B\x07\x1b[K\x1b[?1h\x1b=\x1b[?2004hu\x08uptime\x1b[?1l\x1b>\x1b[?2004l\r\r\n\x1b]2;uptime\x07\x1b]1;uptime\x07\x1b]133;C\x07\x1b]2;uptime\x07 22:58:20 up 22:27,  1 user,  load average: 1.40, 1.77, 2.23\r\n\x1b[1m\x1b[7m%\x1b[27m\x1b[1m\x1b[0m                                                                               \r \r\x1b]2;me@host:~/Projects/pytty\x07\x1b]1;..rojects/pytty\x07\x1b]7;file://host/home/me/Projects/pytty\x1b\\\x1b]133;D;0\x07\x1b]133;A\x07\r\x1b[0m\x1b[27m\x1b[24m\x1b[J\x1b[01;32m\xe2\x9e\x9c  \x1b[36mpytty\x1b[00m \x1b[01;34mgit:(\x1b[31mmain\x1b[34m)\x1b[00m \x1b]133;B\x07",
    );
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some(
            "\u{279c}  pytty git:(main) uptime\n 22:58:20 up 22:27,  1 user,  load average: 1.40, 1.77, 2.23"
        )
    );
}

#[test]
fn copies_first_command_after_resume_without_prompt_start_mark() {
    // Prompt was drawn before an app restart, so the resumed Vt never saw OSC 133 A/B
    // for this command, only C and D.
    let mut before = Vt::new(40, 8).unwrap();
    before.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    let snap = before.snapshot().unwrap();

    let mut resumed = Vt::resume(&snap).unwrap();
    resumed.feed(
        b"uptime\r\n\x1b]133;C\x0713:46 up 3 days\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
    );
    assert!(resumed.has_last_command());
    assert_eq!(
        resumed.last_command_text().unwrap().as_deref(),
        Some("$ uptime\n13:46 up 3 days")
    );
}

#[test]
fn kitty_keyboard_active_tracks_protocol_stack() {
    let mut vt = Vt::new(80, 24).unwrap();
    assert!(!vt.kitty_keyboard_active());

    // Push disambiguate escape codes (flag 1).
    vt.feed(b"\x1b[>1u");
    assert!(vt.kitty_keyboard_active());

    // Pop back to legacy keys.
    vt.feed(b"\x1b[<u");
    assert!(!vt.kitty_keyboard_active());

    // Flags are tracked per screen (primary vs alternate).
    vt.feed(b"\x1b[?1049h\x1b[>1u");
    assert!(vt.alt_screen());
    assert!(vt.kitty_keyboard_active());
    vt.feed(b"\x1b[?1049l");
    assert!(!vt.alt_screen());
    assert!(!vt.kitty_keyboard_active());
}

#[test]
fn records_direct_program_command_and_excludes_exit_notice() {
    let mut vt = Vt::new(40, 10).unwrap();
    vt.feed(b"first line\r\nsecond line\r\n");
    vt.record_program_command(Some("bash /tmp/test.sh".into()));
    // Simulated `[pytty]` notice written after recording.
    vt.feed(b"\x1b[0;1m[pytty] bash /tmp/test.sh ended (exit status 0).\x1b[0m\r\n");

    assert!(vt.has_last_command());
    assert_eq!(
        vt.last_command_text().unwrap().as_deref(),
        Some("bash /tmp/test.sh\nfirst line\nsecond line")
    );
    assert!(vt.select_command_output(None).unwrap());
    assert_eq!(
        vt.selection_text().as_deref(),
        Some("first line\nsecond line")
    );

    // A single line without trailing newline and an exact full-width line (pending wrap).
    let mut partial = Vt::new(10, 4).unwrap();
    partial.feed(b"no-nl");
    partial.record_program_command(Some("echo -n".into()));
    assert_eq!(
        partial.last_command_text().unwrap().as_deref(),
        Some("echo -n\nno-nl")
    );

    let mut exact = Vt::new(5, 4).unwrap();
    exact.feed(b"12345");
    exact.record_program_command(Some("exact".into()));
    assert_eq!(
        exact.last_command_text().unwrap().as_deref(),
        Some("exact\n12345")
    );

    // Empty output keeps only the header and leaves select_command_output false.
    let mut empty = Vt::new(40, 6).unwrap();
    empty.record_program_command(Some("true".into()));
    assert!(empty.has_last_command());
    assert_eq!(empty.last_command_text().unwrap().as_deref(), Some("true"));
    assert!(!empty.select_command_output(None).unwrap());

    // Existing OSC 133 command is never overwritten by record_program_command.
    let mut semantic = Vt::new(40, 8).unwrap();
    semantic.feed(
        b"\x1b]133;A\x07$ \x1b]133;B\x07uptime\r\n\x1b]133;C\x07up 1 day\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
    );
    semantic.record_program_command(Some("ignored".into()));
    assert_eq!(
        semantic.last_command_text().unwrap().as_deref(),
        Some("$ uptime\nup 1 day")
    );
}

#[test]
fn records_direct_program_command_across_restores_and_carried_text() {
    let mut first = Vt::new(40, 12).unwrap();
    first.feed(b"run 1\r\n");
    first.record_program_command(Some("script.sh".into()));
    first.feed(b"[pytty] script.sh ended (exit status 0).\r\n");
    let snap = first.snapshot().unwrap();

    // Re-run via Vt::restore with new output copies only the new run's output.
    let mut second = Vt::restore(&snap).unwrap();
    second.feed(b"run 2\r\n");
    second.record_program_command(Some("script.sh".into()));
    second.feed(b"[pytty] script.sh ended (exit status 0).\r\n");
    assert_eq!(
        second.last_command_text().unwrap().as_deref(),
        Some("script.sh\nrun 2")
    );
    assert!(second.select_command_output(None).unwrap());
    assert_eq!(second.selection_text().as_deref(), Some("run 2"));

    // Empty re-run via Vt::restore never captures the first run's notice.
    let mut empty_rerun = Vt::restore(&snap).unwrap();
    empty_rerun.record_program_command(Some("script.sh".into()));
    assert_eq!(
        empty_rerun.last_command_text().unwrap().as_deref(),
        Some("script.sh")
    );
    assert!(!empty_rerun.select_command_output(None).unwrap());

    // Carried text survives until a subsequent OSC 133 command replaces it.
    let mut shell = Vt::restore(&snap).unwrap();
    shell.set_carried_last_command("script.sh\nrun 1".into());
    assert!(shell.has_last_command());
    assert_eq!(
        shell.last_command_text().unwrap().as_deref(),
        Some("script.sh\nrun 1")
    );
    shell.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07pwd\r\n\x1b]133;C\x07/tmp\r\n\x1b]133;D;0\x07");
    assert_eq!(
        shell.last_command_text().unwrap().as_deref(),
        Some("$ pwd\n/tmp")
    );
}
