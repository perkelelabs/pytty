//! The files of the page, and the fonts of this computer for text that the page has no font for.

use std::io;
use std::net::TcpStream;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use crate::http::{Request, respond};

fn kind(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/manifest+json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ttf" | "ttc" | "otf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

/// The file of the page for a path of a request, never one outside of `folder`.
fn file(folder: &Path, path: &str) -> Option<PathBuf> {
    let path = path.strip_prefix('/')?;
    let path = Path::new(if path.is_empty() { "index.html" } else { path });
    path.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| folder.join(path))
}

/// The font file that fontconfig gives for a pattern of the request: `family` with `style`, or a
/// font that has `char`.
fn font(request: &Request) -> Option<PathBuf> {
    let safe = |text: &str| {
        let ok = |c: char| c.is_alphanumeric() || " -_.".contains(c);
        (!text.is_empty() && text.len() < 100 && text.chars().all(ok)).then(|| text.to_owned())
    };
    let family = safe(request.query("family"));
    let char = request.query("char").chars().next();
    let pattern = match (&family, char) {
        (Some(family), _) => match request.query("style") {
            "" => family.replace('-', "\\-"),
            style => format!("{}:style={}", family.replace('-', "\\-"), safe(style)?),
        },
        (None, Some(c)) => format!("monospace:charset={:x}", u32::from(c)),
        (None, None) => return None,
    };
    let output = Command::new("fc-match")
        .args(["-f", "%{family}\n%{file}", &pattern])
        .output()
        .ok()?;
    let output = String::from_utf8(output.stdout).ok()?;
    let (families, file) = output.split_once('\n')?;
    // fc-match always gives a font, also when the family is not there.
    let found = family.is_none_or(|family| {
        families
            .split(',')
            .any(|name| name.eq_ignore_ascii_case(&family))
    });
    found.then(|| PathBuf::from(file))
}

pub fn serve(stream: &TcpStream, request: &Request, folder: &Path) -> io::Result<()> {
    let path = match request.path.as_str() {
        "/font" => font(request),
        path => file(folder, path),
    };
    let found = path.and_then(|path| {
        let packed = PathBuf::from(format!("{}.gz", path.display()));
        let zip = request
            .header("accept-encoding")
            .is_some_and(|e| e.contains("gzip"))
            && packed.is_file();
        let source = if zip { packed } else { path.clone() };
        let info = source.metadata().ok().filter(|i| i.is_file())?;
        let time = info.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let tag = format!("\"{:x}-{:x}\"", time.as_nanos(), info.len());
        Some((path, source, tag, zip))
    });
    let Some((path, source, tag, zip)) = found else {
        return respond(stream, "404 Not Found", &[], b"");
    };
    // The browser asks each time if its copy is the current one. Not for the icons: they would be
    // away while it asks, or when the page draws one without a connection.
    let cache = match request.path.starts_with("/icons/") {
        true => "private, max-age=604800",
        false => "no-cache",
    };
    let mut headers = vec![
        ("Content-Type", kind(&path)),
        ("Cache-Control", cache),
        ("Vary", "Accept-Encoding"),
        ("ETag", &tag),
    ];
    if request.header("if-none-match") == Some(&tag) {
        return respond(stream, "304 Not Modified", &headers, b"");
    }
    if zip {
        headers.push(("Content-Encoding", "gzip"));
    }
    respond(stream, "200 OK", &headers, &std::fs::read(source)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_file_outside_of_the_page() {
        let folder = Path::new("/page");
        assert_eq!(file(folder, "/"), Some("/page/index.html".into()));
        assert_eq!(
            file(folder, "/fonts/a.ttf"),
            Some("/page/fonts/a.ttf".into())
        );
        for path in ["/../etc/passwd", "//etc/passwd", "/a/../../b", "etc"] {
            assert_eq!(file(folder, path), None, "{path}");
        }
    }
}
