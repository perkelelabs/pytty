//! Inline images: kitty graphics, iTerm2 files and sixel, as frames see them.

use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kukka_vt::{CellPoint, FrameImages, GridSize, RenderView, Vt, VtEvent};

const CELL: (u32, u32) = (10, 20);

fn vt(cols: u16, rows: u16) -> Vt {
    let mut vt = Vt::new(cols, rows).unwrap();
    vt.resize(GridSize {
        cell_width: CELL.0,
        cell_height: CELL.1,
        ..GridSize::new(cols, rows)
    })
    .unwrap();
    vt
}

fn images(vt: &mut Vt, view: &mut RenderView) -> FrameImages {
    let mut frame = vt.begin_render(view).unwrap().finish().unwrap();
    frame.take_images()
}

fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn kitty_png(png: &[u8]) -> Vec<u8> {
    format!("\x1b_Ga=T,f=100,q=2;{}\x1b\\", STANDARD.encode(png)).into_bytes()
}

fn iterm2_file(args: &str, contents: &[u8]) -> Vec<u8> {
    format!("\x1b]1337;File={args}:{}\x07", STANDARD.encode(contents)).into_bytes()
}

/// A red sixel image `width` pixels wide and two bands (12 pixels) high.
fn sixel(width: u32) -> Vec<u8> {
    format!("\x1bP0;1;0q#1;2;100;0;0#1!{width}~-!{width}~\x1b\\").into_bytes()
}

#[test]
fn places_kitty_images_at_the_cursor() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    vt.feed(b"ab");
    vt.feed(&kitty_png(&png(30, 50, [0, 0, 255, 255])));
    let first = images(&mut vt, &mut view);
    assert_eq!(first.placements.len(), 1);
    let placement = first.placements[0];
    assert_eq!((placement.col, placement.row), (2, 0));
    assert_eq!(
        (placement.size, placement.source, placement.z),
        ([30, 50], None, 0)
    );
    assert_eq!(first.new.len(), 1);
    let upload = &first.new[0];
    assert_eq!(
        (upload.id, upload.width, upload.height),
        (placement.image_id, 30, 50)
    );
    assert_eq!(&upload.rgba[..4], &[0, 0, 255, 255]);
    // Kitty moves the cursor past the image, onto its last row.
    assert_eq!(vt.cursor(), CellPoint { col: 5, row: 2 });

    // Uploaded once.
    let again = images(&mut vt, &mut view);
    assert_eq!(again.placements, first.placements);
    assert!(again.new.is_empty() && again.dropped.is_empty());

    // Deleting frees it.
    vt.feed(b"\x1b_Ga=d,d=A,q=2\x1b\\");
    let gone = images(&mut vt, &mut view);
    assert!(gone.placements.is_empty());
    assert_eq!(gone.dropped, vec![placement.image_id]);
}

#[test]
fn shows_iterm2_files_where_iterm2_does() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    // Five cells wide: 100x40 scales to 50x20, one row.
    vt.feed(b"x");
    vt.feed(&iterm2_file(
        "inline=1;width=5",
        &png(100, 40, [255, 0, 0, 255]),
    ));
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 1);
    let placement = frame.placements[0];
    assert_eq!(
        (placement.col, placement.row, placement.size),
        (1, 0, [50, 20])
    );
    assert_eq!(placement.z, -1, "under text");
    assert_eq!((frame.new[0].width, frame.new[0].height), (50, 20));
    // The cursor waits right of the image on its last row.
    assert_eq!(vt.cursor(), CellPoint { col: 6, row: 0 });

    // Natural size, 25x45: three cells by three rows, so the cursor moves down two.
    vt.feed(b"\r\n");
    vt.feed(&iterm2_file("inline=1", &png(25, 45, [0, 255, 0, 255])));
    assert_eq!(vt.cursor(), CellPoint { col: 3, row: 3 });
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 2);
    let natural = frame.placements.iter().find(|p| p.row == 1).unwrap();
    assert_eq!((natural.col, natural.size), (0, [25, 45]));
}

#[test]
fn iterm2_files_can_arrive_in_parts() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    let encoded = STANDARD.encode(png(20, 20, [1, 2, 3, 255]));
    let (head, tail) = encoded.split_at(encoded.len() / 2);
    vt.feed(b"\x1b]1337;MultipartFile=inline=1\x07");
    vt.feed(format!("\x1b]1337;FilePart={head}\x07").as_bytes());
    vt.feed(format!("\x1b]1337;FilePart={tail}\x1b\\").as_bytes());
    vt.feed(b"\x1b]1337;FileEnd\x1b\\after");
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 1);
    assert_eq!(frame.placements[0].size, [20, 20]);
    // The ST after the image was not printed.
    assert_eq!(vt.text(false).unwrap().trim_end(), "  after");
}

#[test]
fn shows_sixel_images() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\x1b[c");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(
        replies.contains("\x1b[?62;4;22;52c"),
        "DA1 reports sixel: {replies:?}"
    );

    vt.feed(b"\x1b[3;5H");
    vt.feed(&sixel(20));
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 1);
    let placement = frame.placements[0];
    assert_eq!(
        (placement.col, placement.row, placement.size),
        (4, 2, [20, 12])
    );
    assert_eq!(placement.z, -1);
    assert_eq!(&frame.new[0].rgba[..4], &[255, 0, 0, 255]);
    // The cursor stays on the row of the last band, at the image's left edge.
    assert_eq!(vt.cursor(), CellPoint { col: 4, row: 2 });
}

#[test]
fn answers_sixel_graphics_queries() {
    let mut vt = vt(80, 24);
    vt.feed(b"\x1b[?1;1;0S\x1b[?2;1;0S\x1b[?2;4;0S\x1b[?3;1;0S");
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert_eq!(
        replies,
        "\x1b[?1;0;256S\x1b[?2;0;800;480S\x1b[?2;0;10000;10000S\x1b[?3;1;0S"
    );
}

#[test]
fn a_tall_sixel_scrolls_the_screen() {
    let mut vt = vt(20, 4);
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\x1b[4;1H");
    // 60 pixels: three rows, from the last row of the screen.
    let bands = "~-".repeat(9) + "~";
    vt.feed(format!("\x1bPq#1;2;0;0;100#1{bands}\x1b\\").as_bytes());
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 1);
    assert_eq!(frame.placements[0].row, 1, "scrolled up two rows");
    assert_eq!(vt.cursor(), CellPoint { col: 0, row: 3 });
}

#[test]
fn a_new_inline_image_replaces_the_one_under_it() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    vt.feed(&sixel(20));
    let first = images(&mut vt, &mut view);
    // Drawn again over itself, as an animation does.
    vt.feed(b"\x1b[H");
    vt.feed(&sixel(30));
    let second = images(&mut vt, &mut view);
    assert_eq!(second.placements.len(), 1);
    assert_eq!(second.placements[0].size, [30, 12]);
    assert_eq!(second.dropped, vec![first.placements[0].image_id]);
    // One beside it stays.
    vt.feed(b"\x1b[1;10H");
    vt.feed(&sixel(20));
    assert_eq!(images(&mut vt, &mut view).placements.len(), 2);
}

#[test]
fn images_leave_with_the_scrollback() {
    let mut vt = vt(20, 4);
    let mut view = RenderView::new().unwrap();
    vt.set_scrollback_limit(Some(1)).unwrap();
    vt.feed(&kitty_png(&png(10, 10, [9, 9, 9, 255])));
    let placed = images(&mut vt, &mut view);
    assert_eq!(placed.placements.len(), 1);
    for i in 0..20_000 {
        vt.feed(format!("\r\nline {i}").as_bytes());
    }
    assert!(vt.scrollbar().total < 20_000, "old scrollback was dropped");
    vt.scroll(kukka_vt::Scroll::Top);
    let after = images(&mut vt, &mut view);
    assert!(after.placements.is_empty());
    assert_eq!(after.dropped, vec![placed.placements[0].image_id]);
}

#[test]
fn images_stay_put_through_a_resize() {
    let mut vt = vt(40, 10);
    let mut view = RenderView::new().unwrap();
    vt.feed(b"\r\n\r\n");
    vt.feed(&kitty_png(&png(40, 40, [5, 5, 5, 255])));
    let before = images(&mut vt, &mut view);
    vt.resize(GridSize {
        cell_width: CELL.0,
        cell_height: CELL.1,
        ..GridSize::new(30, 8)
    })
    .unwrap();
    let after = images(&mut vt, &mut view);
    assert_eq!(after.placements, before.placements);
    assert!(after.new.is_empty() && after.dropped.is_empty());
}

#[test]
fn keeps_to_the_image_budget() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    // Room for one 50x50 image (10 000 bytes), not two.
    vt.set_image_memory(15_000).unwrap();
    vt.feed(&kitty_png(&png(50, 50, [1, 1, 1, 255])));
    vt.feed(&kitty_png(&png(50, 50, [2, 2, 2, 255])));
    let frame = images(&mut vt, &mut view);
    assert_eq!(frame.placements.len(), 1, "the oldest went");
    assert_eq!(&frame.new[0].rgba[..4], &[2, 2, 2, 255]);

    // Off: nothing is shown and DA1 stops offering sixel.
    vt.set_image_memory(0).unwrap();
    vt.feed(&sixel(20));
    vt.feed(&iterm2_file("inline=1", &png(10, 10, [0, 0, 0, 255])));
    vt.feed(&kitty_png(&png(10, 10, [0, 0, 0, 255])));
    vt.feed(b"\x1b[c");
    assert!(images(&mut vt, &mut view).placements.is_empty());
    let replies = String::from_utf8(vt.take_replies()).unwrap();
    assert!(replies.contains("\x1b[?62;22;52c"), "{replies:?}");
}

#[test]
fn files_not_inline_are_downloads() {
    let mut vt = vt(80, 24);
    let name = STANDARD.encode("notes.txt");
    vt.feed(&iterm2_file(&format!("name={name};size=5"), b"hello"));
    let downloads: Vec<_> = vt
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            VtEvent::Download { name, data } => Some((name, data)),
            _ => None,
        })
        .collect();
    assert_eq!(downloads, vec![("notes.txt".to_owned(), b"hello".to_vec())]);
}

#[test]
fn a_new_view_gets_every_image_again() {
    let mut vt = vt(80, 24);
    let mut view = RenderView::new().unwrap();
    vt.feed(&kitty_png(&png(10, 10, [7, 7, 7, 255])));
    assert_eq!(images(&mut vt, &mut view).new.len(), 1);
    assert!(images(&mut vt, &mut view).new.is_empty());
    view.forget_images();
    assert_eq!(images(&mut vt, &mut view).new.len(), 1);
}
