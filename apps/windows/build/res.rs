//! Minimal writer for the 32-bit Win32 `.res` format (what `rc.exe` produces).
//!
//! Layout per resource: `DataSize, HeaderSize, TYPE, NAME, DataVersion, MemoryFlags,
//! LanguageId, Version, Characteristics`, then the data, each part DWORD-aligned.
//! Reference: <https://learn.microsoft.com/windows/win32/menurc/resourceheader>.

pub const IDI_APP: u16 = 1;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const CREATEPROCESS_MANIFEST_RESOURCE_ID: u16 = 1;
const VS_VERSION_INFO: u16 = 1;
const LANG_EN_US: u16 = 0x0409;
const CODEPAGE_UNICODE: u16 = 1200;
const MOVEABLE_PURE_DISCARDABLE: u16 = 0x1030;

pub struct VersionInfo<'a> {
    pub version: [u16; 4],
    pub version_string: &'a str,
    pub company: &'a str,
    pub description: &'a str,
    pub product: &'a str,
    pub internal_name: &'a str,
    pub original_filename: &'a str,
    pub copyright: &'a str,
}

pub struct ResFile {
    buf: Vec<u8>,
    next_icon_id: u16,
}

impl ResFile {
    pub fn new() -> Self {
        let mut file = Self {
            buf: Vec::new(),
            next_icon_id: 1,
        };
        // Every .res file starts with an empty entry (type 0, name 0) marking it as 32-bit.
        file.add(0, 0, 0, 0, &[]);
        file
    }

    pub fn finish(self) -> Vec<u8> {
        self.buf
    }

    /// `images` are `(size, png_bytes)`; Windows Vista+ reads PNG-compressed icon images.
    pub fn add_icon_group(&mut self, group_id: u16, images: &[(u32, Vec<u8>)]) {
        let mut group = Vec::new();
        push_u16(&mut group, 0); // reserved
        push_u16(&mut group, 1); // type: icon
        push_u16(
            &mut group,
            u16::try_from(images.len()).expect("too many icons"),
        );
        for (size, png) in images {
            let id = self.next_icon_id;
            self.next_icon_id += 1;
            self.add(RT_ICON, id, LANG_EN_US, MOVEABLE_PURE_DISCARDABLE, png);
            // GRPICONDIRENTRY: width/height 0 means 256.
            let dim = if *size >= 256 { 0 } else { *size as u8 };
            group.extend_from_slice(&[dim, dim, 0, 0]);
            push_u16(&mut group, 1); // planes
            push_u16(&mut group, 32); // bit count
            push_u32(
                &mut group,
                u32::try_from(png.len()).expect("icon too large"),
            );
            push_u16(&mut group, id);
        }
        self.add(
            RT_GROUP_ICON,
            group_id,
            LANG_EN_US,
            MOVEABLE_PURE_DISCARDABLE,
            &group,
        );
    }

    pub fn add_manifest(&mut self, xml: &[u8]) {
        self.add(
            RT_MANIFEST,
            CREATEPROCESS_MANIFEST_RESOURCE_ID,
            LANG_EN_US,
            0x0030,
            xml,
        );
    }

    pub fn add_version(&mut self, info: &VersionInfo<'_>) {
        let [a, b, c, d] = info.version.map(u32::from);
        let ms = (a << 16) | b;
        let ls = (c << 16) | d;
        let mut fixed = Vec::with_capacity(52);
        for value in [
            0xFEEF_04BD, // signature
            0x0001_0000, // struct version
            ms,
            ls, // file version
            ms,
            ls,          // product version
            0x3F,        // flags mask
            0,           // flags
            0x0004_0004, // VOS_NT_WINDOWS32
            1,           // VFT_APP
            0,           // subtype
            0,
            0, // date
        ] {
            push_u32(&mut fixed, value);
        }

        let strings = [
            ("CompanyName", info.company),
            ("FileDescription", info.description),
            ("FileVersion", info.version_string),
            ("InternalName", info.internal_name),
            ("LegalCopyright", info.copyright),
            ("OriginalFilename", info.original_filename),
            ("ProductName", info.product),
            ("ProductVersion", info.version_string),
        ];
        let string_children: Vec<Vec<u8>> = strings
            .iter()
            .map(|(key, value)| version_string(key, value))
            .collect();
        let table = version_block("040904B0", &[], 0, 1, &string_children);
        let string_file_info = version_block("StringFileInfo", &[], 0, 1, &[table]);
        let mut translation = Vec::new();
        push_u16(&mut translation, LANG_EN_US);
        push_u16(&mut translation, CODEPAGE_UNICODE);
        let var = version_block("Translation", &translation, 4, 0, &[]);
        let var_file_info = version_block("VarFileInfo", &[], 0, 1, &[var]);
        let root = version_block(
            "VS_VERSION_INFO",
            &fixed,
            52,
            0,
            &[string_file_info, var_file_info],
        );
        self.add(RT_VERSION, VS_VERSION_INFO, LANG_EN_US, 0x0030, &root);
    }

    fn add(&mut self, kind: u16, name: u16, lang: u16, flags: u16, data: &[u8]) {
        let mut header = Vec::with_capacity(32);
        push_u32(
            &mut header,
            u32::try_from(data.len()).expect("resource too large"),
        );
        push_u32(&mut header, 32); // header size: fixed because TYPE and NAME are ordinals
        push_u16(&mut header, 0xFFFF);
        push_u16(&mut header, kind);
        push_u16(&mut header, 0xFFFF);
        push_u16(&mut header, name);
        push_u32(&mut header, 0); // data version
        push_u16(&mut header, flags);
        push_u16(&mut header, lang);
        push_u32(&mut header, 0); // version
        push_u32(&mut header, 0); // characteristics
        self.buf.extend_from_slice(&header);
        self.buf.extend_from_slice(data);
        align4(&mut self.buf);
    }
}

/// One node of the VS_VERSIONINFO tree: `wLength, wValueLength, wType, szKey, pad, Value, pad, Children`.
fn version_block(
    key: &str,
    value: &[u8],
    value_len: u16,
    kind: u16,
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut block = vec![0, 0]; // wLength, patched below
    push_u16(&mut block, value_len);
    push_u16(&mut block, kind);
    push_wstr(&mut block, key);
    align4(&mut block);
    block.extend_from_slice(value);
    for child in children {
        align4(&mut block);
        block.extend_from_slice(child);
    }
    let len = u16::try_from(block.len()).expect("version block too large");
    block[..2].copy_from_slice(&len.to_le_bytes());
    block
}

fn version_string(key: &str, value: &str) -> Vec<u8> {
    let mut wide = Vec::new();
    push_wstr(&mut wide, value);
    // For text values wValueLength counts UTF-16 units including the terminator.
    let units = u16::try_from(wide.len() / 2).expect("version string too long");
    version_block(key, &wide, units, 1, &[])
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_wstr(buf: &mut Vec<u8>, s: &str) {
    for unit in s.encode_utf16().chain([0]) {
        push_u16(buf, unit);
    }
}

fn align4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}
