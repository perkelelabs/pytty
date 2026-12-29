//! Which dmabufs a pane keeps, renders into and lends to GTK. Only bookkeeping: the buffers
//! themselves are a type parameter, so the rules can be tested without a GPU.
//!
//! A pane that renders now and then needs two buffers: the frame GTK shows and the next one.
//! A slow compositor can hold a frame or two more for a moment, so a burst grows the pool,
//! up to [`MAX_BUFFERS`]. The pool shrinks again in three ways: a free buffer not rendered into
//! for [`IDLE_FRAMES`] frames goes, [`Pool::trim`] (for a pane that stopped rendering)
//! keeps only one free buffer, [`Pool::drop_spare`] (for a pane idle for long) keeps
//! none, and [`Pool::release_all`] drops the current frame too when unheld.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// GTK shows one frame while the next is rendered; a slow compositor can hold one or two
/// more for a moment.
const MAX_BUFFERS: usize = 4;

/// A free buffer not rendered into for this many frames goes. That is two seconds of steady
/// 60 Hz output (one at 120 Hz), or 12 s of a 10 Hz spinner. A buffer that a slow compositor
/// needs more often stays, so the pool does not grow and shrink at each burst. The value is
/// not critical: a full-screen buffer took 0.0 to 0.1 ms to create on Linux (measured
/// 2026-11-23), and `trim` frees the extra buffers 1 s after the last render anyway.
const IDLE_FRAMES: u64 = 120;

pub(super) struct Slot<B> {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub buffer: B,
    /// Handed out by [`Pool::current`] and not released yet.
    held: bool,
    /// The frame (count of acquires) last rendered into it.
    last_used: u64,
}

pub(super) struct Pool<B> {
    /// Unique in the process: tells the panes apart in the log.
    id: u64,
    slots: Vec<Slot<B>>,
    width: u32,
    height: u32,
    next_id: u64,
    /// Frames acquired so far.
    frames: u64,
    /// Being rendered into.
    pending: Option<u64>,
    /// Last finished frame.
    current: Option<u64>,
}

impl<B> Pool<B> {
    /// A pool for `width` x `height` frames that starts with `first`.
    pub fn new(width: u32, height: u32, first: B) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let mut pool = Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            slots: Vec::new(),
            width,
            height,
            next_id: 1,
            frames: 0,
            pending: None,
            current: None,
        };
        pool.push(first);
        pool
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        // Buffers GTK still shows go when it releases them.
        self.retain_free(|_| true);
    }

    /// The buffer to render the next frame into; `create` makes one at the given size when
    /// none is free. The first free buffer is used, so the last ones in the pool are only
    /// rendered into under pressure, and expire when the pressure ends.
    pub fn acquire<E>(
        &mut self,
        create: impl FnOnce(u32, u32) -> Result<B, E>,
    ) -> Result<&Slot<B>, E> {
        self.frames += 1;
        let index = match self.slots.iter().position(|s| self.is_free(s)) {
            Some(index) => index,
            None => {
                if self.slots.len() >= MAX_BUFFERS {
                    // GTK holds everything: replace a buffer rather than stall.
                    log::warn!(
                        "{}: all dmabufs in use, overwriting one GTK may still show",
                        self.name()
                    );
                    let oldest = self
                        .slots
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| Some(s.id) != self.current)
                        .min_by_key(|(_, s)| s.last_used);
                    self.slots.remove(oldest.map_or(0, |(i, _)| i));
                }
                let started = Instant::now();
                self.push(create(self.width, self.height)?);
                log::debug!(
                    "{} grows to {} buffers, created in {:.1} ms",
                    self.name(),
                    self.slots.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
                self.slots.len() - 1
            }
        };
        let slot = &mut self.slots[index];
        slot.last_used = self.frames;
        let id = slot.id;
        self.pending = Some(id);
        let frames = self.frames;
        self.retain_free(|s| frames - s.last_used < IDLE_FRAMES);
        log::trace!(
            "{} frame {frames}: renders into {id}, held {:?}, {} buffers",
            self.name(),
            self.held(),
            self.slots.len()
        );
        Ok(self.slots.iter().find(|s| s.id == id).expect("just used"))
    }

    /// The frame from [`acquire`](Self::acquire) is rendered: it becomes the current one.
    pub fn finish(&mut self) {
        if let Some(id) = self.pending.take() {
            self.current = Some(id);
        }
        // The previous frame can be of an old size.
        self.retain_free(|_| true);
    }

    /// The last finished frame, now held by the caller until [`release`](Self::release).
    pub fn current(&mut self) -> Option<&Slot<B>> {
        let id = self.current?;
        let slot = self.slots.iter_mut().find(|s| s.id == id)?;
        slot.held = true;
        Some(slot)
    }

    pub fn release(&mut self, id: u64) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.held = false;
        }
        log::trace!("{} frame {}: GTK released {id}", self.name(), self.frames);
        self.retain_free(|_| true);
    }

    /// Lets go of every free buffer but the one rendered into last: a pane that stopped
    /// rendering keeps the frame GTK shows and a spare, so its next frame creates nothing.
    pub fn trim(&mut self) {
        let spare = self
            .slots
            .iter()
            .filter(|s| self.is_free(s))
            .max_by_key(|s| s.last_used)
            .map(|s| s.id);
        self.drop_free("trim", |s| Some(s.id) == spare);
    }

    /// Lets go of every free buffer: a pane idle for long keeps only the frame GTK shows
    /// (and the current frame), and its next frame creates a buffer.
    pub fn drop_spare(&mut self) {
        self.drop_free("drop spare", |_| false);
    }

    /// Lets go of every buffer GTK does not hold, including the current frame.
    pub fn release_all(&mut self) {
        self.current = None;
        self.drop_free("release all", |_| false);
    }

    /// Bytes of the buffers that exist, each at its own size.
    pub fn bytes(&self) -> u64 {
        self.slots
            .iter()
            .map(|s| u64::from(s.width) * u64::from(s.height) * 4)
            .sum()
    }

    /// Not held by GTK, not the current frame, and of the size rendered now.
    fn is_free(&self, slot: &Slot<B>) -> bool {
        !slot.held
            && Some(slot.id) != self.current
            && (slot.width, slot.height) == (self.width, self.height)
    }

    /// How the log names the pool, as in `dmabuf pool #3 1200x800`.
    fn name(&self) -> String {
        format!("dmabuf pool #{} {}x{}", self.id, self.width, self.height)
    }

    /// Ids of the buffers GTK holds.
    fn held(&self) -> Vec<u64> {
        self.slots.iter().filter(|s| s.held).map(|s| s.id).collect()
    }

    /// `current 4 held`, `current 4 not held` or `no current`.
    fn describe_current(&self) -> String {
        match self.slots.iter().find(|s| Some(s.id) == self.current) {
            Some(slot) if slot.held => format!("current {} held", slot.id),
            Some(slot) => format!("current {} not held", slot.id),
            None => "no current".to_string(),
        }
    }

    /// [`retain_free`](Self::retain_free), logged as `step`. It logs also when it drops
    /// nothing: the line shows that the step ran and what GTK holds.
    fn drop_free(&mut self, step: &str, keep: impl Fn(&Slot<B>) -> bool) {
        let count = self.slots.len();
        let free = self.slots.iter().filter(|s| self.is_free(s)).count();
        self.retain_free(keep);
        log::debug!(
            "{} {step}: {count} buffers, {} held {:?}, {}, {free} free, {} remain",
            self.name(),
            self.held().len(),
            self.held(),
            self.describe_current(),
            self.slots.len()
        );
    }

    /// Drops the buffers nobody uses that are of an old size or that `keep` rejects. The
    /// buffer being rendered into is the one used last, so `keep` decides on it too.
    fn retain_free(&mut self, keep: impl Fn(&Slot<B>) -> bool) {
        let (current, size) = (self.current, (self.width, self.height));
        let count = self.slots.len();
        self.slots.retain(|s| {
            s.held || Some(s.id) == current || ((s.width, s.height) == size && keep(s))
        });
        if self.slots.len() < count {
            log::debug!("{} shrinks to {} buffers", self.name(), self.slots.len());
        }
    }

    fn push(&mut self, buffer: B) {
        self.slots.push(Slot {
            id: self.next_id,
            width: self.width,
            height: self.height,
            buffer,
            held: false,
            last_used: self.frames,
        });
        self.next_id += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    const W: u32 = 100;
    const H: u32 = 50;

    /// A pane rendering into a pool, with GTK holding the frames it was handed.
    struct Pane {
        pool: Pool<()>,
        /// Frames GTK holds, oldest first.
        shown: VecDeque<u64>,
        created: usize,
    }

    impl Pane {
        fn new() -> Self {
            Self {
                pool: Pool::new(W, H, ()),
                shown: VecDeque::new(),
                created: 1,
            }
        }

        /// Renders a frame and hands it to GTK, which then holds at most `held` frames: it
        /// releases the oldest ones first.
        fn frame(&mut self, held: usize) {
            let created = &mut self.created;
            self.pool
                .acquire(|_, _| {
                    *created += 1;
                    Ok::<_, ()>(())
                })
                .unwrap();
            self.pool.finish();
            let id = self.pool.current().unwrap().id;
            self.shown.push_back(id);
            while self.shown.len() > held {
                let old = self.shown.pop_front().unwrap();
                self.pool.release(old);
            }
        }

        /// Renders `n` frames at a steady pace: GTK shows one and releases the one before.
        fn steady(&mut self, n: u64) {
            for _ in 0..n {
                self.frame(1);
            }
        }

        fn len(&self) -> usize {
            self.pool.slots.len()
        }

        fn ids(&self) -> Vec<u64> {
            self.pool.slots.iter().map(|s| s.id).collect()
        }
    }

    #[test]
    fn grows_under_pressure_up_to_the_maximum() {
        let mut pane = Pane::new();
        for expected in [1, 2, 3, 4, 4, 4] {
            pane.frame(usize::MAX);
            assert_eq!(pane.len(), expected);
        }
    }

    #[test]
    fn a_burst_grows_the_pool_at_once() {
        let mut pane = Pane::new();
        pane.steady(IDLE_FRAMES * 3);
        assert_eq!(pane.len(), 2);
        for _ in 0..3 {
            pane.frame(3);
        }
        assert_eq!(pane.len(), MAX_BUFFERS);
    }

    #[test]
    fn overwrites_the_oldest_held_buffer_but_never_the_current_one() {
        let mut pane = Pane::new();
        for _ in 0..MAX_BUFFERS {
            pane.frame(usize::MAX);
        }
        let current = pane.pool.current.unwrap();
        let oldest = pane.ids()[0];
        pane.frame(usize::MAX);
        assert_eq!(pane.len(), MAX_BUFFERS);
        assert!(pane.ids().contains(&current));
        assert!(!pane.ids().contains(&oldest));
    }

    #[test]
    fn shrinks_to_two_after_the_quiet_period() {
        let mut pane = Pane::new();
        for _ in 0..MAX_BUFFERS {
            pane.frame(3);
        }
        assert_eq!(pane.len(), MAX_BUFFERS);
        pane.steady(IDLE_FRAMES + 2);
        assert_eq!(pane.len(), 2);
    }

    #[test]
    fn keeps_buffers_in_rotation_without_churn() {
        // GTK holds two frames at a time: three buffers rotate, none is ever made again.
        let mut pane = Pane::new();
        for _ in 0..IDLE_FRAMES * 10 {
            pane.frame(2);
        }
        assert_eq!(pane.len(), 3);
        assert_eq!(pane.created, 3);
    }

    #[test]
    fn keeps_a_buffer_needed_now_and_then() {
        // A slow compositor holds three frames once every so often: the fourth buffer stays.
        let mut pane = Pane::new();
        for _ in 0..10 {
            for _ in 0..MAX_BUFFERS {
                pane.frame(3);
            }
            pane.steady(IDLE_FRAMES / 2);
        }
        assert_eq!(pane.len(), MAX_BUFFERS);
        assert_eq!(pane.created, MAX_BUFFERS);
    }

    #[test]
    fn trim_keeps_the_held_and_current_buffers_and_one_spare() {
        let mut pane = Pane::new();
        for _ in 0..MAX_BUFFERS {
            pane.frame(3);
        }
        assert_eq!(pane.len(), MAX_BUFFERS);
        // GTK lets go of one more frame: it holds an old one and the current one.
        let old = pane.shown.pop_front().unwrap();
        pane.pool.release(old);
        let held: Vec<u64> = pane.shown.iter().copied().collect();
        pane.pool.trim();
        assert_eq!(pane.len(), 3);
        assert!(held.iter().all(|id| pane.ids().contains(id)));

        let old = pane.shown.pop_front().unwrap();
        pane.pool.release(old);
        pane.pool.trim();
        assert_eq!(pane.len(), 2);
        assert!(pane.ids().contains(&pane.pool.current.unwrap()));

        // The next keystroke renders into the spare.
        pane.frame(1);
        assert_eq!(pane.created, MAX_BUFFERS);
    }

    #[test]
    fn trim_keeps_a_current_frame_nobody_fetched() {
        let mut pane = Pane::new();
        for _ in 0..3 {
            pane.frame(usize::MAX);
        }
        for id in pane.shown.drain(..) {
            pane.pool.release(id);
        }
        pane.pool.acquire(|_, _| Ok::<_, ()>(())).unwrap();
        pane.pool.finish();
        let current = pane.pool.current.unwrap();
        pane.pool.trim();
        assert_eq!(pane.len(), 2);
        assert!(pane.ids().contains(&current));
    }

    #[test]
    fn a_long_pause_drops_the_spare_and_the_next_frame_creates_one() {
        let mut pane = Pane::new();
        pane.steady(10);
        pane.pool.trim();
        assert_eq!(pane.len(), 2, "the trim keeps the spare");
        let shown = pane.pool.current.unwrap();

        pane.pool.drop_spare();
        assert_eq!(pane.ids(), [shown]);

        let created = pane.created;
        pane.frame(1);
        assert_eq!(pane.created, created + 1);
        assert_ne!(pane.pool.current, Some(shown));
        assert_eq!(pane.shown, [pane.pool.current.unwrap()]);
        assert_eq!(pane.len(), 2);
    }

    #[test]
    fn drop_spare_keeps_the_held_and_current_buffers() {
        let mut pane = Pane::new();
        for _ in 0..MAX_BUFFERS {
            pane.frame(3);
        }
        // GTK holds an old frame and the current one; two buffers are free.
        let old = pane.shown.pop_front().unwrap();
        pane.pool.release(old);
        let held: Vec<u64> = pane.shown.iter().copied().collect();

        pane.pool.drop_spare();
        assert_eq!(pane.ids(), held);
        assert_eq!(pane.pool.current, held.last().copied());
    }

    #[test]
    fn drop_spare_keeps_a_current_frame_nobody_fetched() {
        let mut pane = Pane::new();
        for _ in 0..3 {
            pane.frame(usize::MAX);
        }
        for id in pane.shown.drain(..) {
            pane.pool.release(id);
        }
        pane.pool.acquire(|_, _| Ok::<_, ()>(())).unwrap();
        pane.pool.finish();
        let current = pane.pool.current.unwrap();

        pane.pool.drop_spare();
        assert_eq!(pane.ids(), [current]);
    }

    #[test]
    fn release_all_drops_an_unheld_current_buffer() {
        let mut pane = Pane::new();
        pane.frame(1);
        for id in pane.shown.drain(..) {
            pane.pool.release(id);
        }
        assert_eq!(pane.len(), 1);

        pane.pool.release_all();
        assert_eq!(pane.len(), 0);
        assert_eq!(pane.pool.current, None);
        assert!(pane.pool.current().is_none());
    }

    #[test]
    fn release_all_keeps_held_buffers_until_released() {
        let mut pane = Pane::new();
        for _ in 0..3 {
            pane.frame(2);
        }
        assert_eq!(pane.len(), 3);
        let held: Vec<u64> = pane.shown.iter().copied().collect();

        pane.pool.release_all();
        assert_eq!(pane.ids(), held);
        assert_eq!(pane.pool.current, None);

        for id in pane.shown.drain(..) {
            pane.pool.release(id);
        }
        pane.pool.release_all();
        assert_eq!(pane.len(), 0);
    }

    #[test]
    fn renders_cleanly_after_release_all() {
        let mut pane = Pane::new();
        pane.frame(1);
        let old = pane.shown.pop_front().unwrap();
        pane.pool.release(old);
        pane.pool.release_all();
        assert_eq!(pane.len(), 0);

        let created = pane.created;
        pane.frame(1);
        assert_eq!(pane.created, created + 1);
        assert_eq!(pane.len(), 1);
        assert_eq!(pane.shown.len(), 1);
        assert_ne!(pane.shown[0], old);
        assert_eq!(pane.pool.current, Some(pane.shown[0]));
    }

    #[test]
    fn resize_drops_wrong_size_buffers_once_released() {
        let mut pane = Pane::new();
        for _ in 0..3 {
            pane.frame(2);
        }
        assert_eq!(pane.len(), 3);
        pane.pool.resize(W * 2, H);
        // GTK still shows two old frames.
        assert_eq!(pane.len(), 2);
        pane.frame(2);
        assert_eq!(pane.len(), 2);
        pane.frame(2);
        assert!(pane.pool.slots.iter().all(|s| s.width == W * 2));
    }

    #[test]
    fn each_pool_has_its_own_id_for_the_log() {
        let (a, b) = (Pool::new(W, H, ()), Pool::new(W, H, ()));
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn counts_the_bytes_of_the_buffers_that_exist() {
        let mut pane = Pane::new();
        let frame = u64::from(W * H * 4);
        pane.frame(2);
        pane.frame(2);
        assert_eq!(pane.pool.bytes(), 2 * frame);
        pane.pool.resize(W * 2, H);
        pane.frame(2);
        // An old frame GTK still holds and a new one twice its size.
        assert_eq!(pane.pool.bytes(), frame + 2 * frame);
        pane.steady(3);
        assert_eq!(pane.pool.bytes(), 2 * 2 * frame);
    }
}
