use std::time::Duration;

use kukka_vt::{
    CellFlags, CellPoint, ClipboardTarget, Dirty, GridSize, KeyCode, KeyEvent, Mods, Progress,
    RenderView, Rgb, Scroll, SemanticMark, Vt, VtCell, VtColor, VtEvent,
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
    assert_eq!(cells[6].width, kukka_frame::CellWidth::Wide);
    assert_eq!(cells[7].width, kukka_frame::CellWidth::Spacer);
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
fn answers_queries() {
    let mut vt = Vt::new(80, 24).unwrap();
    vt.feed(b"hello\x1b[6n\x1b[c\x1b[>q");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(replies.contains("\x1b[1;6R"), "{replies:?}");
    assert!(replies.contains("\x1b[?62;22;52c"), "{replies:?}");
    assert!(replies.contains("kukka"), "{replies:?}");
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
        Err(kukka_vt::Error::UnsafePaste)
    ));
    assert!(vt.take_replies().is_empty());
    vt.paste("ls\n", true).unwrap();
    assert_eq!(vt.take_replies(), b"ls\r");
    vt.feed(b"\x1b[?2004h");
    vt.paste("a\nb", false).unwrap();
    assert_eq!(vt.take_replies(), b"\x1b[200~a\nb\x1b[201~");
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

#[test]
fn searches_scrollback() {
    let mut vt = Vt::new(20, 3).unwrap();
    let mut view = RenderView::new().unwrap();
    for i in 0..30 {
        vt.feed(format!("line {i} needle\r\n").as_bytes());
    }
    let status = vt.search("NEEDLE").unwrap();
    assert!(status.complete);
    assert_eq!(status.total_matches, 30);
    vt.search_select(true).unwrap();
    let frame = vt.begin_render(&mut view).unwrap().finish().unwrap();
    let highlights = frame.search_highlights();
    assert!(highlights.iter().any(|h| h.active && h.end - h.start == 5));
    drop(frame);
    assert_eq!(vt.search("").unwrap().total_matches, 0);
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
}
