//! Keys travel as X11 keysyms, a stable public numbering that covers every
//! character (Unicode keysyms are 0x01000000 + code point).

pub const RETURN: u32 = 0xff0d;
pub const TAB: u32 = 0xff09;
pub const BACKSPACE: u32 = 0xff08;
pub const ESCAPE: u32 = 0xff1b;
pub const SHIFT_L: u32 = 0xffe1;
pub const SHIFT_R: u32 = 0xffe2;

pub fn char_to_keysym(c: char) -> u32 {
    match c {
        '\n' | '\r' => RETURN,
        '\t' => TAB,
        '\u{8}' => BACKSPACE,
        c if (' '..='~').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}

/// Names accepted on the command line, for scripted input.
pub fn named(name: &str) -> Option<u32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "return" | "enter" => RETURN,
        "tab" => TAB,
        "backspace" => BACKSPACE,
        "escape" | "esc" => ESCAPE,
        "space" => 0x20,
        "shift" => SHIFT_L,
        "ctrl" | "control" => 0xffe3,
        "alt" => 0xffe9,
        "super" | "win" | "cmd" => 0xffeb,
        "delete" | "del" => 0xffff,
        "home" => 0xff50,
        "end" => 0xff57,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        n if n.len() >= 2 && n.starts_with('f') => {
            let k: u32 = n[1..].parse().ok()?;
            if (1..=24).contains(&k) { 0xffbe + k - 1 } else { return None }
        }
        n if n.chars().count() == 1 => char_to_keysym(n.chars().next()?),
        n if n.starts_with("0x") => u32::from_str_radix(&n[2..], 16).ok()?,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping() {
        assert_eq!(char_to_keysym('a'), 0x61);
        assert_eq!(char_to_keysym('é'), 0xe9);
        assert_eq!(char_to_keysym('€'), 0x0100_20ac);
        assert_eq!(named("F1"), Some(0xffbe));
        assert_eq!(named("enter"), Some(RETURN));
        assert_eq!(named("0x61"), Some(0x61));
        assert_eq!(named("nope"), None);
    }
}
