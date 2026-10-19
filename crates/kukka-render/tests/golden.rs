//! Offscreen golden-image tests. Goldens live in `tests/golden/<platform>/` because each
//! platform rasterizes with its own text stack. Update them with
//! `KUKKA_UPDATE_GOLDENS=1 cargo test -p kukka-render --test golden`.

mod support;

use std::path::PathBuf;

use kukka_frame::{CursorShape, Frame};
use kukka_render::{Image, Padding, Renderer, SurfaceTarget};

const PLATFORM: &str = if cfg!(target_os = "macos") {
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
        ("cursor_hollow", support::cursor_scene(CursorShape::HollowBlock)),
        ("cursor_bar", support::cursor_scene(CursorShape::Bar)),
        ("cursor_underline", support::cursor_scene(CursorShape::Underline)),
        ("overlay", support::overlay_scene()),
        ("transparent", support::transparent_scene()),
        ("image", support::image_scene(cell)),
        ("image_layers", support::image_layers_scene(cell)),
        ("image_kitty", support::image_kitty_scene(cell)),
        ("icons", support::icons_scene()),
    ]
}

fn renderer() -> Renderer {
    let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (1, 1), SCALE, support::test_font()).unwrap();
    renderer.set_padding(Padding::uniform(PADDING));
    renderer
}

fn render(renderer: &mut Renderer, frame: &Frame) -> Image {
    let (cw, ch) = renderer.cell_size();
    let pad = 2 * (PADDING * SCALE) as u32;
    renderer
        .resize(frame.cols as u32 * cw + pad, frame.row_count() as u32 * ch + pad, SCALE)
        .unwrap();
    renderer.render(frame).unwrap();
    renderer.read_pixels().unwrap()
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(PLATFORM).join(format!("{name}.png"))
}

/// Pixels differing by more than [`TOLERANCE`] in any channel, and the largest difference.
fn difference(actual: &Image, golden: &Image) -> (usize, u8, Image) {
    let mut diff = Image { width: actual.width, height: actual.height, rgba: Vec::with_capacity(actual.rgba.len()) };
    let (mut count, mut max) = (0, 0);
    for (a, g) in actual.rgba.as_chunks::<4>().0.iter().zip(golden.rgba.as_chunks::<4>().0) {
        let d = a.iter().zip(g).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        max = max.max(d);
        if d > TOLERANCE {
            count += 1;
            diff.rgba.extend_from_slice(&[255, 0, 0, 255]);
        } else {
            diff.rgba.extend_from_slice(&[a[0] / 3, a[1] / 3, a[2] / 3, 255]);
        }
    }
    (count, max, diff)
}

#[test]
fn golden_images() {
    let update = std::env::var_os("KUKKA_UPDATE_GOLDENS").is_some();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("golden").join(PLATFORM);
    let mut renderer = renderer();
    let mut failures = Vec::new();
    for (name, frame) in cases(renderer.cell_size()) {
        let image = render(&mut renderer, &frame);
        let path = golden_path(name);
        if update {
            support::write_png(&path, &image);
            continue;
        }
        let Some(golden) = support::read_png(&path) else {
            failures.push(format!("{name}: no golden at {} (run with KUKKA_UPDATE_GOLDENS=1)", path.display()));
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
    assert!(failures.is_empty(), "golden mismatches:\n{}", failures.join("\n"));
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
    let mut builder = support::FrameBuilder { frame: next, default: support::style(support::theme::FG) };
    builder.cursor(3, 3, CursorShape::Block);
    let next = builder.finish();
    let incremental = render(&mut renderer, &next);

    let mut full = next.clone();
    full.full_redraw = true;
    full.rows[0] = frame.rows[0].clone();
    let expected = render(&mut self::renderer(), &full);
    assert!(incremental == expected, "incremental frame differs from a full redraw");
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
    assert!(render(&mut renderer, &cached) == with_image, "drawn from the cache");
    let mut dropped = cached.clone();
    dropped.dropped_images = vec![7];
    assert!(render(&mut renderer, &dropped) == without, "a dropped image no longer draws");
    assert!(render(&mut renderer, &cached) == without, "nor in later frames");
    assert!(render(&mut renderer, &frame) == with_image, "uploading the id again brings it back");
}
