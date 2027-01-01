//! Pure parsing and pixel conversion for sidebar icons:
//! - Minimal SVG `<path d="...">` parser for the built-in 24x24 `AgentIcon` vectors.
//! - Unpremultiplied RGBA to premultiplied BGRA conversion for `ProjectIcon::Pixels`
//!   (Direct2D `DXGI_FORMAT_B8G8R8A8_UNORM` + `D2D1_ALPHA_MODE_PREMULTIPLIED`).
//!
//! Platform independent so all 9 agent icons and pixel conversions are unit-tested on any host.

/// A drawing command in the 24x24 viewBox coordinate space of an `AgentIcon` SVG.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    CubicTo {
        c1: (f32, f32),
        c2: (f32, f32),
        to: (f32, f32),
    },
    QuadTo {
        c: (f32, f32),
        to: (f32, f32),
    },
    ArcTo {
        rx: f32,
        ry: f32,
        x_rotation: f32,
        large_arc: bool,
        sweep: bool,
        to: (f32, f32),
    },
    Close,
}

/// Extract and parse every `<path ... d="...">` element in `svg`.
pub fn parse_agent_svg(svg: &str) -> Vec<Vec<PathCmd>> {
    let mut paths = Vec::new();
    let mut rest = svg;
    while let Some(tag_start) = rest.find("<path") {
        let after_tag = &rest[tag_start + 5..];
        let Some(tag_end) = after_tag.find('>') else {
            break;
        };
        let attrs = &after_tag[..tag_end];
        if let Some(d_start) = attrs.find("d=\"") {
            let after_d = &attrs[d_start + 3..];
            if let Some(d_end) = after_d.find('"') {
                let cmds = parse_path_data(&after_d[..d_end]);
                if !cmds.is_empty() {
                    paths.push(cmds);
                }
            }
        }
        rest = &after_tag[tag_end + 1..];
    }
    paths
}

/// Convert unpremultiplied RGBA8 pixels into premultiplied BGRA8 for Direct2D bitmaps.
pub fn rgba_to_premultiplied_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for &px in rgba.as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        let r = ((u16::from(px[0]) * a + 127) / 255) as u8;
        let g = ((u16::from(px[1]) * a + 127) / 255) as u8;
        let b = ((u16::from(px[2]) * a + 127) / 255) as u8;
        bgra.extend_from_slice(&[b, g, r, px[3]]);
    }
    bgra
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_sep();
        self.bytes.get(self.pos).copied()
    }

    fn next_command(&mut self) -> Option<u8> {
        let b = self.peek()?;
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            Some(b)
        } else {
            None
        }
    }

    fn has_number(&mut self) -> bool {
        matches!(self.peek(), Some(b'0'..=b'9' | b'+' | b'-' | b'.'))
    }

    fn next_flag(&mut self) -> Option<bool> {
        let b = self.peek()?;
        match b {
            b'0' => {
                self.pos += 1;
                Some(false)
            }
            b'1' => {
                self.pos += 1;
                Some(true)
            }
            _ => None,
        }
    }

    fn next_f32(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.pos;
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut saw_digit = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            saw_digit = true;
            self.pos += 1;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                saw_digit = true;
                self.pos += 1;
            }
        }
        if !saw_digit {
            self.pos = start;
            return None;
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            let exp_start = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_start;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse::<f32>()
            .ok()
    }
}

pub fn parse_path_data(d: &str) -> Vec<PathCmd> {
    let mut sc = Scanner::new(d);
    let mut out = Vec::new();
    let mut cur = (0.0_f32, 0.0_f32);
    let mut start = (0.0_f32, 0.0_f32);
    let mut last_cubic_ctrl: Option<(f32, f32)> = None;
    let mut last_quad_ctrl: Option<(f32, f32)> = None;
    let mut cmd: u8 = 0;

    while sc.peek().is_some() {
        if let Some(next) = sc.next_command() {
            cmd = next;
        } else if cmd == 0 || !sc.has_number() {
            break;
        }

        let rel = cmd.is_ascii_lowercase();
        let abs_pt = |x: f32, y: f32, cur: (f32, f32)| -> (f32, f32) {
            if rel { (cur.0 + x, cur.1 + y) } else { (x, y) }
        };

        match cmd {
            b'M' | b'm' => {
                let (Some(x), Some(y)) = (sc.next_f32(), sc.next_f32()) else {
                    break;
                };
                cur = abs_pt(x, y, cur);
                start = cur;
                out.push(PathCmd::MoveTo(cur.0, cur.1));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                // Subsequent coordinate pairs after M/m are implicit L/l.
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let (Some(x), Some(y)) = (sc.next_f32(), sc.next_f32()) else {
                    break;
                };
                cur = abs_pt(x, y, cur);
                out.push(PathCmd::LineTo(cur.0, cur.1));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'H' | b'h' => {
                let Some(x) = sc.next_f32() else { break };
                cur.0 = if rel { cur.0 + x } else { x };
                out.push(PathCmd::LineTo(cur.0, cur.1));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'V' | b'v' => {
                let Some(y) = sc.next_f32() else { break };
                cur.1 = if rel { cur.1 + y } else { y };
                out.push(PathCmd::LineTo(cur.0, cur.1));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_f32(),
                ) else {
                    break;
                };
                let c1 = abs_pt(x1, y1, cur);
                let c2 = abs_pt(x2, y2, cur);
                let to = abs_pt(x, y, cur);
                cur = to;
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
                out.push(PathCmd::CubicTo { c1, c2, to });
            }
            b'S' | b's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) =
                    (sc.next_f32(), sc.next_f32(), sc.next_f32(), sc.next_f32())
                else {
                    break;
                };
                let c1 = match last_cubic_ctrl {
                    Some((px, py)) => (2.0 * cur.0 - px, 2.0 * cur.1 - py),
                    None => cur,
                };
                let c2 = abs_pt(x2, y2, cur);
                let to = abs_pt(x, y, cur);
                cur = to;
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
                out.push(PathCmd::CubicTo { c1, c2, to });
            }
            b'Q' | b'q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) =
                    (sc.next_f32(), sc.next_f32(), sc.next_f32(), sc.next_f32())
                else {
                    break;
                };
                let c = abs_pt(x1, y1, cur);
                let to = abs_pt(x, y, cur);
                cur = to;
                last_quad_ctrl = Some(c);
                last_cubic_ctrl = None;
                out.push(PathCmd::QuadTo { c, to });
            }
            b'T' | b't' => {
                let (Some(x), Some(y)) = (sc.next_f32(), sc.next_f32()) else {
                    break;
                };
                let c = match last_quad_ctrl {
                    Some((px, py)) => (2.0 * cur.0 - px, 2.0 * cur.1 - py),
                    None => cur,
                };
                let to = abs_pt(x, y, cur);
                cur = to;
                last_quad_ctrl = Some(c);
                last_cubic_ctrl = None;
                out.push(PathCmd::QuadTo { c, to });
            }
            b'A' | b'a' => {
                let (
                    Some(rx),
                    Some(ry),
                    Some(x_rotation),
                    Some(large_arc),
                    Some(sweep),
                    Some(x),
                    Some(y),
                ) = (
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_f32(),
                    sc.next_flag(),
                    sc.next_flag(),
                    sc.next_f32(),
                    sc.next_f32(),
                )
                else {
                    break;
                };
                let to = abs_pt(x, y, cur);
                cur = to;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                out.push(PathCmd::ArcTo {
                    rx: rx.abs(),
                    ry: ry.abs(),
                    x_rotation,
                    large_arc,
                    sweep,
                    to,
                });
            }
            b'Z' | b'z' => {
                cur = start;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                out.push(PathCmd::Close);
                cmd = 0;
            }
            _ => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pytty_core::AgentIcon;

    #[test]
    fn parses_every_built_in_agent_icon_svg() {
        for icon in AgentIcon::ALL {
            let paths = parse_agent_svg(icon.svg());
            assert!(!paths.is_empty(), "{icon:?} parsed no paths");
            for cmds in &paths {
                assert!(
                    matches!(cmds.first(), Some(PathCmd::MoveTo(_, _))),
                    "{icon:?} did not start with MoveTo"
                );
                for &cmd in cmds {
                    let pts: &[(f32, f32)] = match cmd {
                        PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => &[(x, y)],
                        PathCmd::CubicTo { c1, c2, to } => &[c1, c2, to],
                        PathCmd::QuadTo { c, to } => &[c, to],
                        PathCmd::ArcTo { to, .. } => &[to],
                        PathCmd::Close => &[],
                    };
                    for &(x, y) in pts {
                        assert!(
                            x.is_finite()
                                && y.is_finite()
                                && (-2.0..=26.0).contains(&x)
                                && (-2.0..=26.0).contains(&y),
                            "{icon:?} out-of-range point ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn parses_compact_arc_flags_without_spaces() {
        let cmds = parse_path_data("M2 2a3 3 0 013 3A1.5 1.5 0 108 6z");
        assert_eq!(
            cmds,
            vec![
                PathCmd::MoveTo(2.0, 2.0),
                PathCmd::ArcTo {
                    rx: 3.0,
                    ry: 3.0,
                    x_rotation: 0.0,
                    large_arc: false,
                    sweep: true,
                    to: (5.0, 5.0),
                },
                PathCmd::ArcTo {
                    rx: 1.5,
                    ry: 1.5,
                    x_rotation: 0.0,
                    large_arc: true,
                    sweep: false,
                    to: (8.0, 6.0),
                },
                PathCmd::Close,
            ]
        );
    }

    #[test]
    fn converts_rgba_to_premultiplied_bgra() {
        let rgba = [
            255, 0, 128, 255, // opaque
            200, 100, 50, 0, // transparent
            200, 100, 50, 128, // ~50% alpha
        ];
        assert_eq!(
            rgba_to_premultiplied_bgra(&rgba),
            vec![128, 0, 255, 255, 0, 0, 0, 0, 25, 50, 100, 128]
        );
    }
}
