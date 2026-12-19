//! Writes a payload (layout in `format.rs`). Used by the build script, which compiles this
//! file on its own, and by the tests; the installer itself only reads payloads.

use sha2::{Digest, Sha256};

use super::format::{FORMAT, MAGIC, valid_path};

/// What the build script uses: zstd's strongest regular level. With long-distance matching
/// over a window that spans the whole stream, `bin\pytty.exe` compresses against the code
/// it shares with `pytty.exe` (41.9 MB of x64 files become 9.7 MB, see docs/windows.md).
pub const LEVEL: i32 = 19;

/// Packs `files` (path, contents) in the given order.
pub fn pack(files: &[(String, Vec<u8>)], level: i32) -> Result<Vec<u8>, String> {
    let table: Vec<(&str, u64)> = files
        .iter()
        .map(|(path, data)| (path.as_str(), data.len() as u64))
        .collect();
    let mut out = header(&table)?;
    if !files.is_empty() {
        let mut content = Vec::with_capacity(files.iter().map(|(_, data)| data.len()).sum());
        for (_, data) in files {
            content.extend_from_slice(data);
        }
        out.extend(compress(&content, level).map_err(|err| format!("zstd: {err}"))?);
    }
    let hash = Sha256::digest(&out);
    out.extend_from_slice(&hash);
    Ok(out)
}

fn compress(content: &[u8], level: i32) -> std::io::Result<Vec<u8>> {
    let mut compressor = zstd::bulk::Compressor::new(level)?;
    compressor.include_checksum(true)?;
    compressor.long_distance_matching(true)?;
    compressor.window_log(window_log(content.len()))?;
    compressor.compress(content)
}

/// The smallest power-of-two window covering `len`, at most 2^27 (128 MiB): the largest a
/// decoder accepts without opting in, and ruzstd's default limit.
fn window_log(len: usize) -> u32 {
    let bits = usize::BITS - len.saturating_sub(1).leading_zeros();
    bits.clamp(20, 27)
}

/// The header up to the stream: magic, format and the file table.
pub fn header(files: &[(&str, u64)]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(16 + files.len() * 32);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    let count = u32::try_from(files.len()).map_err(|_| "too many files".to_string())?;
    out.extend_from_slice(&count.to_le_bytes());
    for (path, size) in files {
        if !valid_path(path) {
            return Err(format!("not a valid payload path: {path:?}"));
        }
        let len = u16::try_from(path.len()).map_err(|_| format!("path too long: {path}"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&size.to_le_bytes());
    }
    Ok(out)
}
