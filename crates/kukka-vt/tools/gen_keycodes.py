#!/usr/bin/env python3
"""Generate crates/kukka-vt/src/keycode.rs.

Usage: gen_keycodes.py <libghostty-vt src/key.rs> <ghostty src/input/keycodes.zig> <output>

Inputs come from the pinned libghostty-rs checkout (cargo git checkout) and the Ghostty
checkout the libghostty-vt-sys build fetches into its OUT_DIR. Rerun after bumping the pin.
"""
import re, sys
keys_src = open(sys.argv[1]).read()
body = keys_src[keys_src.index('pub enum Key {'):]
body = body[:body.index('\n}')]
variants = re.findall(r'^\s+([A-Za-z0-9]+) = (\d+),', body, re.M)
names = [v for v, _ in variants]
def w3c(v):
    if len(v) == 1 and v.isalpha():
        return 'Key' + v
    return v
kc = {v: (('Key' + v) if (len(v) == 1 and v.isalpha()) else v) for v in names}
zig = open(sys.argv[2]).read()
raw = zig[zig.index('pub const raw_entries'):]
raw = raw[:raw.index('\n};')]
entries = re.findall(r'\.\{ (0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+), "([A-Za-z0-9]*)" \}', raw)
w3c_set = set(kc.values())
evdev, xkb, win, mac = {}, {}, {}, {}
for usb, ev, xk, wi, ma, code in entries:
    if code not in w3c_set: continue
    ev, xk, wi, ma = int(ev,16), int(xk,16), int(wi,16), int(ma,16)
    if ev: evdev.setdefault(ev, code)
    if xk: xkb.setdefault(xk, code)
    if wi: win.setdefault(wi, code)
    if ma != 0xffff: mac.setdefault(ma, code)
out = []
out.append('//! Physical keys, named by their W3C UI Events `KeyboardEvent.code` values, with tables')
out.append('//! from each platform\'s native key codes.')
out.append('//!')
out.append('//! Generated from Ghostty\'s `src/input/keycodes.zig`, itself based on Chromium\'s')
out.append('//! `dom_code_data.inc` (BSD-style license). Regenerate when bumping libghostty-vt.')
out.append('')
out.append('use libghostty_vt::key::Key;')
out.append('')
out.append('/// A physical key, independent of keyboard layout.')
out.append('#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]')
out.append('pub enum KeyCode {')
out.append('    #[default]')
for v in names:
    out.append(f'    {kc[v]},')
out.append('}')
out.append('')
out.append('impl KeyCode {')
out.append('    pub const ALL: &[KeyCode] = &[')
for v in names:
    out.append(f'        KeyCode::{kc[v]},')
out.append('    ];')
out.append('')
out.append('    /// The W3C `KeyboardEvent.code` name, e.g. `"KeyA"`.')
out.append('    pub const fn w3c(self) -> &\'static str {')
out.append('        match self {')
for v in names:
    out.append(f'            KeyCode::{kc[v]} => "{kc[v]}",')
out.append('        }')
out.append('    }')
out.append('')
out.append('    /// Parse a W3C `KeyboardEvent.code` name.')
out.append('    pub fn from_w3c(name: &str) -> Option<Self> {')
out.append('        Self::ALL.iter().copied().find(|code| code.w3c() == name)')
out.append('    }')
out.append('')
def table(fn, doc, typ, m):
    out.append(f'    /// {doc}')
    out.append(f'    pub fn {fn}(native: {typ}) -> Self {{')
    out.append(f'        const TABLE: &[({typ}, KeyCode)] = &[')
    for k in sorted(m):
        out.append(f'            ({k:#06x}, KeyCode::{m[k]}),')
    out.append('        ];')
    out.append('        TABLE')
    out.append('            .binary_search_by_key(&native, |&(code, _)| code)')
    out.append('            .map_or(KeyCode::Unidentified, |i| TABLE[i].1)')
    out.append('    }')
    out.append('')
table('from_macos', 'From a macOS virtual key code (`NSEvent.keyCode`, `kVK_*`).', 'u16', mac)
table('from_windows_scancode', 'From a Windows scan code (`0xe0`-prefixed for extended keys, e.g. `0xe048` for ArrowUp).', 'u16', win)
table('from_xkb', 'From an XKB key code (evdev code + 8), as GTK and Wayland report.', 'u32', xkb)
table('from_evdev', 'From a Linux evdev key code.', 'u32', evdev)
out[-1:] = []
out.append('}')
out.append('')
out.append('impl From<KeyCode> for Key {')
out.append('    fn from(code: KeyCode) -> Self {')
out.append('        match code {')
for v in names:
    out.append(f'            KeyCode::{kc[v]} => Key::{v},')
out.append('        }')
out.append('    }')
out.append('}')
open(sys.argv[3],'w').write('\n'.join(out)+'\n')
print(len(names), 'keys;', len(mac), 'mac', len(win), 'win', len(xkb), 'xkb', len(evdev), 'evdev')
