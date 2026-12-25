//! Offscreen golden-image tests. Goldens live in `tests/golden/<platform>/` because each
//! platform rasterizes with its own text stack. Update them with
//! `PYTTY_UPDATE_GOLDENS=1 cargo test -p pytty-render --test golden`; `PYTTY_GOLDEN_DUMP=DIR`
//! also writes every rendering to DIR, to compare two builds exactly.

mod support;

use std::path::PathBuf;

use pytty_frame::{
    BackgroundImage, Badge, BadgePosition, CellRect, CursorShape, Frame, ImageFit, Overlay,
    OverlayKind, Rgb,
};
use pytty_render::{Image, Padding, Renderer, SurfaceTarget};

const PLATFORM: &str = if cfg!(target_vendor = "apple") {
    "macos"
} else if cfg!(windows) {
    "windows"
} else {
    "linux"
};

/// Channel difference treated as identical (GPU rounding).
const TOLERANCE: u8 = 16;

const SCALE: f32 = 2.0;
const PADDING: f32 = 4.0;

/// The golden scenes, for cells of `cell` px.
fn cases(cell: (u32, u32)) -> Vec<(&'static str, Frame)> {
    vec![
        ("text", support::text_scene()),
        ("wide", support::wide_scene()),
        ("emoji_presentation", support::presentation_scene()),
        ("preedit", support::preedit_scene()),
        ("box", support::box_scene()),
        ("decoration", support::decoration_scene()),
        ("cursor_block", support::cursor_scene(CursorShape::Block)),
        (
            "cursor_hollow",
            support::cursor_scene(CursorShape::HollowBlock),
        ),
        ("cursor_bar", support::cursor_scene(CursorShape::Bar)),
        (
            "cursor_underline",
            support::cursor_scene(CursorShape::Underline),
        ),
        ("overlay", support::overlay_scene()),
        ("min_contrast", support::contrast_scene()),
        ("transparent", support::transparent_scene()),
        ("image", support::image_scene(cell)),
        ("image_layers", support::image_layers_scene(cell)),
        ("image_kitty", support::image_kitty_scene(cell)),
        ("icons", support::icons_scene()),
        ("badge", support::badge_scene()),
        ("flash", support::flash_scene()),
        ("cursor_guide", support::cursor_guide_scene()),
        ("broadcast", support::broadcast_scene()),
        ("timestamps", support::timestamps_scene()),
        ("timestamps_light", support::timestamps_light_scene()),
        ("timestamps_no_mark", support::timestamps_no_mark_scene()),
        (
            "timestamps_light_no_mark",
            support::timestamps_light_no_mark_scene(),
        ),
        (
            "background_cover",
            support::background_scene(40, ImageFit::Cover),
        ),
        (
            "background_contain",
            support::background_scene(41, ImageFit::Contain),
        ),
        (
            "background_tile",
            support::background_scene(42, ImageFit::Tile),
        ),
    ]
}

fn renderer() -> Renderer {
    let mut renderer = Renderer::new(
        SurfaceTarget::Offscreen,
        (1, 1),
        SCALE,
        support::test_font(),
    )
    .unwrap();
    renderer.set_padding(Padding::uniform(PADDING));
    renderer
}

fn render(renderer: &mut Renderer, frame: &Frame) -> Image {
    let (cw, ch) = renderer.cell_size();
    let pad = 2 * (PADDING * SCALE) as u32;
    renderer
        .resize(
            support::pane_cols(frame) as u32 * cw + pad,
            frame.row_count() as u32 * ch + pad,
            SCALE,
        )
        .unwrap();
    renderer.render(frame).unwrap();
    renderer.read_pixels().unwrap()
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(PLATFORM)
        .join(format!("{name}.png"))
}

/// Pixels differing by more than [`TOLERANCE`] in any channel, and the largest difference.
fn difference(actual: &Image, golden: &Image) -> (usize, u8, Image) {
    let mut diff = Image {
        width: actual.width,
        height: actual.height,
        rgba: Vec::with_capacity(actual.rgba.len()),
    };
    let (mut count, mut max) = (0, 0);
    for (a, g) in actual
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(golden.rgba.as_chunks::<4>().0)
    {
        let d = a
            .iter()
            .zip(g)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        max = max.max(d);
        if d > TOLERANCE {
            count += 1;
            diff.rgba.extend_from_slice(&[255, 0, 0, 255]);
        } else {
            diff.rgba
                .extend_from_slice(&[a[0] / 3, a[1] / 3, a[2] / 3, 255]);
        }
    }
    (count, max, diff)
}

#[test]
fn golden_images() {
    let update = std::env::var_os("PYTTY_UPDATE_GOLDENS").is_some();
    // Every rendering also goes here, to compare two builds exactly (`cmp -s`).
    let dump = std::env::var_os("PYTTY_GOLDEN_DUMP").map(PathBuf::from);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("golden")
        .join(PLATFORM);
    let mut renderer = renderer();
    let mut failures = Vec::new();
    for (name, frame) in cases(renderer.cell_size()) {
        let image = render(&mut renderer, &frame);
        if let Some(dump) = &dump {
            support::write_png(&dump.join(format!("{name}.png")), &image);
        }
        let path = golden_path(name);
        if update {
            support::write_png(&path, &image);
            continue;
        }
        let Some(golden) = support::read_png(&path) else {
            // Written out for CI's artifacts, where new Windows goldens come from.
            let actual_path = out.join(format!("{name}.actual.png"));
            support::write_png(&actual_path, &image);
            failures.push(format!(
                "{name}: no golden at {} (run with PYTTY_UPDATE_GOLDENS=1); rendered: {}",
                path.display(),
                actual_path.display()
            ));
            continue;
        };
        if (golden.width, golden.height) != (image.width, image.height) {
            support::write_png(&out.join(format!("{name}.actual.png")), &image);
            failures.push(format!(
                "{name}: size {}x{} != golden {}x{}",
                image.width, image.height, golden.width, golden.height
            ));
            continue;
        }
        let (count, max, diff) = difference(&image, &golden);
        // Allow a sliver of differing pixels (anti-aliasing on another GPU).
        let allowed = (image.rgba.len() / 4 / 1000).max(4);
        if count > allowed {
            let actual_path = out.join(format!("{name}.actual.png"));
            support::write_png(&actual_path, &image);
            support::write_png(&out.join(format!("{name}.diff.png")), &diff);
            failures.push(format!(
                "{name}: {count} pixels differ by more than {TOLERANCE} (max {max}); see {}",
                actual_path.display()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "golden mismatches:\n{}",
        failures.join("\n")
    );
}

/// Rebuilding only dirty rows (and the rows the cursor left and entered) must produce
/// exactly what a full redraw produces.
#[test]
fn incremental_matches_full_redraw() {
    let mut renderer = renderer();
    let mut frame = support::text_scene();
    frame.cursor = None;
    render(&mut renderer, &frame);

    let mut next = frame.clone();
    next.full_redraw = false;
    for row in &mut next.rows {
        row.dirty = false;
    }
    let style = next.rows[2].cells[0].style;
    let mut edit = support::FrameBuilder::new(next.cols, next.row_count());
    edit.put(2, 0, "changed ->", style);
    next.rows[2] = edit.frame.rows[2].clone();
    next.rows[2].dirty = true;
    // Clean rows may arrive without cells; the renderer must use its cached copy.
    next.rows[0].cells.clear();
    let mut builder = support::FrameBuilder {
        frame: next,
        default: support::style(support::theme::FG),
    };
    builder.cursor(3, 3, CursorShape::Block);
    let next = builder.finish();
    let incremental = render(&mut renderer, &next);

    let mut full = next.clone();
    full.full_redraw = true;
    full.rows[0] = frame.rows[0].clone();
    let expected = render(&mut self::renderer(), &full);
    assert!(
        incremental == expected,
        "incremental frame differs from a full redraw"
    );
}

/// Images upload once and stay cached by id until dropped. A dropped id draws nothing even if
/// a placement still names it, and uploading it again brings it back.
#[test]
fn images_are_cached_until_dropped() {
    let mut renderer = renderer();
    let frame = support::image_scene(renderer.cell_size());
    let with_image = render(&mut renderer, &frame);
    let mut no_images = frame.clone();
    no_images.images.clear();
    no_images.new_images.clear();
    let without = render(&mut self::renderer(), &no_images);
    assert!(with_image != without, "the scene shows its image");

    let mut cached = frame.clone();
    cached.new_images.clear();
    assert!(
        render(&mut renderer, &cached) == with_image,
        "drawn from the cache"
    );
    let mut dropped = cached.clone();
    dropped.dropped_images = vec![7];
    assert!(
        render(&mut renderer, &dropped) == without,
        "a dropped image no longer draws"
    );
    assert!(
        render(&mut renderer, &cached) == without,
        "nor in later frames"
    );
    assert!(
        render(&mut renderer, &frame) == with_image,
        "uploading the id again brings it back"
    );
}

/// Overlay fills look as [`Rgb::over`] says, so the core raises text to the minimum contrast
/// against what is really drawn under it.
#[test]
fn overlay_fills_blend_like_rgb_over() {
    use support::theme::*;
    let backgrounds = [BG, PAPER, Rgb::new(0x20, 0x40, 0x80)];
    let fills = [
        (OverlayKind::SearchMatch, YELLOW),
        (OverlayKind::ActiveSearchMatch, ORANGE),
        (OverlayKind::TriggerHighlight, Rgb::new(0x20, 0xc0, 0x60)),
    ];
    let mut b = support::FrameBuilder::new(fills.len() as u16, backgrounds.len() as u16);
    for (row, bg) in (0..).zip(backgrounds) {
        b.fill_bg(row, 0..fills.len() as u16, bg);
        for (col, (kind, color)) in (0..).zip(fills) {
            b.frame.overlays.push(Overlay {
                kind,
                rect: CellRect {
                    col,
                    row,
                    cols: 1,
                    rows: 1,
                },
                color,
            });
        }
    }
    let frame = b.finish();
    let mut renderer = renderer();
    let image = render(&mut renderer, &frame);
    let ((cw, ch), pad) = (renderer.cell_size(), (PADDING * SCALE) as u32);
    for overlay in &frame.overlays {
        let CellRect { col, row, .. } = overlay.rect;
        let bg = backgrounds[usize::from(row)];
        let expected = overlay.color.over(bg, overlay.kind.fill_alpha().unwrap());
        let (x, y) = (
            pad + u32::from(col) * cw + cw / 2,
            pad + u32::from(row) * ch + ch / 2,
        );
        let i = (y * image.width + x) as usize * 4;
        let drawn = &image.rgba[i..i + 3];
        let close = [expected.r, expected.g, expected.b]
            .iter()
            .zip(drawn)
            .all(|(e, d)| e.abs_diff(*d) <= 1);
        assert!(
            close,
            "{:?} {:?} over {bg:?}: drawn {drawn:?}, Rgb::over says {expected:?}",
            overlay.kind, overlay.color
        );
    }
}

/// The rectangle (x0, y0, x1, y1) where two renderings differ.
fn changed(a: &Image, b: &Image) -> Option<[u32; 4]> {
    let mut bounds: Option<[u32; 4]> = None;
    for (i, (pa, pb)) in a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0)
        .enumerate()
    {
        if pa != pb {
            let (x, y) = (i as u32 % a.width, i as u32 / a.width);
            let r = bounds.get_or_insert([x, y, x + 1, y + 1]);
            *r = [r[0].min(x), r[1].min(y), r[2].max(x + 1), r[3].max(y + 1)];
        }
    }
    bounds
}

/// Badges are as large as fit half the pane's width and a fifth of its height, 10 px
/// (logical) from the edges of their corner.
#[test]
fn badges_fill_their_share_of_the_pane_in_their_corner() {
    let mut renderer = renderer();
    let plain = support::FrameBuilder::new(40, 16).finish();
    let without = render(&mut renderer, &plain);
    let (w, h) = (without.width, without.height);
    let margin = (10.0 * SCALE) as u32;
    for (text, position) in [
        ("WIDE BADGE TEXT", BadgePosition::TopRight),
        ("TALL\nBADGE", BadgePosition::BottomLeft),
    ] {
        let mut frame = plain.clone();
        frame.badge = Some(Badge {
            text: text.into(),
            color: Rgb::WHITE,
            alpha: 1.0,
            position,
        });
        let [x0, y0, x1, y1] =
            changed(&render(&mut renderer, &frame), &without).expect("the badge draws");
        let (bw, bh) = (x1 - x0, y1 - y0);
        assert!(
            bw <= w / 2 && bh <= h / 5,
            "{text:?}: {bw}x{bh} exceeds half x a fifth of {w}x{h}"
        );
        assert!(
            bw * 10 >= w / 2 * 8 || bh * 10 >= h / 5 * 7,
            "{text:?}: {bw}x{bh} does not fill its share of {w}x{h}"
        );
        // Ink stops a little inside the text's box.
        let near = |edge: u32, expected: u32| edge.abs_diff(expected) <= margin;
        match position {
            BadgePosition::TopRight => assert!(
                near(x1, w - margin) && near(y0, margin),
                "{text:?} at {x0},{y0}-{x1},{y1}"
            ),
            _ => assert!(
                near(x0, margin) && near(y1, h - margin),
                "{text:?} at {x0},{y0}-{x1},{y1}"
            ),
        }
    }
    frame_without_badge_removes_it(&mut renderer, &plain, &without);
}

/// Taking the badge away draws the pane as before.
fn frame_without_badge_removes_it(renderer: &mut Renderer, plain: &Frame, without: &Image) {
    assert!(render(renderer, plain) == *without, "the badge is gone");
}

/// The background image mixes into the default background (padding and default cells) at
/// its opacity, in linear light, and leaves cells with their own background alone.
#[test]
fn background_image_mixes_into_the_default_background_only() {
    use support::theme::BLUE;
    let mut b = support::FrameBuilder::with_colors(6, 2, Rgb::WHITE, Rgb::BLACK);
    b.fill_bg(0, 0..3, BLUE);
    b.frame.new_images = vec![support::image(50, 4, 4, |_, _| [255, 0, 0, 255])];
    b.frame.background_image = Some(BackgroundImage {
        image_id: 50,
        opacity: 0.5,
        fit: ImageFit::Stretch,
    });
    let frame = b.finish();
    let mut renderer = renderer();
    let image = render(&mut renderer, &frame);
    let ((cw, ch), pad) = (renderer.cell_size(), (PADDING * SCALE) as u32);
    let pixel = |x: u32, y: u32| {
        let i = (y * image.width + x) as usize * 4;
        Rgb::new(image.rgba[i], image.rgba[i + 1], image.rgba[i + 2])
    };
    let red = Rgb::new(255, 0, 0).over(Rgb::BLACK, 128);
    let close =
        |a: Rgb, b: Rgb| a.r.abs_diff(b.r) <= 1 && a.g.abs_diff(b.g) <= 1 && a.b.abs_diff(b.b) <= 1;
    for (what, x, y, expected) in [
        ("padding", 1, 1, red),
        ("a default cell", pad + 4 * cw + cw / 2, pad + ch / 2, red),
        ("a blue cell", pad + cw / 2, pad + ch / 2, BLUE),
        ("a default cell below", pad + cw / 2, pad + ch + ch / 2, red),
    ] {
        assert!(
            close(pixel(x, y), expected),
            "{what}: {:?}, expected {expected:?}",
            pixel(x, y)
        );
    }
}

/// Background images are mipmapped, so a fine pattern shrunk a few times averages out
/// instead of aliasing.
#[test]
fn background_images_shrink_smoothly() {
    let mut b = support::FrameBuilder::with_colors(4, 2, Rgb::WHITE, Rgb::BLACK);
    b.frame.new_images = vec![support::image(51, 512, 512, |x, y| {
        if (x + y) % 2 == 0 {
            [255; 4]
        } else {
            [0, 0, 0, 255]
        }
    })];
    b.frame.background_image = Some(BackgroundImage {
        image_id: 51,
        opacity: 1.0,
        fit: ImageFit::Cover,
    });
    let image = render(&mut renderer(), &b.finish());
    // Half the light everywhere: sRGB 188.
    let worst = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0].abs_diff(188))
        .max()
        .unwrap();
    assert!(worst <= 8, "a pixel strays {worst} from the average grey");
}
