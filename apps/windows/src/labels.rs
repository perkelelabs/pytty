//! User-facing strings computed from core state (platform independent, unit-tested).

use pytty_core::SearchStatus;

/// Find bar count: "3/17" (selected counts from the newest match), "17 matches" when nothing
/// is selected, "No results", "Invalid" for a pattern that did not compile, empty for no pattern.
pub fn search_count(status: Option<&SearchStatus>, pattern_empty: bool) -> String {
    match status {
        _ if pattern_empty => String::new(),
        None => "Invalid".into(),
        Some(s) if s.total_matches == 0 => "No results".into(),
        Some(s) => {
            let total = if s.truncated {
                format!("{}+", s.total_matches)
            } else {
                s.total_matches.to_string()
            };
            match s.selected {
                Some(i) => format!("{}/{total}", i + 1),
                None if s.total_matches == 1 && !s.truncated => "1 match".into(),
                None => format!("{total} matches"),
            }
        }
    }
}

/// The title of the selected tab while a key sequence waits for its second key: the first
/// key, then the title ("Ctrl+F … – pwsh").
pub fn key_sequence_title(first: &str, title: &str) -> String {
    format!("{first} \u{2026} \u{2013} {title}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(total: usize, selected: Option<usize>, truncated: bool) -> SearchStatus {
        SearchStatus {
            total_matches: total,
            selected,
            complete: true,
            truncated,
        }
    }

    #[test]
    fn counts() {
        assert_eq!(
            search_count(Some(&status(17, Some(2), false)), false),
            "3/17"
        );
        assert_eq!(
            search_count(Some(&status(17, None, false)), false),
            "17 matches"
        );
        assert_eq!(
            search_count(Some(&status(1, None, false)), false),
            "1 match"
        );
        assert_eq!(search_count(Some(&status(1, Some(0), false)), false), "1/1");
        assert_eq!(
            search_count(Some(&status(0, None, false)), false),
            "No results"
        );
        assert_eq!(
            search_count(Some(&status(100_000, Some(0), true)), false),
            "1/100000+"
        );
        assert_eq!(search_count(None, false), "Invalid");
        assert_eq!(search_count(None, true), "");
    }

    #[test]
    fn a_waiting_key_sequence_shows_before_the_title() {
        assert_eq!(
            key_sequence_title("Ctrl+F", "pwsh"),
            "Ctrl+F \u{2026} \u{2013} pwsh"
        );
    }
}
