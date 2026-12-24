//! Steady-state frames allocate nothing on the heap on the CPU side: building rows, shaping
//! (cached), glyph lookups, overlays, timestamps, the badge and the uploads' bookkeeping. The
//! renderer draws into a backend that only consumes what it is given, so wgpu's own per-frame
//! allocations (encoders, passes, submissions) do not count; `tests/allocations.rs` covers the
//! GPU side.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

use pytty_frame::{
    Badge, BadgePosition, CellRect, Frame, ImageData, Overlay, OverlayKind, Rgb, RowTimestamp,
    Timestamps,
};

use crate::backend::{AtlasKind, AtlasStore, Backend, DrawList, ErrorScope, Quad};
use crate::{Image, RenderError, Renderer, SurfaceTarget, support};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

/// Counts the allocations of threads that asked for it.
struct Counting;

impl Counting {
    fn count() {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|n| n.set(n.get() + 1));
        }
    }
}

// SAFETY: forwards to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        Self::count();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Heap allocations `f` makes on this thread.
fn allocations(f: impl FnOnce()) -> u64 {
    ALLOCATIONS.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));
    f();
    COUNTING.with(|c| c.set(false));
    ALLOCATIONS.with(Cell::get)
}

/// A backend that takes everything and draws nothing.
struct Sink;

const DEVICE: u64 = u64::MAX;

impl AtlasStore for Sink {
    fn device_id(&self) -> u64 {
        DEVICE
    }

    fn resize(&mut self, _: AtlasKind, _: u32) {}

    fn upload(&mut self, _: AtlasKind, _: [u32; 2], _: [u32; 2], data: &[u8]) {
        black_box(data);
    }

    fn submit(&mut self) {}

    fn allocations(&self) -> u64 {
        0
    }

    fn bytes(&self) -> u64 {
        0
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl Backend for Sink {
    fn max_texture_size(&self) -> u32 {
        4096
    }

    fn device_id(&self) -> u64 {
        DEVICE
    }

    fn new_atlas_store(&self) -> Box<dyn AtlasStore> {
        Box::new(Sink)
    }

    fn use_atlas(&mut self, _: &dyn AtlasStore) {}

    fn error_scope(&self) -> ErrorScope {
        ErrorScope::none()
    }

    fn device_lost(&self) -> bool {
        false
    }

    #[cfg(target_vendor = "apple")]
    fn trace_next_present(&mut self, _: crate::backend::PresentTrace) {}

    fn break_next_frame(&mut self) {}

    fn lose_device(&mut self) {}

    fn gpu_allocations(&self) -> u64 {
        0
    }

    fn gpu_memory(&self) -> u64 {
        0
    }

    fn trim(&mut self) {}

    fn drop_spare(&mut self) {}

    fn resize(&mut self, _: u32, _: u32) {}

    fn resize_grid(&mut self, _: u16, _: u16, _: u32) {}

    fn upload_backgrounds(&mut self, _: u16, rows: &mut dyn ExactSizeIterator<Item = &[[u8; 4]]>) {
        rows.for_each(|row| {
            black_box(row);
        });
    }

    fn upload_slots(&mut self, _: u32, slots: &mut dyn ExactSizeIterator<Item = &[Quad]>) {
        slots.for_each(|slot| {
            black_box(slot);
        });
    }

    fn upload_image(&mut self, image: &ImageData, _: bool) {
        black_box(image);
    }

    fn remove_image(&mut self, _: u64) {}

    fn image_size(&self, _: u64) -> Option<[u32; 2]> {
        None
    }

    fn set_badge(&mut self, badge: Option<([u32; 2], &[u8])>) {
        black_box(badge);
    }

    fn draw(&mut self, list: &DrawList<'_>) -> Result<(), RenderError> {
        black_box((list.rows, list.under, list.over));
        Ok(())
    }

    fn read_pixels(&mut self) -> Result<Image, RenderError> {
        Err(RenderError::WrongTarget("offscreen"))
    }

    #[cfg(target_os = "linux")]
    fn dmabuf(&mut self) -> Option<crate::DmabufFrame> {
        None
    }

    #[cfg(target_os = "linux")]
    fn release_dmabuf(&mut self, _: u64) {}
}

const COLS: u16 = 200;
const ROWS: u16 = 60;

fn renderer() -> Renderer {
    Renderer::with_backend(
        SurfaceTarget::Offscreen,
        (3200, 1920),
        2.0,
        support::test_font(),
        Box::new(Sink),
    )
    .unwrap()
}

/// Renders `frames` frames that `step` prepares, after as many to warm up (caches, scratch
/// capacity); the allocations of the measured ones' `render`.
fn steady(frame: &mut Frame, frames: u32, step: impl Fn(&mut Frame, u32)) -> u64 {
    let mut renderer = renderer();
    // The first frame fills the row caches: the counter sees that.
    assert!(
        allocations(|| renderer.render(frame).unwrap()) > 0,
        "allocations are counted"
    );
    for i in 0..frames {
        step(frame, i);
        renderer.render(frame).unwrap();
    }
    (frames..2 * frames)
        .map(|i| {
            step(frame, i);
            allocations(|| renderer.render(frame).unwrap())
        })
        .sum()
}

#[test]
fn scrolling_allocates_nothing() {
    let mut frame = support::busy_scene(COLS, ROWS);
    let n = steady(&mut frame, 120, |frame, _| {
        frame.rows.rotate_left(1);
        frame.full_redraw = true;
    });
    assert_eq!(n, 0, "allocations in 120 scrolling frames");
}

#[test]
fn new_content_allocates_nothing() {
    let screens: Vec<_> = (1..=4u16)
        .map(|seed| support::busy_rows(COLS, ROWS, seed))
        .collect();
    let mut frame = support::busy_scene(COLS, ROWS);
    let n = steady(&mut frame, 40, |frame, i| {
        frame.rows.clone_from(&screens[i as usize % screens.len()]);
        frame.full_redraw = true;
    });
    assert_eq!(n, 0, "allocations in 40 frames of new rows");
}

#[test]
fn typing_with_overlays_timestamps_and_a_badge_allocates_nothing() {
    let mut frame = support::busy_scene(COLS, ROWS);
    frame.badge = Some(Badge {
        text: "build\nm5".into(),
        color: Rgb::WHITE,
        alpha: 0.5,
        position: BadgePosition::TopRight,
    });
    frame.timestamps = Some(Timestamps {
        color: Rgb::new(0x80, 0x80, 0x80),
        repeat_mark: true,
        rows: (0..ROWS)
            .map(|row| RowTimestamp {
                row,
                text: match row / 3 % 3 {
                    0 => format!("14:03:{:02}", row / 3),
                    1 => format!("Mon 14:{:02}", row / 3),
                    _ => format!("2026-10-{:02}", row / 3),
                }
                .into(),
            })
            .collect(),
    });
    frame.overlays = vec![
        Overlay {
            kind: OverlayKind::SearchMatch,
            rect: CellRect {
                col: 3,
                row: 4,
                cols: 6,
                rows: 1,
            },
            color: Rgb::new(0xf0, 0xc6, 0x74),
        },
        Overlay {
            kind: OverlayKind::CursorGuide,
            rect: CellRect {
                col: 0,
                row: ROWS - 1,
                cols: COLS,
                rows: 1,
            },
            color: Rgb::WHITE,
        },
        Overlay {
            kind: OverlayKind::PromptMark {
                success: Some(true),
            },
            rect: CellRect {
                col: 0,
                row: 7,
                cols: 1,
                rows: 1,
            },
            color: Rgb::WHITE,
        },
    ];
    // A row at a time changes between two versions (shaping text never seen allocates its
    // cache entry, which is not the steady state).
    let rows = frame.rows.clone();
    let n = steady(&mut frame, 60, |frame, i| {
        frame.full_redraw = false;
        frame.rows.iter_mut().for_each(|row| row.dirty = false);
        let r = (i as usize * 7) % usize::from(ROWS);
        let row = &mut frame.rows[r];
        row.cells.clone_from(&rows[r].cells);
        row.cells.rotate_left(i as usize % 2);
        row.dirty = true;
        if let Some(cursor) = &mut frame.cursor {
            cursor.col = (i % 5) as u16;
        }
    });
    assert_eq!(n, 0, "allocations in 60 frames of typing");
}
