//! Badge text: iTerm2's `\(...)` interpolations filled in.

/// `format` with each `\(name)` replaced by `value(name)`, empty when it has none. Names are
/// iTerm2's: `session.hostname`, `session.username`, `session.path`, `session.name`,
/// `session.jobName`, `session.columns`, `session.rows` and `user.<variable>`.
pub(crate) fn interpolate(format: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(format.len());
    let mut rest = format;
    while let Some(start) = rest.find("\\(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            // Unclosed: shown as it is.
            out.push_str(&rest[start..]);
            return out;
        };
        out.push_str(&value(after[..end].trim()).unwrap_or_default());
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_interpolations() {
        let value = |name: &str| match name {
            "session.hostname" => Some("build".to_owned()),
            "user.stage" => Some("prod".to_owned()),
            _ => None,
        };
        assert_eq!(interpolate("\\(session.hostname)", value), "build");
        assert_eq!(
            interpolate("on \\( session.hostname ) [\\(user.stage)]\\(nope)!", value),
            "on build [prod]!"
        );
        assert_eq!(interpolate("plain\nlines", value), "plain\nlines");
        assert_eq!(
            interpolate("open \\(session.hostname", value),
            "open \\(session.hostname"
        );
    }
}
