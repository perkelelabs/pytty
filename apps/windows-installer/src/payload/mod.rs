//! The files pytty-setup installs, packed into the exe by the build script (`format.rs` has the
//! layout). [`Payload::parse`] checks the SHA-256 before anything else reads the payload;
//! [`Payload::extract`] then streams the zstd frame into the files.

mod format;
#[cfg(test)]
pub mod pack;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use ruzstd::decoding::StreamingDecoder;
use sha2::{Digest, Sha256};

pub use format::{APP, REQUIRED, SETUP};
use format::{FORMAT, HASH_LEN, MAGIC};

pub struct Entry {
    /// Relative, '/'-separated.
    pub path: String,
    pub size: u64,
}

pub struct Payload<'a> {
    entries: Vec<Entry>,
    stream: &'a [u8],
}

impl<'a> Payload<'a> {
    /// Checks the SHA-256 of the whole payload, then reads its file table.
    pub fn parse(blob: &'a [u8]) -> Result<Self> {
        ensure!(
            blob.len() >= MAGIC.len() + 8 + HASH_LEN,
            "the payload is truncated ({} bytes)",
            blob.len()
        );
        let (body, hash) = blob.split_at(blob.len() - HASH_LEN);
        ensure!(
            Sha256::digest(body).as_slice() == hash,
            "the setup file is damaged (payload SHA-256 mismatch): download it again"
        );
        let mut reader = Reader(body);
        ensure!(reader.take(MAGIC.len())? == MAGIC, "not a pytty payload");
        let format = reader.u32()?;
        ensure!(
            format == FORMAT,
            "payload format {format} is not supported (this setup reads {FORMAT})"
        );
        let count = reader.u32()?;
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..count {
            let len = usize::from(reader.u16()?);
            let path =
                std::str::from_utf8(reader.take(len)?).context("a payload path is not UTF-8")?;
            ensure!(format::valid_path(path), "invalid payload path {path:?}");
            // Windows file names are case-insensitive.
            ensure!(
                seen.insert(path.to_lowercase()),
                "duplicate payload path {path:?}"
            );
            let size = reader.u64()?;
            entries.push(Entry {
                path: path.to_string(),
                size,
            });
        }
        ensure!(
            entries.is_empty() == reader.0.is_empty(),
            "the payload stream does not match its file table"
        );
        if !entries.is_empty() {
            for required in REQUIRED {
                ensure!(
                    entries.iter().any(|entry| entry.path == required),
                    "the payload has no {required}"
                );
            }
        }
        Ok(Self {
            entries,
            stream: reader.0,
        })
    }

    /// No files: the uninstaller-only build.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Bytes once extracted.
    pub fn size(&self) -> u64 {
        self.entries.iter().map(|entry| entry.size).sum()
    }

    /// Writes every file below `dest` (which must not contain them yet) and flushes each to
    /// disk, calling `progress` with the bytes written so far.
    pub fn extract(&self, dest: &Path, mut progress: impl FnMut(u64)) -> Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let mut decoder =
            StreamingDecoder::new(self.stream).map_err(|err| anyhow!("payload stream: {err}"))?;
        let mut buf = vec![0; 1 << 18];
        let mut done = 0;
        for entry in &self.entries {
            let path = native_path(dest, &entry.path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create {}", parent.display()))?;
            }
            let mut file = File::create_new(&path)
                .with_context(|| format!("cannot create {}", path.display()))?;
            let mut left = entry.size;
            while left > 0 {
                let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                let read = decoder
                    .read(&mut buf[..want])
                    .with_context(|| format!("cannot decompress {}", entry.path))?;
                ensure!(read > 0, "the payload stream ends inside {}", entry.path);
                file.write_all(&buf[..read])
                    .with_context(|| format!("cannot write {}", path.display()))?;
                left -= read as u64;
                done += read as u64;
                progress(done);
            }
            // A swapped-in install must not hold half-written files after a power cut.
            file.sync_all()
                .with_context(|| format!("cannot flush {}", path.display()))?;
        }
        ensure!(
            decoder.read(&mut buf[..1])? == 0,
            "the payload stream is longer than its file table"
        );
        let frame = &decoder.decoder;
        if let (Some(stored), Some(computed)) = (
            frame.get_checksum_from_data(),
            frame.get_calculated_checksum(),
        ) {
            ensure!(
                stored == computed,
                "the decompressed payload fails its checksum"
            );
        }
        Ok(())
    }
}

/// `dest` joined with a '/'-separated payload path.
pub fn native_path(dest: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(dest.to_path_buf(), |dir, name| dir.join(name))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        ensure!(self.0.len() >= len, "the payload header is truncated");
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
    }
}

#[cfg(test)]
mod tests {
    use super::format::{CLI, valid_path};
    use super::pack::{LEVEL, header, pack};
    use super::*;

    /// Incompressible on its own, so only the window can shrink the second copy.
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    /// A full payload: the two big exes share most of their bytes, as the real ones do.
    fn files() -> Vec<(String, Vec<u8>)> {
        let big = noise(1 << 20);
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (APP.into(), big.clone()),
            (CLI.into(), big[1000..].to_vec()),
            (SETUP.into(), Vec::new()),
        ];
        for small in &REQUIRED[3..] {
            files.push((small.to_string(), small.as_bytes().to_vec()));
        }
        files
    }

    #[test]
    fn round_trip() {
        let files = files();
        let blob = pack(&files, 3).unwrap();
        let payload = Payload::parse(&blob).unwrap();
        let total: u64 = files.iter().map(|(_, data)| data.len() as u64).sum();
        assert_eq!(payload.size(), total);
        let paths: Vec<&str> = payload.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, REQUIRED);

        let dir = tempfile::tempdir().unwrap();
        let mut last = 0;
        payload.extract(dir.path(), |done| last = done).unwrap();
        assert_eq!(last, total);
        for (path, data) in &files {
            assert_eq!(
                &fs::read(native_path(dir.path(), path)).unwrap(),
                data,
                "{path}"
            );
        }
        // The window spans both copies, so the second one costs almost nothing.
        let one = files[0].1.len();
        assert!(
            blob.len() < one + one / 10,
            "{} bytes for 2 x {one}",
            blob.len()
        );
    }

    #[test]
    fn extract_refuses_to_overwrite() {
        let blob = pack(&files(), 1).unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("pytty.exe"), b"old").unwrap();
        let err = Payload::parse(&blob)
            .unwrap()
            .extract(dir.path(), |_| ())
            .unwrap_err();
        assert!(err.to_string().contains("cannot create"), "{err:#}");
    }

    #[test]
    fn every_damaged_byte_is_caught_before_extracting() {
        let blob = pack(&files(), 1).unwrap();
        for at in [0, 9, 20, blob.len() / 2, blob.len() - 40, blob.len() - 1] {
            let mut bad = blob.clone();
            bad[at] ^= 0x20;
            let err = Payload::parse(&bad).err().expect("damage detected");
            assert!(err.to_string().contains("SHA-256"), "byte {at}: {err:#}");
        }
        assert!(Payload::parse(&blob[..blob.len() - 1]).is_err());
        assert!(Payload::parse(&[]).is_err());
    }

    #[test]
    fn empty_payload_is_the_uninstaller() {
        let blob = pack(&[], LEVEL).unwrap();
        let payload = Payload::parse(&blob).unwrap();
        assert!(payload.is_empty());
        assert_eq!(payload.size(), 0);
        payload.extract(Path::new("/nonexistent"), |_| ()).unwrap();
    }

    #[test]
    fn rejects_other_formats() {
        let mut blob = pack(&files(), 1).unwrap();
        blob[8] = 2;
        let len = blob.len() - HASH_LEN;
        let hash = Sha256::digest(&blob[..len]);
        blob[len..].copy_from_slice(&hash);
        let err = Payload::parse(&blob).err().unwrap();
        assert!(err.to_string().contains("format 2"), "{err:#}");
    }

    #[test]
    fn rejects_incomplete_payloads() {
        let files: Vec<_> = files()
            .into_iter()
            .filter(|(path, _)| path != CLI)
            .collect();
        let err = Payload::parse(&pack(&files, 1).unwrap()).err().unwrap();
        assert!(err.to_string().contains("no bin/pytty.exe"), "{err:#}");
    }

    #[test]
    fn rejects_duplicates_that_windows_would_merge() {
        let files = vec![
            ("a.txt".into(), b"1".to_vec()),
            ("A.TXT".into(), b"2".to_vec()),
        ];
        let err = Payload::parse(&pack(&files, 1).unwrap()).err().unwrap();
        assert!(err.to_string().contains("duplicate"), "{err:#}");
    }

    #[test]
    fn paths() {
        for ok in [
            "pytty.exe",
            "bin/pytty.exe",
            "a b/c-d_e.f",
            "console.exe",
            "com10",
            "lpt.txt",
        ] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in [
            "",
            "/abs",
            "a//b",
            "trailing/",
            "../up",
            "a/./b",
            "C:/x",
            "a\\b",
            "x.",
            "x ",
            "con",
            "CON.txt",
            "nul",
            "aux.md",
            "com1",
            "LPT9.log",
            "a|b",
            "q?",
            "tab\t",
        ] {
            assert!(!valid_path(bad), "{bad:?}");
            assert!(header(&[(bad, 0)]).is_err(), "{bad:?}");
        }
        assert!(REQUIRED.iter().all(|path| valid_path(path)));
        assert!(header(&[("a/../b", 0)]).is_err());
    }
}
