//! The parts of the Windows backend that are plain arithmetic and tables. They
//! are built on every OS so their tests run on Linux too.

use crate::keys;

// Windows virtual-key codes (WinUser.h).
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_CLEAR: u16 = 0x0C;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_PAUSE: u16 = 0x13;
pub const VK_CAPITAL: u16 = 0x14;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_SNAPSHOT: u16 = 0x2C;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;
pub const VK_APPS: u16 = 0x5D;
pub const VK_NUMPAD0: u16 = 0x60;
pub const VK_MULTIPLY: u16 = 0x6A;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SEPARATOR: u16 = 0x6C;
pub const VK_SUBTRACT: u16 = 0x6D;
pub const VK_DECIMAL: u16 = 0x6E;
pub const VK_DIVIDE: u16 = 0x6F;
pub const VK_F1: u16 = 0x70;
pub const VK_NUMLOCK: u16 = 0x90;
pub const VK_SCROLL: u16 = 0x91;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_RSHIFT: u16 = 0xA1;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_RMENU: u16 = 0xA5;

/// Keysyms for keys that are not characters, and their Windows key.
/// The flag says the key needs the "extended" bit (the second copy of a key,
/// or the navigation block).
const TABLE: &[(u32, u16, bool)] = &[
    (0xff08, VK_BACK, false),
    (0xff09, VK_TAB, false),
    (0xff0d, VK_RETURN, false),
    (0xff13, VK_PAUSE, false),
    (0xff14, VK_SCROLL, false),
    (0xff1b, VK_ESCAPE, false),
    (0xffff, VK_DELETE, true),
    (0xff50, VK_HOME, true),
    (0xff51, VK_LEFT, true),
    (0xff52, VK_UP, true),
    (0xff53, VK_RIGHT, true),
    (0xff54, VK_DOWN, true),
    (0xff55, VK_PRIOR, true),
    (0xff56, VK_NEXT, true),
    (0xff57, VK_END, true),
    (0xff61, VK_SNAPSHOT, true),
    (0xff63, VK_INSERT, true),
    (0xff67, VK_APPS, true),
    (0xff7f, VK_NUMLOCK, true),
    (0xff8d, VK_RETURN, true), // KP_Enter
    (0xff95, VK_HOME, false),  // keypad with Num Lock off
    (0xff96, VK_LEFT, false),
    (0xff97, VK_UP, false),
    (0xff98, VK_RIGHT, false),
    (0xff99, VK_DOWN, false),
    (0xff9a, VK_PRIOR, false),
    (0xff9b, VK_NEXT, false),
    (0xff9c, VK_END, false),
    (0xff9d, VK_CLEAR, false),
    (0xff9e, VK_INSERT, false),
    (0xff9f, VK_DELETE, false),
    (0xffaa, VK_MULTIPLY, false),
    (0xffab, VK_ADD, false),
    (0xffac, VK_SEPARATOR, false),
    (0xffad, VK_SUBTRACT, false),
    (0xffae, VK_DECIMAL, false),
    (0xffaf, VK_DIVIDE, true),
    (0xffe1, VK_LSHIFT, false),
    (0xffe2, VK_RSHIFT, false),
    (0xffe3, VK_LCONTROL, false),
    (0xffe4, VK_RCONTROL, true),
    (0xffe5, VK_CAPITAL, false),
    (0xffe9, VK_LMENU, false),
    (0xffea, VK_RMENU, true),
    (0xfe03, VK_RMENU, true), // ISO_Level3_Shift (AltGr)
    (0xffeb, VK_LWIN, true), // Super_L
    (0xffec, VK_RWIN, true), // Super_R
    (0xffe7, VK_LWIN, true), // Meta_L
    (0xffe8, VK_RWIN, true), // Meta_R
];

/// The Windows key for a keysym that is not a character.
pub fn keysym_to_vk(ks: u32) -> Option<(u16, bool)> {
    if (0xffb0..=0xffb9).contains(&ks) {
        return Some((VK_NUMPAD0 + (ks - 0xffb0) as u16, false));
    }
    if (0xffbe..=0xffd5).contains(&ks) {
        return Some((VK_F1 + (ks - 0xffbe) as u16, false));
    }
    TABLE.iter().find(|e| e.0 == ks).map(|e| (e.1, e.2))
}

/// The keysym for a Windows key that is not a character. `extended` is bit 24
/// of the key message; `scan` its scan code (to tell the two Shift keys apart).
pub fn vk_to_keysym(vk: u16, extended: bool, scan: u32) -> Option<u32> {
    if (VK_NUMPAD0..VK_NUMPAD0 + 10).contains(&vk) {
        return Some(0xffb0 + (vk - VK_NUMPAD0) as u32);
    }
    if (VK_F1..VK_F1 + 24).contains(&vk) {
        return Some(0xffbe + (vk - VK_F1) as u32);
    }
    Some(match vk {
        VK_SHIFT => {
            if scan == 0x36 { keys::SHIFT_R } else { keys::SHIFT_L }
        }
        VK_CONTROL => {
            if extended { 0xffe4 } else { 0xffe3 }
        }
        VK_MENU => {
            if extended { 0xffea } else { 0xffe9 }
        }
        VK_RETURN => {
            if extended { 0xff8d } else { keys::RETURN }
        }
        VK_SPACE => 0x20,
        _ => {
            // The navigation block reaches us as one key whatever Num Lock says;
            // send the plain keysym so the host gets the navigation key.
            return TABLE.iter().find(|e| e.1 == vk && (e.2 || !is_nav(vk))).map(|e| e.0);
        }
    })
}

fn is_nav(vk: u16) -> bool {
    matches!(vk, VK_HOME | VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_PRIOR | VK_NEXT | VK_END | VK_INSERT | VK_DELETE)
}

/// The character a keysym stands for, if it is one.
pub fn keysym_to_char(ks: u32) -> Option<char> {
    match ks {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(ks),
        0x0100_0000..=0x0110_ffff => char::from_u32(ks - 0x0100_0000),
        _ => None,
    }
}

/// A desktop x (or y) to the 0..=65535 range SendInput uses for absolute moves
/// over the whole virtual desktop.
pub fn abs_coord(v: i32, origin: i32, size: i32) -> i32 {
    let span = (size - 1).max(1) as i64;
    (((v - origin) as i64 * 65535 + span / 2) / span).clamp(0, 65535) as i32
}

/// Copy a picture with row padding (`pitch` bytes per row) into tight BGRA
/// rows with alpha set to 255.
pub fn copy_rows(src: &[u8], pitch: usize, width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let start = y * pitch;
        out.extend_from_slice(&src[start..start + row]);
    }
    for px in out.chunks_exact_mut(4) {
        px[3] = 255;
    }
    out
}

/// What to do with a frame Desktop Duplication just handed over, when there is
/// no earlier picture to fall back on. A frame whose `LastPresentTime` is 0 only
/// carries pointer or metadata updates: the desktop image in it has not been
/// filled in yet, and reads back all black until something on the screen is
/// presented. Such a frame must not be shown as a picture.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FirstFrame {
    /// A real picture: use it.
    Use,
    /// No picture in it yet: release it and ask again.
    WaitMore,
    /// Waited long enough on a screen that is not presenting: use GDI instead.
    GiveUp,
}

pub fn first_frame(last_present_time: i64, waited_ms: u64, limit_ms: u64) -> FirstFrame {
    if last_present_time != 0 {
        FirstFrame::Use
    } else if waited_ms < limit_ms {
        FirstFrame::WaitMore
    } else {
        FirstFrame::GiveUp
    }
}

/// Quote one argument for a Windows command line, as the C runtime and
/// `CommandLineToArgvW` read it back.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return arg.to_string();
    }
    let mut out = String::from('"');
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// A whole command line from its parts.
pub fn command_line(parts: &[&str]) -> String {
    parts.iter().map(|p| quote_arg(p)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_with_no_picture_is_never_the_first_picture() {
        assert_eq!(first_frame(123456, 0, 1500), FirstFrame::Use);
        assert_eq!(first_frame(0, 0, 1500), FirstFrame::WaitMore);
        assert_eq!(first_frame(0, 1499, 1500), FirstFrame::WaitMore);
        assert_eq!(first_frame(0, 1500, 1500), FirstFrame::GiveUp);
        assert_eq!(first_frame(5, 9999, 1500), FirstFrame::Use);
    }

    #[test]
    fn named_keys_round_trip() {
        assert_eq!(keysym_to_vk(keys::RETURN), Some((VK_RETURN, false)));
        assert_eq!(keysym_to_vk(0xff8d), Some((VK_RETURN, true)));
        assert_eq!(keysym_to_vk(0xffbe), Some((VK_F1, false)));
        assert_eq!(keysym_to_vk(0xffd5), Some((VK_F1 + 23, false)));
        assert_eq!(keysym_to_vk(0xffb7), Some((VK_NUMPAD0 + 7, false)));
        assert_eq!(keysym_to_vk(0xff51), Some((VK_LEFT, true)));
        assert_eq!(keysym_to_vk(0x61), None, "characters go through the layout, not this table");

        assert_eq!(vk_to_keysym(VK_SHIFT, false, 0x2a), Some(keys::SHIFT_L));
        assert_eq!(vk_to_keysym(VK_SHIFT, false, 0x36), Some(keys::SHIFT_R));
        assert_eq!(vk_to_keysym(VK_CONTROL, true, 0), Some(0xffe4));
        assert_eq!(vk_to_keysym(VK_MENU, false, 0), Some(0xffe9));
        assert_eq!(vk_to_keysym(VK_RETURN, true, 0), Some(0xff8d));
        assert_eq!(vk_to_keysym(VK_LEFT, true, 0), Some(0xff51));
        assert_eq!(vk_to_keysym(VK_LEFT, false, 0), Some(0xff51));
        assert_eq!(vk_to_keysym(VK_DELETE, false, 0), Some(0xffff));
        assert_eq!(vk_to_keysym(VK_F1 + 4, false, 0), Some(0xffc2));
        assert_eq!(vk_to_keysym(VK_LWIN, true, 0), Some(0xffeb));
        assert_eq!(keysym_to_vk(0xffe7), Some((VK_LWIN, true)));
        assert_eq!(vk_to_keysym(0x41, false, 0), None, "letters go through the layout");

        // Every key the viewer can send, the host can press.
        for &(ks, vk, ext) in TABLE {
            let back = vk_to_keysym(vk, ext, 0);
            if let Some(b) = back {
                assert!(keysym_to_vk(b).is_some(), "{ks:#x} -> {vk:#x} -> {b:#x}");
            }
        }
    }

    #[test]
    fn characters() {
        assert_eq!(keysym_to_char(0x61), Some('a'));
        assert_eq!(keysym_to_char(0xe9), Some('é'));
        assert_eq!(keysym_to_char(0x0100_20ac), Some('€'));
        assert_eq!(keysym_to_char(0xff0d), None);
        assert_eq!(keysym_to_char(keys::char_to_keysym('ß')), Some('ß'));
        assert_eq!(keysym_to_char(keys::char_to_keysym('日')), Some('日'));
    }

    #[test]
    fn absolute_coordinates() {
        assert_eq!(abs_coord(0, 0, 1920), 0);
        assert_eq!(abs_coord(1919, 0, 1920), 65535);
        assert_eq!(abs_coord(-1920, -1920, 3840), 0);
        assert_eq!(abs_coord(1919, -1920, 3840), 65535);
        assert_eq!(abs_coord(5000, 0, 1920), 65535);
        let mid = abs_coord(960, 0, 1921);
        assert!((32760..=32775).contains(&mid), "{mid}");
    }

    #[test]
    fn rows_without_padding() {
        // 2x2 picture, rows padded to 12 bytes, alpha 0 in the source.
        let src = [1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 9, 9, 7, 8, 9, 0, 10, 11, 12, 0, 9, 9, 9, 9];
        assert_eq!(copy_rows(&src, 12, 2, 2), vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
    }

    #[test]
    fn command_line_quoting() {
        assert_eq!(quote_arg("host"), "host");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg(r"C:\Program Files\otherhand\otherhand.exe"), r#""C:\Program Files\otherhand\otherhand.exe""#);
        assert_eq!(quote_arg(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(command_line(&[r"C:\x y\f.exe", "--home", r"C:\ProgramData\otherhand", "host"]), r#""C:\x y\f.exe" --home C:\ProgramData\otherhand host"#);
    }
}
