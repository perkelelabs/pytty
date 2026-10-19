//! Filtering for the command palette and the shortcut list (platform independent,
//! unit-tested): case-insensitive subsequence matching that prefers word starts and runs.

/// How well `query` matches `text`: `None` when its characters do not all appear in order.
/// Higher is better: matches at the start of words and consecutive matches score more.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.chars().collect();
    let mut score = 0;
    let mut qi = 0;
    let mut previous_match: Option<usize> = None;
    for (i, c) in text.iter().enumerate() {
        if qi == query.len() {
            break;
        }
        if c.to_lowercase().next() == Some(query[qi]) {
            let word_start = i == 0 || !text[i - 1].is_alphanumeric();
            score += 1;
            if word_start {
                score += 8;
            }
            if previous_match == Some(i.wrapping_sub(1)) {
                score += 4;
            }
            previous_match = Some(i);
            qi += 1;
        }
    }
    // Shorter texts win ties: "Copy" before "Copy Last Output" for "copy".
    (qi == query.len()).then(|| score * 100 - text.len() as i32)
}

/// Indices of `texts` matching `query`, best first (stable for equal scores).
pub fn filter<'a>(texts: impl IntoIterator<Item = &'a str>, query: &str) -> Vec<usize> {
    let mut scored: Vec<(usize, i32)> = texts
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| fuzzy_score(query, t).map(|s| (i, s)))
        .collect();
    if !query.trim().is_empty() {
        scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    }
    scored.into_iter().map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence() {
        assert!(fuzzy_score("spr", "Split Right").is_some());
        assert!(fuzzy_score("xyz", "Split Right").is_none());
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn word_starts_and_short_texts_win() {
        let texts = ["Copy Last Output", "Copy", "Clear Scrollback"];
        assert_eq!(filter(texts, "copy"), vec![1, 0]);
        assert_eq!(filter(texts, "cs")[0], 2);
        assert_eq!(filter(texts, ""), vec![0, 1, 2]);
    }
}
