//! Key tables that are plain data, so their tests run on every OS.

use egui::Key;

/// Remote keysyms for modifier keys. The Command key acts as Control on the
/// remote computer, so Cmd+C copies and Cmd+V pastes there too (the remote is
/// Windows or Linux; a Mac remote is not reachable from this app yet).
pub const KS_SHIFT: u32 = 0xffe1;
pub const KS_CONTROL: u32 = 0xffe3;
pub const KS_CONTROL_R: u32 = 0xffe4;
pub const KS_ALT: u32 = 0xffe9;
pub const KS_CAPS: u32 = 0xffe5;

/// macOS virtual key code (layout independent) to the keysym of keys that are
/// not characters, and the egui key for the app's own screens.
pub fn mac_special(code: u16) -> Option<(u32, Option<Key>)> {
    Some(match code {
        36 => (0xff0d, Some(Key::Enter)),
        76 => (0xff8d, Some(Key::Enter)),
        48 => (0xff09, Some(Key::Tab)),
        51 => (0xff08, Some(Key::Backspace)),
        53 => (0xff1b, Some(Key::Escape)),
        117 => (0xffff, Some(Key::Delete)),
        115 => (0xff50, Some(Key::Home)),
        119 => (0xff57, Some(Key::End)),
        116 => (0xff55, Some(Key::PageUp)),
        121 => (0xff56, Some(Key::PageDown)),
        123 => (0xff51, Some(Key::ArrowLeft)),
        124 => (0xff53, Some(Key::ArrowRight)),
        125 => (0xff54, Some(Key::ArrowDown)),
        126 => (0xff52, Some(Key::ArrowUp)),
        114 => (0xff63, Some(Key::Insert)), // Help key
        122 => (0xffbe, Some(Key::F1)),
        120 => (0xffbf, Some(Key::F2)),
        99 => (0xffc0, Some(Key::F3)),
        118 => (0xffc1, Some(Key::F4)),
        96 => (0xffc2, Some(Key::F5)),
        97 => (0xffc3, Some(Key::F6)),
        98 => (0xffc4, Some(Key::F7)),
        100 => (0xffc5, Some(Key::F8)),
        101 => (0xffc6, Some(Key::F9)),
        109 => (0xffc7, Some(Key::F10)),
        103 => (0xffc8, Some(Key::F11)),
        111 => (0xffc9, Some(Key::F12)),
        _ => return None,
    })
}

/// The egui key for a typed character (letters, digits), for shortcuts like Ctrl+A.
pub fn egui_key_for_char(c: char) -> Option<Key> {
    Key::from_name(&c.to_ascii_uppercase().to_string())
}

/// Windows virtual key to the egui key, for the app's own screens.
pub fn egui_key_for_vk(vk: u16) -> Option<Key> {
    Some(match vk {
        0x0D => Key::Enter,
        0x09 => Key::Tab,
        0x08 => Key::Backspace,
        0x1B => Key::Escape,
        0x2E => Key::Delete,
        0x24 => Key::Home,
        0x23 => Key::End,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x25 => Key::ArrowLeft,
        0x27 => Key::ArrowRight,
        0x28 => Key::ArrowDown,
        0x26 => Key::ArrowUp,
        0x2D => Key::Insert,
        0x20 => Key::Space,
        0x30..=0x39 => return Key::from_name(&((vk as u8 - 0x30 + b'0') as char).to_string()),
        0x41..=0x5A => return Key::from_name(&((vk as u8) as char).to_string()),
        _ => return None,
    })
}

/// True for the private-use characters the Mac puts in `characters` for arrow
/// and function keys: they are keys, not text.
pub fn is_mac_function_char(c: char) -> bool {
    ('\u{f700}'..='\u{f8ff}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_arrows_and_return() {
        assert_eq!(mac_special(36), Some((0xff0d, Some(Key::Enter))));
        assert_eq!(mac_special(126).unwrap().0, 0xff52);
        assert_eq!(mac_special(122).unwrap().0, 0xffbe);
        assert_eq!(mac_special(0), None); // the A key is a character
    }

    #[test]
    fn char_keys() {
        assert_eq!(egui_key_for_char('v'), Some(Key::V));
        assert_eq!(egui_key_for_char('7'), Some(Key::Num7));
        assert_eq!(egui_key_for_vk(0x41), Some(Key::A));
        assert_eq!(egui_key_for_vk(0x35), Some(Key::Num5));
        assert!(is_mac_function_char('\u{f700}'));
        assert!(!is_mac_function_char('a'));
    }
}
