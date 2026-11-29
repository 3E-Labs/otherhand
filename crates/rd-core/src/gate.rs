//! The one place where the host decides whether a message is allowed.
//!
//! Every message type maps to exactly one permission in `required`. The match is
//! exhaustive, so a new message type does not compile until someone decides its
//! permission. A message outside the grant ends the session.

use crate::Perms;
use crate::proto::C2H;

/// What a message needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Only valid as the first message.
    Handshake,
    /// Always allowed once the session is open.
    Nothing,
    /// Needs this permission.
    Perm(Perms),
}

/// The permission each message type needs. Keep this exhaustive (no `_ =>`).
pub fn required(msg: &C2H) -> Need {
    match msg {
        C2H::Hello { .. } => Need::Handshake,
        C2H::Bye => Need::Nothing,
        C2H::SelectMonitor { .. } | C2H::RequestKeyframe => Need::Perm(Perms::VIEW),
        C2H::PointerMove { .. }
        | C2H::PointerButton { .. }
        | C2H::Scroll { .. }
        | C2H::Key { .. }
        | C2H::TypeText { .. } => Need::Perm(Perms::INPUT),
        C2H::ClipboardSet { .. } | C2H::ClipboardGet => Need::Perm(Perms::CLIPBOARD_TEXT),
        C2H::FileOffer { .. } | C2H::FileChunk { .. } | C2H::FileEnd { .. } => {
            Need::Perm(Perms::FILES_TO_HOST)
        }
        C2H::FileList | C2H::FileGet { .. } => Need::Perm(Perms::FILES_FROM_HOST),
    }
}

/// Short name of a message type for the audit log (never its content).
pub fn kind(msg: &C2H) -> &'static str {
    match msg {
        C2H::Hello { .. } => "hello",
        C2H::PointerMove { .. } => "pointer_move",
        C2H::PointerButton { .. } => "pointer_button",
        C2H::Scroll { .. } => "scroll",
        C2H::Key { .. } => "key",
        C2H::TypeText { .. } => "type_text",
        C2H::ClipboardSet { .. } => "clipboard_set",
        C2H::ClipboardGet => "clipboard_get",
        C2H::SelectMonitor { .. } => "select_monitor",
        C2H::RequestKeyframe => "request_keyframe",
        C2H::FileOffer { .. } => "file_offer",
        C2H::FileChunk { .. } => "file_chunk",
        C2H::FileEnd { .. } => "file_end",
        C2H::FileList => "file_list",
        C2H::FileGet { .. } => "file_get",
        C2H::Bye => "bye",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub kind: &'static str,
    pub reason: String,
}

/// The session's gate. Created with the granted permissions after the handshake.
#[derive(Debug, Clone)]
pub struct Gate {
    granted: Perms,
}

impl Gate {
    pub fn new(granted: Perms) -> Gate {
        Gate { granted }
    }

    pub fn granted(&self) -> Perms {
        self.granted
    }

    /// Check a message that arrived after the handshake.
    pub fn check(&self, msg: &C2H) -> Result<(), Violation> {
        match required(msg) {
            Need::Nothing => Ok(()),
            Need::Handshake => Err(Violation {
                kind: kind(msg),
                reason: "handshake message after the session started".into(),
            }),
            Need::Perm(p) if self.granted.contains(p) => Ok(()),
            Need::Perm(p) => Err(Violation {
                kind: kind(msg),
                reason: format!("needs {} which this session does not have", p.describe()),
            }),
        }
    }
}

/// The permissions a session gets: what was asked, capped by the roster entry
/// and by the host's own limit.
pub fn grant(requested: Perms, roster_max: Perms, host_max: Perms) -> Perms {
    requested & roster_max & host_max
}

/// One sample of every message type, used by tests to walk the whole table.
pub fn samples() -> Vec<C2H> {
    use crate::proto::Button;
    vec![
        C2H::Hello {
            client_name: "x".into(),
            request: Perms::all(),
            roster: None,
        },
        C2H::PointerMove { x: 1, y: 2 },
        C2H::PointerButton {
            button: Button::Left,
            down: true,
        },
        C2H::Scroll { dx: 0, dy: 1 },
        C2H::Key {
            keysym: 0x61,
            down: true,
        },
        C2H::TypeText { text: "a".into() },
        C2H::ClipboardSet { text: "a".into() },
        C2H::ClipboardGet,
        C2H::SelectMonitor { index: 0 },
        C2H::RequestKeyframe,
        C2H::FileOffer {
            name: "a".into(),
            size: 1,
        },
        C2H::FileChunk { data: vec![1] },
        C2H::FileEnd { sha256: [0; 32] },
        C2H::FileList,
        C2H::FileGet { name: "a".into() },
        C2H::Bye,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn samples_cover_every_message_type() {
        let kinds: HashSet<_> = samples().iter().map(kind).collect();
        // If a variant is added, `kind` and `required` stop compiling until it is
        // handled, and this count must be raised along with `samples`.
        assert_eq!(kinds.len(), 16);
        assert_eq!(samples().len(), 16);
    }

    #[test]
    fn every_message_under_every_grant() {
        // 2^5 grants x every message type.
        for bits in 0..=Perms::all().bits() {
            let granted = Perms::from_bits_truncate(bits);
            let gate = Gate::new(granted);
            for msg in samples() {
                let allowed = gate.check(&msg).is_ok();
                let expected = match required(&msg) {
                    Need::Handshake => false,
                    Need::Nothing => true,
                    Need::Perm(p) => granted.contains(p),
                };
                assert_eq!(allowed, expected, "{} under {}", kind(&msg), granted.describe());
            }
        }
    }

    #[test]
    fn file_transfer_grant_cannot_inject_input_or_view() {
        // The RustDesk CVE-2026-58056 pattern: a file-only session sends input.
        let gate = Gate::new(Perms::FILES_TO_HOST);
        assert!(gate.check(&C2H::PointerMove { x: 0, y: 0 }).is_err());
        assert!(gate.check(&C2H::Key { keysym: 1, down: true }).is_err());
        assert!(gate.check(&C2H::RequestKeyframe).is_err());
        assert!(gate.check(&C2H::FileGet { name: "x".into() }).is_err());
        assert!(gate.check(&C2H::FileOffer { name: "x".into(), size: 1 }).is_ok());
    }

    #[test]
    fn grant_is_the_overlap() {
        let g = grant(Perms::all(), Perms::VIEW | Perms::INPUT, Perms::VIEW);
        assert_eq!(g, Perms::VIEW);
    }
}
