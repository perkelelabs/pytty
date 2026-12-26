//! The files of the page, and the fonts of this computer for text that the page has no font for.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io;
use std::net::TcpStream;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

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

/// Whether the path has the hash of the contents in it (`pytty-web-bindgen pack`).
fn is_hashed(path: &str) -> bool {
    let folder = path.trim_start_matches('/').split('/').next();
    let hash = folder.and_then(|folder| folder.rsplit_once('-'));
    hash.is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The packed file next to `path` in the best way that the browser knows.
fn packed(path: &Path, accepted: &str) -> Option<(PathBuf, &'static str)> {
    let knows = |name| {
        accepted
            .split(',')
            .any(|e| e.split(';').next().map(str::trim) == Some(name))
    };
    [("br", "br"), ("gzip", "gz")]
        .into_iter()
        .filter(|(name, _)| knows(name))
        .map(|(name, end)| (PathBuf::from(format!("{}.{end}", path.display())), name))
        .find(|(file, _)| file.is_file())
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
    let Some(path) = path.filter(|path| path.is_file()) else {
        return respond(stream, "404 Not Found", &[], b"");
    };
    let accepted = request.header("accept-encoding").unwrap_or("");
    let packed = packed(&path, accepted);
    let body = std::fs::read(packed.as_ref().map_or(&path, |(file, _)| file))?;
    let mut hasher = DefaultHasher::new();
    body.hash(&mut hasher);
    let tag = format!("\"{:016x}\"", hasher.finish());
    let cache = match request.path.as_str() {
        path if is_hashed(path) => "private, max-age=31536000, immutable",
        "/font" => "private, max-age=86400",
        _ => "no-cache",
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
    if let Some((_, name)) = packed {
        headers.push(("Content-Encoding", name));
    }
    respond(stream, "200 OK", &headers, &body)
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

    #[test]
    fn only_names_with_a_hash_stay_forever() {
        assert!(is_hashed("/page-0123456789abcdef/main.js"));
        for path in ["/", "/sw.js", "/icon-512.png", "/page-1/main.js", "/font"] {
            assert!(!is_hashed(path), "{path}");
        }
    }

    #[test]
    fn a_browser_gets_what_it_can_unpack() {
        let folder = std::env::temp_dir().join(format!("pytty-page-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a.js", "a.js.br", "a.js.gz"] {
            std::fs::write(folder.join(name), name).unwrap();
        }
        let found = |accepted| packed(&folder.join("a.js"), accepted).map(|(_, name)| name);
        assert_eq!(found("gzip, deflate, br, zstd"), Some("br"));
        assert_eq!(found("gzip;q=1.0, deflate"), Some("gzip"));
        assert_eq!(found(""), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
