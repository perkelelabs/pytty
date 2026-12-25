//! Makes the page quick to load: names that change with the contents, so that a browser never asks
//! for a file that it has, and Brotli next to each file.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// The folders that get the hash of their contents in their name. `page` is the last one, because
/// its files name the other two.
const FOLDERS: [&str; 3] = ["client", "fonts", "page"];
/// Files that only some visits need: `sw.js` keeps them after their first use.
const LATER: [&str; 1] = ["SymbolsNerdFont-Regular.ttf"];

pub fn pack(folder: &Path) -> io::Result<()> {
    for name in FOLDERS {
        let files = files(&folder.join(name))?;
        let mut hasher = DefaultHasher::new();
        for file in files.iter().chain([&folder.join("index.html")]) {
            if name == "page" || !file.ends_with("index.html") {
                file.strip_prefix(folder).unwrap_or(file).hash(&mut hasher);
                std::fs::read(file)?.hash(&mut hasher);
            }
        }
        let hashed = format!("{name}-{:016x}", hasher.finish());
        std::fs::rename(folder.join(name), folder.join(&hashed))?;
        for file in self::files(folder)? {
            if file
                .extension()
                .is_some_and(|e| e == "js" || e == "css" || e == "html")
            {
                let text = std::fs::read_to_string(&file)?;
                let new = text.replace(&format!("/{name}/"), &format!("/{hashed}/"));
                if new != text {
                    std::fs::write(&file, new)?;
                }
            }
        }
    }
    let worker = folder.join("sw.js");
    let list: String = files(folder)?
        .iter()
        .filter_map(|file| file.strip_prefix(folder).ok())
        .filter(|file| file.components().count() > 1 && !LATER.iter().any(|l| file.ends_with(l)))
        .map(|file| format!("  \"/{}\",\n", file.display()).replace('\\', "/"))
        .collect();
    let text = std::fs::read_to_string(&worker)?;
    let new = text.replace("const FILES = [];", &format!("const FILES = [\n{list}];"));
    if new == text {
        return Err(io::Error::other("sw.js has no place for the list of files"));
    }
    std::fs::write(&worker, new)?;
    for file in files(folder)? {
        if file.extension().is_some_and(|e| e != "png") {
            compress(&file)?;
        }
    }
    Ok(())
}

/// All files below a folder, in an order that is the same on each computer.
fn files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(files(&path)?);
        } else {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

fn compress(file: &Path) -> io::Result<()> {
    let mut packed = file.as_os_str().to_owned();
    packed.push(".br");
    let mut writer = brotli::CompressorWriter::new(std::fs::File::create(packed)?, 1 << 16, 11, 24);
    writer.write_all(&std::fs::read(file)?)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(folder: &Path, font: &str) -> Vec<String> {
        let _ = std::fs::remove_dir_all(folder);
        for (name, text) in [
            ("index.html", "<script src=\"./page/main.js\">"),
            ("sw.js", "const FILES = [];"),
            (
                "page/main.js",
                "import \"../client/a.js\"; load(\"../fonts/a.ttf\")",
            ),
            ("client/a.js", "a"),
            ("fonts/a.ttf", font),
            ("fonts/SymbolsNerdFont-Regular.ttf", "icons"),
        ] {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        pack(folder).unwrap();
        let names = files(folder).unwrap().into_iter();
        let names = names.map(|f| f.strip_prefix(folder).unwrap().to_str().unwrap().to_owned());
        names.collect()
    }

    #[test]
    fn a_name_changes_with_the_contents_and_with_what_it_uses() {
        let folder = std::env::temp_dir().join(format!("pytty-pack-{}", std::process::id()));
        let first = build(&folder, "one");
        let main = first.iter().find(|f| f.ends_with("main.js")).unwrap();
        let font = first.iter().find(|f| f.ends_with("/a.ttf")).unwrap();
        let text = std::fs::read_to_string(folder.join(main)).unwrap();
        assert!(text.contains(&format!("../{font}")), "{text}");
        let index = std::fs::read_to_string(folder.join("index.html")).unwrap();
        assert!(index.contains(&format!("./{main}")), "{index}");
        let worker = std::fs::read_to_string(folder.join("sw.js")).unwrap();
        assert!(worker.contains(&format!("\"/{main}\"")) && !worker.contains("Symbols"));
        assert!(first.iter().any(|f| f == "index.html.br"));
        assert_eq!(build(&folder, "one"), first);
        let second = build(&folder, "two");
        let same = |end: &str| {
            first.iter().find(|f| f.ends_with(end)) == second.iter().find(|f| f.ends_with(end))
        };
        assert!(same("/a.js"));
        assert!(!same("/a.ttf") && !same("main.js"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
