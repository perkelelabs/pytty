//! Timestamps beside the output (iTerm2's Show Timestamps): when each row was written, in
//! local time.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// Rows' times (unix seconds) in the local time zone, for showing: rows written in the
/// same second share one formatting.
pub(crate) fn format_rows(times: Vec<(u16, i64)>) -> Vec<(u16, String)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    let zone = TimeZone::system();
    let mut last: Option<(i64, String)> = None;
    times
        .into_iter()
        .map(|(row, time)| {
            let text = match &last {
                Some((at, text)) if *at == time => text.clone(),
                _ => {
                    let text = format(time, now, &zone);
                    last = Some((time, text.clone()));
                    text
                }
            };
            (row, text)
        })
        .collect()
}

/// `time` (unix seconds) the way a timestamp shows it, `now` being the current time: the
/// time of day today, the weekday and the minute during the past week, the date before
/// that. At most [`kukka_frame::TIMESTAMP_MAX_CHARS`], to fit the timestamp column.
pub(crate) fn format(time: i64, now: i64, zone: &TimeZone) -> String {
    let (Ok(at), Ok(now)) = (Timestamp::from_second(time), Timestamp::from_second(now)) else {
        return String::new();
    };
    let at = at.to_zoned(zone.clone());
    let today = now.to_zoned(zone.clone()).date();
    let format = if at.date() == today {
        "%H:%M:%S"
    } else if today
        .checked_sub(6.days())
        .is_ok_and(|week_ago| at.date() >= week_ago)
    {
        "%a %H:%M"
    } else {
        "%Y-%m-%d"
    };
    at.strftime(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_more_of_the_date_the_older_it_is() {
        let zone = TimeZone::UTC;
        // Tuesday 2026-10-20 14:03:59 UTC.
        let now = 1_792_505_039;
        assert_eq!(format(now, now, &zone), "14:03:59");
        assert_eq!(format(now - 14 * 3600, now, &zone), "00:03:59");
        assert_eq!(format(now - 15 * 3600, now, &zone), "Mon 23:03");
        assert_eq!(format(now - 6 * 86_400, now, &zone), "Wed 14:03");
        assert_eq!(format(now - 7 * 86_400, now, &zone), "2026-10-13");
        // Each fits the timestamp column.
        for age in [0, 15 * 3600, 7 * 86_400, 400 * 86_400] {
            let text = format(now - age, now, &zone);
            assert!(
                text.chars().count() <= kukka_frame::TIMESTAMP_MAX_CHARS,
                "{text}"
            );
        }
    }
}
