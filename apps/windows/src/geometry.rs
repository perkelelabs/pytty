//! Plain geometry in physical pixels (top-left origin), shared by chrome layout, pane layout
//! and hit testing. Platform independent so it is unit-tested on every host.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[cfg(test)]
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// Half-open containment: the right and bottom edges belong to the next rect.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    /// The part shared with `other`, if any.
    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let (x1, y1) = (
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// The same rect seen from `origin` (a child visual's coordinates).
    pub fn relative_to(&self, origin: &Rect) -> Rect {
        Rect::new(self.x - origin.x, self.y - origin.y, self.w, self.h)
    }

    /// Snap edges to whole pixels so adjacent rects never overlap or leave hairline gaps.
    pub fn snapped(&self) -> Self {
        let (x0, y0) = (self.x.round(), self.y.round());
        let (x1, y1) = (self.right().round(), self.bottom().round());
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }
}

impl From<pytty_core::Rect> for Rect {
    fn from(r: pytty_core::Rect) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}

impl Rect {
    pub fn to_core(self) -> pytty_core::Rect {
        pytty_core::Rect::new(self.x, self.y, self.w, self.h)
    }
}

/// DIP to physical pixel conversion for a window at `dpi` (96 = 100%).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(pub f32);

impl Scale {
    pub fn from_dpi(dpi: u32) -> Self {
        Self(dpi as f32 / 96.0)
    }

    pub fn px(self, dip: f32) -> f32 {
        (dip * self.0).round()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersections() {
        let a = Rect::new(0.0, 0.0, 100.0, 50.0);
        let b = Rect::new(60.0, 40.0, 100.0, 50.0);
        let shared = a.intersection(&b).unwrap();
        assert_eq!(shared, Rect::new(60.0, 40.0, 40.0, 10.0));
        assert_eq!(shared.relative_to(&b), Rect::new(0.0, 0.0, 40.0, 10.0));
        // Touching edges share nothing.
        assert_eq!(a.intersection(&Rect::new(100.0, 0.0, 10.0, 10.0)), None);
        assert_eq!(a.intersection(&Rect::new(0.0, 60.0, 10.0, 10.0)), None);
    }
}
