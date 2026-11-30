//! Copy mode: vim motions over the screen and history, selections and copying.

use kukka_vt::{CellPoint, CopyModeKey, KeyCode, KeyEvent, Mods, RenderView, Vt};

/// 20x4 with one row of history: `alpha beta-gamma` (scrolled off), `  delta epsilon`, a
/// blank row, `zeta_eta theta` and the prompt `$ ` with the cursor after it.
fn terminal() -> Vt {
    let mut vt = Vt::new(20, 4).unwrap();
    vt.feed(b"alpha beta-gamma\r\n  delta epsilon\r\n\r\nzeta_eta theta\r\n$ ");
    vt
}

fn key(vt: &mut Vt, text: &str) -> CopyModeKey {
    vt.copy_mode_key(&KeyEvent::text(KeyCode::Unidentified, Mods::empty(), text))
}

/// Type `keys` one character each; all are expected to be handled.
fn keys(vt: &mut Vt, keys: &str) {
    for c in keys.chars() {
        assert_eq!(key(vt, &c.to_string()), CopyModeKey::Handled, "{c:?}");
    }
}

fn ctrl(vt: &mut Vt, c: char) -> CopyModeKey {
    vt.copy_mode_key(&KeyEvent::text(
        KeyCode::Unidentified,
        Mods::CTRL,
        &c.to_string(),
    ))
}

fn special(vt: &mut Vt, code: KeyCode) -> CopyModeKey {
    vt.copy_mode_key(&KeyEvent::press(code, Mods::empty()))
}

fn at(vt: &Vt) -> (u16, u64) {
    let p = vt.copy_mode_cursor().expect("copy mode is on");
    (p.col, p.row)
}

#[test]
fn moves_like_vim() {
    let mut vt = terminal();
    assert!(vt.enter_copy_mode());
    assert!(!vt.enter_copy_mode(), "already on");
    assert_eq!(at(&vt), (2, 4), "starts at the cursor");

    let moves = |vt: &mut Vt, typed: &str, expected: (u16, u64)| {
        keys(vt, typed);
        assert_eq!(at(vt), expected, "after {typed:?}");
    };
    moves(&mut vt, "k", (2, 3));
    moves(&mut vt, "0", (0, 3));
    moves(&mut vt, "w", (9, 3)); // zeta_eta is one word
    moves(&mut vt, "b", (0, 3));
    moves(&mut vt, "e", (7, 3));
    moves(&mut vt, "$", (13, 3));
    moves(&mut vt, "k", (13, 2)); // keeps the column on a blank row
    moves(&mut vt, "k", (13, 1));
    moves(&mut vt, "^", (2, 1));
    moves(&mut vt, "w", (8, 1));
    moves(&mut vt, "w", (0, 2)); // a blank line stops `w`
    moves(&mut vt, "w", (0, 3));
    moves(&mut vt, "b", (0, 2));
    moves(&mut vt, "b", (8, 1));

    // Into the history: the view follows.
    moves(&mut vt, "gg", (0, 0));
    assert_eq!(vt.viewport_top(), 0);
    moves(&mut vt, "w", (6, 0));
    moves(&mut vt, "w", (10, 0)); // punctuation is a word of its own
    moves(&mut vt, "0", (0, 0));
    moves(&mut vt, "3w", (11, 0));
    moves(&mut vt, "W", (2, 1)); // past the line end: the next line's first word
    moves(&mut vt, "B", (6, 0)); // beta-gamma is one WORD
    moves(&mut vt, "B", (0, 0));
    moves(&mut vt, "E", (4, 0));
    moves(&mut vt, "E", (15, 0));
    moves(&mut vt, "2l", (17, 0));
    moves(&mut vt, "20h", (0, 0));
    moves(&mut vt, "G", (0, 4));
    assert_eq!(vt.viewport_top(), 1, "back at the bottom");
    moves(&mut vt, "H", (0, 1));
    moves(&mut vt, "L", (0, 4));
    moves(&mut vt, "M", (0, 2));
    assert_eq!(special(&mut vt, KeyCode::ArrowUp), CopyModeKey::Handled);
    assert_eq!(ctrl(&mut vt, 'b'), CopyModeKey::Handled);
    assert_eq!(at(&vt), (0, 0), "a page up");

    // Keys without a use are swallowed; q ends.
    assert_eq!(key(&mut vt, "x"), CopyModeKey::Handled);
    assert_eq!(key(&mut vt, "q"), CopyModeKey::Exit);
    assert!(!vt.copy_mode() && vt.copy_mode_cursor().is_none());
    assert!(vt.take_replies().is_empty(), "nothing went to the program");
}

#[test]
fn selects_and_copies() {
    let mut vt = terminal();
    vt.enter_copy_mode();
    keys(&mut vt, "k0ve");
    assert_eq!(key(&mut vt, "y"), CopyModeKey::Copy("zeta_eta".into()));
    assert!(!vt.copy_mode() && !vt.has_selection());

    // Lines: whole rows, from wherever on them.
    vt.enter_copy_mode();
    keys(&mut vt, "Vkkk");
    assert_eq!(
        special(&mut vt, KeyCode::Enter),
        CopyModeKey::Copy("  delta epsilon\n\nzeta_eta theta\n$".into())
    );

    // A block; `o` swaps its ends; Escape drops the selection, then ends.
    vt.enter_copy_mode();
    keys(&mut vt, "gg");
    assert_eq!(ctrl(&mut vt, 'v'), CopyModeKey::Handled);
    keys(&mut vt, "je");
    assert_eq!(at(&vt), (6, 1));
    assert_eq!(vt.selection_text().as_deref(), Some("alpha b\n  delta"));
    keys(&mut vt, "o");
    assert_eq!(at(&vt), (0, 0));
    keys(&mut vt, "l");
    assert_eq!(vt.selection_text().as_deref(), Some("lpha b\n delta"));
    // `v` switches to characters from the same anchor, again stops selecting.
    keys(&mut vt, "v");
    assert_eq!(
        vt.selection_text().as_deref(),
        Some("lpha beta-gamma\n  delta")
    );
    keys(&mut vt, "v");
    assert!(!vt.has_selection());
    keys(&mut vt, "v");
    assert_eq!(special(&mut vt, KeyCode::Escape), CopyModeKey::Handled);
    assert!(vt.copy_mode() && !vt.has_selection());
    assert_eq!(key(&mut vt, "y"), CopyModeKey::Handled, "nothing to copy");
    assert_eq!(special(&mut vt, KeyCode::Escape), CopyModeKey::Exit);

    // Enter without a selection ends too, as does Ctrl-C.
    vt.enter_copy_mode();
    assert_eq!(special(&mut vt, KeyCode::Enter), CopyModeKey::Exit);
    vt.enter_copy_mode();
    assert_eq!(ctrl(&mut vt, 'c'), CopyModeKey::Exit);
}

#[test]
fn draws_its_cursor_instead_of_the_terminals() {
    let mut vt = terminal();
    let mut view = RenderView::new().unwrap();
    let cursor = |vt: &mut Vt, view: &mut RenderView| {
        let frame = vt.begin_render(view).unwrap().finish().unwrap();
        frame.cursor()
    };
    // The program hides its cursor; copy mode shows its own, also over history.
    vt.feed(b"\x1b[?25l");
    assert!(!cursor(&mut vt, &mut view).visible);
    vt.enter_copy_mode();
    keys(&mut vt, "kk");
    let state = cursor(&mut vt, &mut view);
    assert!(state.visible && !state.blinking);
    assert_eq!(state.position, Some(CellPoint { col: 2, row: 1 }));
    keys(&mut vt, "gg");
    assert_eq!(
        cursor(&mut vt, &mut view).position,
        Some(CellPoint { col: 0, row: 0 })
    );
    // Scrolled away from it, no cursor is drawn.
    vt.scroll(kukka_vt::Scroll::Bottom);
    assert_eq!(cursor(&mut vt, &mut view).position, None);
    vt.exit_copy_mode();
    assert!(!cursor(&mut vt, &mut view).visible, "the program's again");
}

/// 20x6 on the alternate screen, with a prompt on its row 2 and prompts on rows 0 and 4 of
/// the primary one.
fn prompts_on_both_screens() -> Vt {
    let mut vt = Vt::new(20, 6).unwrap();
    vt.feed(b"\x1b]133;A\x07$ one\r\n\r\n\r\n\r\n\x1b]133;A\x07$ two");
    vt.feed(b"\x1b[?1049h\x1b[3;1H\x1b]133;A\x07$ alt\x1b[4;1H");
    vt
}

#[test]
fn jumps_between_the_prompts_of_the_primary_screen() {
    let mut vt = prompts_on_both_screens();
    vt.feed(b"\x1b[?1049l");
    vt.enter_copy_mode();
    keys(&mut vt, "[");
    assert_eq!(at(&vt), (0, 0));
    keys(&mut vt, "]");
    assert_eq!(at(&vt), (0, 4));
}

#[test]
fn jumps_between_the_prompts_of_the_alternate_screen() {
    let mut vt = prompts_on_both_screens();
    vt.enter_copy_mode();
    keys(&mut vt, "]");
    assert_eq!(at(&vt), (0, 3), "no prompt below");
    keys(&mut vt, "[");
    assert_eq!(at(&vt), (0, 2));
    keys(&mut vt, "[");
    assert_eq!(at(&vt), (0, 2), "no prompt above");
}

#[test]
fn follows_output_and_ends_with_the_screen() {
    let mut vt = terminal();
    vt.enter_copy_mode();
    keys(&mut vt, "k");
    let before = vt.copy_mode_cursor().unwrap();
    vt.feed(b"\r\nmore\r\noutput\r\n");
    assert_eq!(vt.copy_mode_cursor(), Some(before), "on the same text");
    keys(&mut vt, "0ve");
    assert_eq!(key(&mut vt, "y"), CopyModeKey::Copy("zeta_eta".into()));

    // Positions belong to a screen: switching to the alternate one ends copy mode.
    vt.enter_copy_mode();
    vt.feed(b"\x1b[?1049h");
    assert_eq!(vt.copy_mode_cursor(), None);
    assert_eq!(key(&mut vt, "k"), CopyModeKey::Exit);
    assert!(!vt.copy_mode());
}
