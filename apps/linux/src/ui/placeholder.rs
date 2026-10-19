//! Interim stand-in for a `kukka-core` session: a local line editor that echoes input, so typing,
//! IME, selection, copy/paste and scrolling are exercisable before the core lands.
//! Deleted in phase 2 when `TerminalWidget` drives a real `Session`.

const PROMPT: &str = "$ ";

/// A screen cell as (col, row).
pub type CellPos = (usize, usize);

pub struct Placeholder {
    lines: Vec<String>,
    /// Lines scrolled back from the bottom.
    scroll: usize,
}

impl Default for Placeholder {
    fn default() -> Self {
        Self {
            lines: vec![
                "kukka - GTK 4 + libadwaita frontend".into(),
                "Terminal core not connected yet: input echoes locally.".into(),
                String::new(),
                PROMPT.into(),
            ],
            scroll: 0,
        }
    }
}

impl Placeholder {
    /// Feeds bytes as if written to the PTY.
    pub fn write(&mut self, bytes: &[u8]) {
        for ch in String::from_utf8_lossy(bytes).chars() {
            let line = self.lines.last_mut().expect("never empty");
            match ch {
                '\r' | '\n' => self.lines.push(PROMPT.into()),
                '\x7f' | '\x08' => {
                    if line.len() > PROMPT.len() {
                        line.pop();
                    }
                }
                c if c.is_control() => {}
                c => line.push(c),
            }
        }
        self.scroll = 0;
    }

    pub fn scroll(&mut self, lines: isize, rows: usize) {
        let max = self.lines.len().saturating_sub(rows);
        self.scroll = self.scroll.saturating_add_signed(lines).min(max);
    }

    pub fn at_bottom(&self) -> bool {
        self.scroll == 0
    }

    /// The `rows` lines currently on screen, top to bottom.
    pub fn visible(&self, rows: usize) -> &[String] {
        let end = self.lines.len() - self.scroll.min(self.lines.len());
        &self.lines[end.saturating_sub(rows)..end]
    }

    /// Per-row `(row, from_col, to_col)` spans, `to` exclusive, covered by a selection
    /// between two screen cells (inclusive, any order).
    pub fn selection_spans(
        &self,
        a: CellPos,
        b: CellPos,
        rows: usize,
    ) -> Vec<(usize, usize, usize)> {
        let (start, end) = if (a.1, a.0) <= (b.1, b.0) {
            (a, b)
        } else {
            (b, a)
        };
        self.visible(rows)
            .iter()
            .enumerate()
            .take(end.1 + 1)
            .skip(start.1)
            .map(|(row, line)| {
                let len = line.chars().count();
                let from = if row == start.1 { start.0.min(len) } else { 0 };
                let to = if row == end.1 {
                    (end.0 + 1).min(len)
                } else {
                    len
                };
                (row, from, to.max(from))
            })
            .collect()
    }

    /// Text of a selection, rows joined with newlines.
    pub fn text_between(&self, a: CellPos, b: CellPos, rows: usize) -> String {
        let visible = self.visible(rows);
        self.selection_spans(a, b, rows)
            .into_iter()
            .map(|(row, from, to)| {
                visible[row]
                    .chars()
                    .skip(from)
                    .take(to - from)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_and_select() {
        let mut p = Placeholder::default();
        p.write(b"ls\x7fs -l\r");
        let rows = p.visible(2).to_vec();
        assert_eq!(rows, vec!["$ ls -l".to_string(), "$ ".to_string()]);
        assert_eq!(p.text_between((2, 0), (6, 0), 2), "ls -l");
        assert_eq!(p.text_between((0, 1), (2, 0), 2), "ls -l\n$");
    }

    #[test]
    fn scrollback() {
        let mut p = Placeholder::default();
        p.scroll(1, 2);
        assert_eq!(p.visible(2)[1], "");
        p.scroll(100, 2);
        assert_eq!(p.visible(2)[0], "kukka - GTK 4 + libadwaita frontend");
        p.write(b"x");
        assert_eq!(p.visible(1)[0], "$ x");
    }
}
