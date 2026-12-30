//! Text math behind the terminal's accessible text (AT-SPI through `GtkAccessibleText`) over
//! the core's `accessibility_text()`: character slices, word/line boundaries, and the
//! minimal change between two screen contents so screen readers hear only what changed.

/// Unit for `contents_at` (mirrors `GtkAccessibleTextGranularity`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Granularity {
    Character,
    Word,
    Line,
}

/// Characters `start..end` of `text` (character offsets, clamped).
pub fn slice(text: &str, start: u32, end: u32) -> &str {
    let byte = |n: u32| {
        text.char_indices()
            .nth(n as usize)
            .map_or(text.len(), |(i, _)| i)
    };
    let (start, end) = (byte(start), byte(end.max(start)));
    &text[start..end]
}

/// The character range around `offset` for a granularity, end exclusive.
pub fn boundaries(text: &str, offset: u32, granularity: Granularity) -> (u32, u32) {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len() as u32;
    let offset = offset.min(len);
    let is_break = |c: char| match granularity {
        Granularity::Character => true,
        Granularity::Word => c.is_whitespace(),
        Granularity::Line => c == '\n',
    };
    if granularity == Granularity::Character {
        return (offset, (offset + 1).min(len));
    }
    let start = (0..offset)
        .rev()
        .find(|&i| is_break(chars[i as usize]))
        .map_or(0, |i| i + 1);
    let end = (offset..len)
        .find(|&i| is_break(chars[i as usize]))
        .unwrap_or(len);
    // Lines include their newline, as GTK's own text widgets report them.
    let end = if granularity == Granularity::Line && end < len {
        end + 1
    } else {
        end
    };
    (start, end)
}

/// The smallest change from `old` to `new`: common prefix length, then the end of the
/// replaced range in `old` and of the inserted range in `new` (character offsets).
pub fn diff(old: &str, new: &str) -> Option<(u32, u32, u32)> {
    if old == new {
        return None;
    }
    let mut old_it = old.char_indices().peekable();
    let mut new_it = new.char_indices().peekable();
    let mut prefix = 0usize;
    let (old_start, new_start) = loop {
        match (old_it.peek().copied(), new_it.peek().copied()) {
            (Some((_, oc)), Some((_, nc))) if oc == nc => {
                old_it.next();
                new_it.next();
                prefix += 1;
            }
            (o, n) => {
                break (
                    o.map_or(old.len(), |(i, _)| i),
                    n.map_or(new.len(), |(i, _)| i),
                );
            }
        }
    };
    let old_tail = &old[old_start..];
    let new_tail = &new[new_start..];
    let mut old_rev = old_tail.char_indices().rev().peekable();
    let mut new_rev = new_tail.char_indices().rev().peekable();
    let (old_end, new_end) = loop {
        match (old_rev.peek().copied(), new_rev.peek().copied()) {
            (Some((_, oc)), Some((_, nc))) if oc == nc => {
                old_rev.next();
                new_rev.next();
            }
            (Some((ob, oc)), Some((nb, nc))) => {
                break (ob + oc.len_utf8(), nb + nc.len_utf8());
            }
            (Some((ob, oc)), None) => break (ob + oc.len_utf8(), 0),
            (None, Some((nb, nc))) => break (0, nb + nc.len_utf8()),
            (None, None) => break (0, 0),
        }
    };
    let old_mid_chars = old_tail[..old_end].chars().count();
    let new_mid_chars = new_tail[..new_end].chars().count();
    Some((
        prefix as u32,
        (prefix + old_mid_chars) as u32,
        (prefix + new_mid_chars) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: &str = "$ ls -l\nred 你好 🙂\n$ ";

    #[test]
    fn slicing() {
        assert_eq!(slice(SCREEN, 2, 7), "ls -l");
        assert_eq!(slice(SCREEN, 12, 14), "你好");
        assert_eq!(slice(SCREEN, 18, 99), " ");
        assert_eq!(slice(SCREEN, 20, 99), "");
        assert_eq!(slice(SCREEN, 5, 2), "");
    }

    #[test]
    fn granularity() {
        assert_eq!(boundaries(SCREEN, 3, Granularity::Word), (2, 4));
        assert_eq!(boundaries(SCREEN, 9, Granularity::Line), (8, 17));
        assert_eq!(boundaries(SCREEN, 18, Granularity::Line), (17, 19));
        assert_eq!(boundaries(SCREEN, 12, Granularity::Character), (12, 13));
    }

    #[test]
    fn minimal_change() {
        assert_eq!(diff("abc", "abc"), None);
        assert_eq!(diff("$ \n", "$ ls\n"), Some((2, 2, 4)));
        assert_eq!(diff("hello world", "hello"), Some((5, 11, 5)));
        assert_eq!(diff("aaa", "aaaa"), Some((3, 3, 4)));
        assert_eq!(diff("", "abc"), Some((0, 0, 3)));
        assert_eq!(diff("abc", ""), Some((0, 3, 0)));
        assert_eq!(diff("ababa", "aba"), Some((3, 5, 3)));
        assert_eq!(diff("aba", "ababa"), Some((3, 3, 5)));
        assert_eq!(diff("ab你好cd", "ab你啊cd"), Some((3, 4, 4)));
        assert_eq!(diff("🙂a🙂", "🙂b🙂"), Some((1, 2, 2)));
        assert_eq!(diff("a🙂b", "a🙂🙂b"), Some((2, 2, 3)));
    }
}
