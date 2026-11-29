//! Mac key numbers for injected keys. Portable code (no Apple APIs) so the tables are tested on
//! any OS; `mac/` uses it.
//!
//! Keys arrive as X11 keysyms. A printable character is normally typed as that character
//! (layout-independent). While Command or Control is held the physical key is pressed instead
//! (US positions), so shortcuts such as Cmd+C work. Windows-style Ctrl is Command on the Mac
//! (and Mac's Control travels as Control_R), the same pairing the Mac viewer uses when it sends.

/// CGEventFlags bits.
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_OPTION: u64 = 0x0008_0000;
pub const FLAG_COMMAND: u64 = 0x0010_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// A modifier key: its Mac key code and the flag it sets while held.
    Modifier { code: u16, flag: u64 },
    /// A key with a fixed Mac key code (Return, arrows, F-keys, ...).
    Code(u16),
    /// A character to type.
    Char(char),
}

pub fn keysym_action(sym: u32) -> Option<KeyAction> {
    use KeyAction::*;
    Some(match sym {
        0xffe1 => Modifier { code: 56, flag: FLAG_SHIFT },
        0xffe2 => Modifier { code: 60, flag: FLAG_SHIFT },
        // Windows-style Ctrl (and the Windows key) act as Command on the Mac.
        0xffe3 | 0xffeb => Modifier { code: 55, flag: FLAG_COMMAND },
        0xffec => Modifier { code: 54, flag: FLAG_COMMAND },
        // The Mac viewer sends its Control key as Control_R.
        0xffe4 => Modifier { code: 62, flag: FLAG_CONTROL },
        0xffe9 | 0xffe7 | 0xffe8 => Modifier { code: 58, flag: FLAG_OPTION },
        0xffea => Modifier { code: 61, flag: FLAG_OPTION },
        0xffe5 | 0xffe6 => return None, // Caps Lock and its friends: not injected
        0xff0d | 0xff8d => Code(36),
        0xff09 => Code(48),
        0xff08 => Code(51),
        0xff1b => Code(53),
        0xffff => Code(117),
        0xff50 => Code(115),
        0xff57 => Code(119),
        0xff55 => Code(116),
        0xff56 => Code(121),
        0xff51 => Code(123),
        0xff53 => Code(124),
        0xff54 => Code(125),
        0xff52 => Code(126),
        0xffbe..=0xffc9 => Code([122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][(sym - 0xffbe) as usize]),
        0xffca => Code(105),
        0xffcb => Code(107),
        0xffcc => Code(113),
        s if (0x20..=0x7e).contains(&s) || (0xa0..=0xff).contains(&s) => Char(char::from_u32(s)?),
        s if (0x0100_0000..0x0111_0000).contains(&s) => Char(char::from_u32(s - 0x0100_0000)?),
        _ => return None,
    })
}

/// US-layout key code for an ASCII character (either case), for shortcuts.
pub fn ascii_keycode(c: char) -> Option<u16> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a' => 0, 's' => 1, 'd' => 2, 'f' => 3, 'h' => 4, 'g' => 5, 'z' => 6, 'x' => 7, 'c' => 8, 'v' => 9,
        'b' => 11, 'q' => 12, 'w' => 13, 'e' => 14, 'r' => 15, 'y' => 16, 't' => 17,
        '1' | '!' => 18, '2' | '@' => 19, '3' | '#' => 20, '4' | '$' => 21, '6' | '^' => 22, '5' | '%' => 23,
        '=' | '+' => 24, '9' | '(' => 25, '7' | '&' => 26, '-' | '_' => 27, '8' | '*' => 28, '0' | ')' => 29,
        ']' | '}' => 30, 'o' => 31, 'u' => 32, '[' | '{' => 33, 'i' => 34, 'p' => 35,
        'l' => 37, 'j' => 38, '\'' | '"' => 39, 'k' => 40, ';' | ':' => 41, '\\' | '|' => 42,
        ',' | '<' => 43, '/' | '?' => 44, 'n' => 45, 'm' => 46, '.' | '>' => 47, ' ' => 49, '`' | '~' => 50,
        _ => return None,
    })
}

/// Flag bits for the modifiers held, given the set of held modifier key codes' flags.
pub fn primary_held(flags: u64) -> bool {
    flags & (FLAG_COMMAND | FLAG_CONTROL) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_pair_like_the_mac_viewer_sends() {
        assert_eq!(keysym_action(0xffe3), Some(KeyAction::Modifier { code: 55, flag: FLAG_COMMAND }));
        assert_eq!(keysym_action(0xffe4), Some(KeyAction::Modifier { code: 62, flag: FLAG_CONTROL }));
        assert_eq!(keysym_action(0xffe9), Some(KeyAction::Modifier { code: 58, flag: FLAG_OPTION }));
        assert_eq!(keysym_action(0xffe1), Some(KeyAction::Modifier { code: 56, flag: FLAG_SHIFT }));
    }

    #[test]
    fn specials_and_chars() {
        assert_eq!(keysym_action(0xff0d), Some(KeyAction::Code(36)));
        assert_eq!(keysym_action(0xff08), Some(KeyAction::Code(51)));
        assert_eq!(keysym_action(0xff51), Some(KeyAction::Code(123)));
        assert_eq!(keysym_action(0xffbe), Some(KeyAction::Code(122))); // F1
        assert_eq!(keysym_action(0xffc9), Some(KeyAction::Code(111))); // F12
        assert_eq!(keysym_action(0x61), Some(KeyAction::Char('a')));
        assert_eq!(keysym_action(0xe9), Some(KeyAction::Char('é')));
        assert_eq!(keysym_action(0x0100_20ac), Some(KeyAction::Char('€')));
        assert_eq!(keysym_action(0xffe5), None);
        assert_eq!(keysym_action(0x1234_5678), None);
    }

    #[test]
    fn shortcut_codes() {
        assert_eq!(ascii_keycode('c'), Some(8));
        assert_eq!(ascii_keycode('C'), Some(8));
        assert_eq!(ascii_keycode('v'), Some(9));
        assert_eq!(ascii_keycode('a'), Some(0));
        assert_eq!(ascii_keycode(' '), Some(49));
        assert_eq!(ascii_keycode('é'), None);
        assert!(primary_held(FLAG_COMMAND));
        assert!(!primary_held(FLAG_SHIFT | FLAG_OPTION));
    }
}
