//! The submenus "New Tab with Profile" and "New Window with Profile" of the window menu
//! (platform independent, unit-tested): the command id of each item and the text of a
//! profile name. Window-menu commands come as `WM_SYSCOMMAND`, whose id must be below
//! 0xF000 with the four low bits zero.

/// What a profile item opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    Tab,
    Window,
}

/// "Manage profiles…": the Profiles page of the settings.
pub const MANAGE: usize = 0x0020;
const TAB: usize = 0x1000;
const WINDOW: usize = 0x2000;
/// The most profiles that a submenu lists.
pub const ITEMS: usize = 0x100;

/// The longest profile name that a menu shows in full.
const LABEL_CHARS: usize = 40;

/// The command id of profile item `index` of the submenu of `opens`; `None` after `ITEMS`.
pub fn command(opens: Opens, index: usize) -> Option<usize> {
    let base = match opens {
        Opens::Tab => TAB,
        Opens::Window => WINDOW,
    };
    (index < ITEMS).then_some(base + index * 16)
}

/// What a command id of [`command`] opens, and the index of its profile.
pub fn item(command: usize) -> Option<(Opens, usize)> {
    match command {
        TAB..WINDOW => Some((Opens::Tab, (command - TAB) / 16)),
        WINDOW..0x3000 => Some((Opens::Window, (command - WINDOW) / 16)),
        _ => None,
    }
}

/// A profile name as the text of a menu item: `&` doubled, because Windows reads one as the
/// mark of an access key, and a long name cut short.
pub fn label(name: &str) -> String {
    let short: String = if name.chars().count() > LABEL_CHARS {
        let start: String = name.chars().take(LABEL_CHARS - 1).collect();
        format!("{}…", start.trim_end())
    } else {
        name.to_owned()
    };
    short.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ids_are_window_menu_ids() {
        for opens in [Opens::Tab, Opens::Window] {
            for index in [0, 1, ITEMS - 1] {
                let id = command(opens, index).unwrap();
                assert_eq!(id & 0xF, 0, "the low bits are the system's");
                assert!(id < 0xF000);
                assert_ne!(id, MANAGE);
                assert_eq!(item(id), Some((opens, index)));
            }
            assert_eq!(command(opens, ITEMS), None);
        }
        assert_eq!(item(MANAGE), None);
        assert_eq!(item(0x0010), None, "Settings");
    }

    #[test]
    fn labels_show_the_name() {
        assert_eq!(label("work"), "work");
        assert_eq!(label("R&D"), "R&&D", "not an access key");
        assert_eq!(label("my_work"), "my_work");
        let long = "a".repeat(LABEL_CHARS + 5);
        let text = label(&long);
        assert_eq!(text.chars().count(), LABEL_CHARS);
        assert!(text.ends_with('…'), "{text}");
    }
}
