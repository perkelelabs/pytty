//! Scrolling moves cached rows instead of building them again, and panes with the same font
//! share their glyphs, both without changing a pixel.

mod support;

use kukka_frame::{CursorShape, Frame, Row};
use kukka_render::{Image, Padding, Renderer, SurfaceTarget};

const COLS: u16 = 40;
const ROWS: u16 = 12;

fn renderer() -> Renderer {
    let mut renderer =
        Renderer::new(SurfaceTarget::Offscreen, (1, 1), 2.0, support::test_font()).unwrap();
    renderer.set_padding(Padding::uniform(4.0));
    let (cw, ch) = renderer.cell_size();
    renderer
        .resize(u32::from(COLS) * cw + 16, u32::from(ROWS) * ch + 16, 2.0)
        .unwrap();
    renderer
}

fn render(renderer: &mut Renderer, frame: &Frame) -> Image {
    renderer.render(frame).unwrap();
    renderer.read_pixels().unwrap()
}

/// A screen showing `rows` (a window into a longer text), cursor on the last row.
fn screen(rows: &[Row]) -> Frame {
    let mut b = support::FrameBuilder::new(COLS, ROWS);
    b.frame.rows = rows.to_vec();
    b.cursor(0, ROWS - 1, CursorShape::Block);
    b.finish()
}

#[test]
fn scrolling_moves_rows_and_draws_what_a_full_redraw_draws() {
    let text = support::busy_rows(COLS, ROWS * 3, 7);
    let mut renderer = renderer();
    render(&mut renderer, &screen(&text[0..12]));
    // Output scrolls up a line, then the view three lines back, then five ahead: every row
    // of each frame is new at its index.
    for (top, new_rows) in [(1, 1), (4, 3), (2, 2), (7, 5)] {
        let frame = screen(&text[top..top + usize::from(ROWS)]);
        let image = render(&mut renderer, &frame);
        let stats = renderer.stats();
        // The rows the cursor leaves and enters are built again too.
        assert!(stats.rows_built <= new_rows + 2, "top {top}: {stats:?}");
        assert!(
            stats.rows_moved + new_rows >= u32::from(ROWS) - 2,
            "top {top}: {stats:?}"
        );
        assert!(
            image == render(&mut self::renderer(), &frame),
            "top {top}: moved rows draw like a full redraw"
        );
    }
}

#[test]
fn a_second_pane_finds_the_glyphs_of_the_first() {
    let frame = screen(&support::busy_rows(COLS, ROWS, 3));
    let mut first = renderer();
    let expected = render(&mut first, &frame);
    let mut second = renderer();
    let image = render(&mut second, &frame);
    assert_eq!(second.stats().glyphs_rasterized, 0, "{:?}", second.stats());
    assert!(
        image == expected,
        "the second pane draws what the first does"
    );
}
