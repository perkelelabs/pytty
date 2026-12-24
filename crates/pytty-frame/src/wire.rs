//! Frames as bytes, for a renderer in another process (the web page of `apps/web`). A message has
//! what changed since the frame that the receiver has: a row that did not change is not in it, and
//! a row that moved is only a number. Both ends are always from the same build, so the format has
//! no version.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use compact_str::CompactString;

use crate::{
    Attrs, BackgroundImage, Badge, BadgePosition, Cell, CellRect, CellWidth, Cursor, CursorShape,
    Frame, ImageData, ImageFit, ImagePlacement, Overlay, OverlayKind, Preedit, Rgb, Row,
    RowTimestamp, Style, Timestamps, Underline,
};

/// What one receiver has of one pane.
#[derive(Default)]
pub struct Sent {
    cols: u16,
    rows: Vec<u64>,
    images: HashSet<u64>,
}

/// The images that a pane has now, for a receiver that comes later. Feed it each filled frame.
#[derive(Default)]
pub struct Images(HashMap<u64, ImageData>);

impl Images {
    pub fn update(&mut self, frame: &Frame) {
        for image in &frame.new_images {
            self.0.insert(image.id, image.clone());
        }
        for id in &frame.dropped_images {
            self.0.remove(id);
        }
    }
}

struct Writer<'a>(&'a mut Vec<u8>);

impl Writer<'_> {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend(v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend(v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend(v.to_le_bytes());
    }
    fn len(&mut self, v: usize) {
        self.u32(v as u32);
    }
    fn text(&mut self, v: &str) {
        self.len(v.len());
        self.0.extend(v.as_bytes());
    }
    fn rgb(&mut self, v: Rgb) {
        self.0.extend([v.r, v.g, v.b]);
    }
    fn style(&mut self, v: &Style) {
        self.rgb(v.fg);
        self.rgb(v.bg);
        self.u16(v.attrs.bits());
        self.u8(v.underline as u8 | u8::from(v.underline_color.is_some()) << 7);
        if let Some(color) = v.underline_color {
            self.rgb(color);
        }
    }
    /// The cells in runs of one style. A cell of one ASCII character is one byte.
    fn row(&mut self, row: &Row) {
        self.u8(u8::from(row.wrapped));
        self.u16(row.cells.len() as u16);
        for run in row.cells.chunk_by(|a, b| a.style == b.style) {
            self.u16(run.len() as u16);
            self.style(&run[0].style);
            for cell in run {
                match cell.text.as_bytes() {
                    [c] if *c < 0x80 && cell.width == CellWidth::Narrow => self.u8(*c),
                    text => {
                        self.u8(0x80 | (cell.width as u8) << 5 | (text.len().min(31) as u8));
                        if text.len() >= 31 {
                            self.u16(text.len() as u16);
                        }
                        self.0.extend(text);
                    }
                }
            }
        }
    }
}

/// Appends to `out` what a receiver that has `sent` needs to have `frame`.
pub fn encode(frame: &Frame, images: &Images, sent: &mut Sent, out: &mut Vec<u8>) {
    let mut w = Writer(out);
    let resized = sent.cols != frame.cols || sent.rows.len() != frame.rows.len();
    w.u16(frame.cols);
    w.u16(frame.rows.len() as u16);
    w.rgb(frame.background);
    w.f32(frame.background_opacity);
    w.f32(frame.flash);
    w.u8(u8::from(frame.broadcast));
    w.u8(u8::from(frame.cursor.is_some()));
    if let Some(c) = frame.cursor {
        w.u16(c.col);
        w.u16(c.row);
        w.u8(c.shape as u8);
        w.rgb(c.color);
        w.rgb(c.text_color);
        w.u8(u8::from(c.wide));
    }
    w.len(frame.overlays.len());
    for o in &frame.overlays {
        w.u8(match o.kind {
            OverlayKind::SearchMatch => 0,
            OverlayKind::ActiveSearchMatch => 1,
            OverlayKind::PromptMark { success: None } => 2,
            OverlayKind::PromptMark {
                success: Some(false),
            } => 3,
            OverlayKind::PromptMark {
                success: Some(true),
            } => 4,
            OverlayKind::TriggerHighlight => 5,
            OverlayKind::CursorGuide => 6,
        });
        for v in [o.rect.col, o.rect.row, o.rect.cols, o.rect.rows] {
            w.u16(v);
        }
        w.rgb(o.color);
    }
    w.len(frame.images.len());
    for i in &frame.images {
        w.u64(i.image_id);
        w.i32(i.col);
        w.i32(i.row);
        for v in i.offset.into_iter().chain(i.size) {
            w.u32(v);
        }
        w.u8(u8::from(i.source.is_some()));
        for v in i.source.into_iter().flatten() {
            w.u32(v);
        }
        w.i32(i.z);
    }
    w.u8(u8::from(frame.preedit.is_some()));
    if let Some(p) = &frame.preedit {
        w.text(&p.text);
        w.len(p.cursor_byte);
        w.u16(p.col);
        w.u16(p.row);
        w.rgb(p.fg);
        w.rgb(p.bg);
    }
    w.u8(u8::from(frame.badge.is_some()));
    if let Some(b) = &frame.badge {
        w.text(&b.text);
        w.rgb(b.color);
        w.f32(b.alpha);
        w.u8(b.position as u8);
    }
    w.u8(u8::from(frame.background_image.is_some()));
    if let Some(b) = &frame.background_image {
        w.u64(b.image_id);
        w.f32(b.opacity);
        w.u8(b.fit as u8);
    }
    w.u8(u8::from(frame.timestamps.is_some()));
    if let Some(t) = &frame.timestamps {
        w.rgb(t.color);
        w.u8(u8::from(t.repeat_mark));
        w.len(t.rows.len());
        for row in &t.rows {
            w.u16(row.row);
            w.text(&row.text);
        }
    }

    let gone: Vec<u64> = sent
        .images
        .iter()
        .copied()
        .filter(|id| !images.0.contains_key(id))
        .collect();
    w.len(gone.len());
    for id in gone {
        sent.images.remove(&id);
        w.u64(id);
    }
    let new: Vec<&ImageData> = images
        .0
        .values()
        .filter(|image| !sent.images.contains(&image.id))
        .collect();
    w.len(new.len());
    for image in new {
        sent.images.insert(image.id);
        w.u64(image.id);
        w.u32(image.width);
        w.u32(image.height);
        w.0.extend(image.rgba.iter());
    }

    // The rows last: 0xffff ends them.
    if resized {
        sent.rows.clear();
    }
    let before: HashMap<u64, u16> = sent
        .rows
        .iter()
        .enumerate()
        .map(|(i, &hash)| (hash, i as u16))
        .collect();
    let mut hashes = Vec::with_capacity(frame.rows.len());
    let mut bytes = Vec::new();
    for (i, row) in frame.rows.iter().enumerate() {
        // A row that is not dirty is the same as in the last filled frame, and this receiver can
        // have an older one: the hash decides.
        bytes.clear();
        Writer(&mut bytes).row(row);
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let hash = hasher.finish();
        hashes.push(hash);
        if sent.rows.get(i) == Some(&hash) {
            continue;
        }
        let mut w = Writer(out);
        w.u16(i as u16);
        match before.get(&hash) {
            Some(&from) => w.u16(from),
            None => {
                w.u16(u16::MAX);
                out.extend(&bytes);
            }
        }
    }
    Writer(out).u16(u16::MAX);
    sent.rows = hashes;
    sent.cols = frame.cols;
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.u8()? != 0)
    }
    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    fn f32(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes)
    }
    fn len(&mut self) -> Option<usize> {
        self.u32().map(|v| v as usize)
    }
    fn text(&mut self) -> Option<&'a str> {
        let len = self.len()?;
        std::str::from_utf8(self.take(len)?).ok()
    }
    fn rgb(&mut self) -> Option<Rgb> {
        self.array::<3>().map(|[r, g, b]| Rgb::new(r, g, b))
    }
    /// `read` as often as the count that comes first says.
    fn list<T>(&mut self, read: impl Fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.len()?).map(|_| read(self)).collect()
    }
    /// `read` when the flag that comes first is set.
    fn option<T>(&mut self, read: impl Fn(&mut Self) -> Option<T>) -> Option<Option<T>> {
        if self.flag()? {
            read(self).map(Some)
        } else {
            Some(None)
        }
    }
    fn style(&mut self) -> Option<Style> {
        let (fg, bg) = (self.rgb()?, self.rgb()?);
        let attrs = Attrs::from_bits_truncate(self.u16()?);
        let underline = self.u8()?;
        Some(Style {
            fg,
            bg,
            attrs,
            underline_color: if underline & 0x80 != 0 {
                Some(self.rgb()?)
            } else {
                None
            },
            underline: match underline & 0x7f {
                1 => Underline::Single,
                2 => Underline::Double,
                3 => Underline::Curly,
                4 => Underline::Dotted,
                5 => Underline::Dashed,
                _ => Underline::None,
            },
        })
    }
    fn cell(&mut self, style: Style) -> Option<Cell> {
        let first = self.u8()?;
        if first < 0x80 {
            return Some(Cell {
                text: CompactString::from_utf8([first]).ok()?,
                width: CellWidth::Narrow,
                style,
            });
        }
        let len = match first & 31 {
            31 => self.u16()? as usize,
            len => len as usize,
        };
        Some(Cell {
            text: CompactString::from_utf8(self.take(len)?).ok()?,
            width: match first >> 5 & 3 {
                1 => CellWidth::Wide,
                2 => CellWidth::Spacer,
                _ => CellWidth::Narrow,
            },
            style,
        })
    }
    fn row(&mut self) -> Option<Row> {
        let wrapped = self.flag()?;
        let count = self.u16()? as usize;
        let mut cells = Vec::with_capacity(count);
        while cells.len() < count {
            let run = self.u16()?;
            let style = self.style()?;
            if run == 0 {
                return None;
            }
            for _ in 0..run {
                cells.push(self.cell(style)?);
            }
        }
        Some(Row {
            cells,
            dirty: true,
            wrapped,
        })
    }
}

/// Brings `frame` up to date with a message of [`encode`], with the changed rows flagged dirty.
/// The flags and `dropped_images` stay until the receiver draws the frame and clears them: more
/// than one message can come before that. `None` when the message is broken.
pub fn decode(bytes: &[u8], frame: &mut Frame) -> Option<()> {
    let r = &mut Reader(bytes);
    let (cols, rows) = (r.u16()?, r.u16()? as usize);
    let resized = frame.cols != cols || frame.rows.len() != rows;
    let background = r.rgb()?;
    let opacity = r.f32()?;
    frame.full_redraw |= resized
        || frame.background != background
        || frame.background_opacity.to_bits() != opacity.to_bits();
    frame.cols = cols;
    frame.background = background;
    frame.background_opacity = opacity;
    frame.flash = r.f32()?;
    frame.broadcast = r.flag()?;
    frame.cursor = r.option(|r| {
        Some(Cursor {
            col: r.u16()?,
            row: r.u16()?,
            shape: match r.u8()? {
                1 => CursorShape::HollowBlock,
                2 => CursorShape::Bar,
                3 => CursorShape::Underline,
                _ => CursorShape::Block,
            },
            color: r.rgb()?,
            text_color: r.rgb()?,
            wide: r.flag()?,
        })
    })?;
    frame.overlays = r.list(|r| {
        Some(Overlay {
            kind: match r.u8()? {
                0 => OverlayKind::SearchMatch,
                1 => OverlayKind::ActiveSearchMatch,
                2 => OverlayKind::PromptMark { success: None },
                3 => OverlayKind::PromptMark {
                    success: Some(false),
                },
                4 => OverlayKind::PromptMark {
                    success: Some(true),
                },
                5 => OverlayKind::TriggerHighlight,
                _ => OverlayKind::CursorGuide,
            },
            rect: CellRect {
                col: r.u16()?,
                row: r.u16()?,
                cols: r.u16()?,
                rows: r.u16()?,
            },
            color: r.rgb()?,
        })
    })?;
    frame.images = r.list(|r| {
        Some(ImagePlacement {
            image_id: r.u64()?,
            col: r.i32()?,
            row: r.i32()?,
            offset: [r.u32()?, r.u32()?],
            size: [r.u32()?, r.u32()?],
            source: r.option(|r| Some([r.u32()?, r.u32()?, r.u32()?, r.u32()?]))?,
            z: r.i32()?,
        })
    })?;
    frame.preedit = r.option(|r| {
        Some(Preedit {
            text: r.text()?.to_owned(),
            cursor_byte: r.len()?,
            col: r.u16()?,
            row: r.u16()?,
            fg: r.rgb()?,
            bg: r.rgb()?,
        })
    })?;
    frame.badge = r.option(|r| {
        Some(Badge {
            text: r.text()?.to_owned(),
            color: r.rgb()?,
            alpha: r.f32()?,
            position: match r.u8()? {
                0 => BadgePosition::TopLeft,
                2 => BadgePosition::BottomLeft,
                3 => BadgePosition::BottomRight,
                _ => BadgePosition::TopRight,
            },
        })
    })?;
    frame.background_image = r.option(|r| {
        Some(BackgroundImage {
            image_id: r.u64()?,
            opacity: r.f32()?,
            fit: match r.u8()? {
                0 => ImageFit::Contain,
                2 => ImageFit::Stretch,
                3 => ImageFit::Tile,
                _ => ImageFit::Cover,
            },
        })
    })?;
    frame.timestamps = r.option(|r| {
        Some(Timestamps {
            color: r.rgb()?,
            repeat_mark: r.flag()?,
            rows: r.list(|r| {
                Some(RowTimestamp {
                    row: r.u16()?,
                    text: r.text()?.into(),
                })
            })?,
        })
    })?;
    frame.dropped_images.extend(r.list(Reader::u64)?);
    frame.new_images = r.list(|r| {
        let (id, width, height) = (r.u64()?, r.u32()?, r.u32()?);
        let len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        Some(ImageData {
            id,
            width,
            height,
            rgba: Arc::from(r.take(len)?),
        })
    })?;
    if resized {
        frame.rows = vec![Row::default(); rows];
    }
    let mut changed = Vec::new();
    loop {
        let row = r.u16()? as usize;
        if row == usize::from(u16::MAX) {
            break;
        }
        let new = match r.u16()? {
            u16::MAX => r.row()?,
            from => frame.rows.get(from as usize)?.clone(),
        };
        changed.push((row, new));
    }
    for (i, mut row) in changed {
        row.dirty = true;
        *frame.rows.get_mut(i)? = row;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str, fg: Rgb) -> Row {
        let style = Style {
            fg,
            underline: Underline::Curly,
            underline_color: Some(Rgb::new(9, 8, 7)),
            ..Style::default()
        };
        let cells = text
            .chars()
            .map(|c| Cell {
                text: CompactString::from_iter([c]),
                width: if c == '漢' {
                    CellWidth::Wide
                } else {
                    CellWidth::Narrow
                },
                style: if c == 'x' { Style::default() } else { style },
            })
            .collect();
        Row {
            cells,
            dirty: true,
            wrapped: text.len() > 3,
        }
    }

    fn rows(texts: &[&str]) -> Vec<Row> {
        texts.iter().map(|t| row(t, Rgb::WHITE)).collect()
    }

    fn cells(frame: &Frame) -> Vec<Vec<Cell>> {
        frame.rows.iter().map(|r| r.cells.clone()).collect()
    }

    #[test]
    fn a_receiver_gets_the_same_frame() {
        let family = "👨‍👩‍👧‍👦👨‍👩‍👧‍👦";
        let mut frame = Frame {
            cols: 4,
            rows: rows(&["ab漢", "xx", "", "é"]),
            cursor: Some(Cursor {
                col: 1,
                row: 2,
                shape: CursorShape::Bar,
                color: Rgb::WHITE,
                text_color: Rgb::BLACK,
                wide: true,
            }),
            preedit: Some(Preedit {
                text: "ka".into(),
                cursor_byte: 2,
                ..Preedit::default()
            }),
            new_images: vec![ImageData {
                id: 7,
                width: 1,
                height: 2,
                rgba: Arc::from([1, 2, 3, 4, 5, 6, 7, 8]),
            }],
            background_opacity: 0.5,
            ..Frame::default()
        };
        frame.rows[1].cells[0].text = family.into();
        let (mut images, mut sent, mut got) =
            (Images::default(), Sent::default(), Frame::default());
        images.update(&frame);
        let mut out = Vec::new();
        encode(&frame, &images, &mut sent, &mut out);
        decode(&out, &mut got).unwrap();
        assert_eq!(cells(&got), cells(&frame));
        assert!(got.rows[0].wrapped && !got.rows[1].wrapped && got.full_redraw);
        assert_eq!((got.cursor, &got.preedit), (frame.cursor, &frame.preedit));
        assert_eq!(got.new_images[0].rgba, frame.new_images[0].rgba);
        // Another message before the receiver draws: nothing is drawn yet.
        frame.rows[2] = row("z", Rgb::WHITE);
        let mut next = Vec::new();
        encode(&frame, &images, &mut sent, &mut next);
        decode(&next, &mut got).unwrap();
        assert!(got.full_redraw && got.rows.iter().all(|r| r.dirty));
        for len in 0..out.len() {
            assert!(
                decode(&out[..len], &mut Frame::default()).is_none(),
                "{len}"
            );
        }
    }

    #[test]
    fn only_new_rows_have_contents() {
        let line = "a long line with some text";
        let mut frame = Frame {
            cols: 30,
            rows: rows(&["first", line, "third"]),
            ..Frame::default()
        };
        let (images, mut sent, mut got) = (Images::default(), Sent::default(), Frame::default());
        let mut out = Vec::new();
        encode(&frame, &images, &mut sent, &mut out);
        decode(&out, &mut got).unwrap();
        got.full_redraw = false;
        got.rows.iter_mut().for_each(|r| r.dirty = false);

        // The same frame again, then one line of output that scrolls.
        out.clear();
        encode(&frame, &images, &mut sent, &mut out);
        decode(&out, &mut got).unwrap();
        assert!(got.rows.iter().all(|r| !r.dirty) && !got.full_redraw);
        frame.rows = rows(&[line, "third", "new"]);
        let nothing = out.len();
        out.clear();
        encode(&frame, &images, &mut sent, &mut out);
        assert!(out.len() < nothing + 60, "{} bytes", out.len());
        decode(&out, &mut got).unwrap();
        assert_eq!(cells(&got), cells(&frame));
    }

    #[test]
    fn a_dropped_image_goes_and_a_late_receiver_gets_the_others() {
        let image = |id| ImageData {
            id,
            width: 1,
            height: 1,
            rgba: Arc::from([0; 4]),
        };
        let mut frame = Frame {
            new_images: vec![image(1), image(2)],
            ..Frame::default()
        };
        let mut images = Images::default();
        images.update(&frame);
        let mut early = Sent::default();
        encode(&frame, &images, &mut early, &mut Vec::new());
        frame.new_images.clear();
        frame.dropped_images = vec![1];
        images.update(&frame);
        for (mut sent, dropped) in [(early, vec![1]), (Sent::default(), vec![])] {
            let new = if dropped.is_empty() { vec![2] } else { vec![] };
            let (mut out, mut got) = (Vec::new(), Frame::default());
            encode(&frame, &images, &mut sent, &mut out);
            decode(&out, &mut got).unwrap();
            assert_eq!(got.dropped_images, dropped);
            assert_eq!(got.new_images.iter().map(|i| i.id).collect::<Vec<_>>(), new);
        }
    }
}
