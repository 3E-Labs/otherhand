//! Session permissions. A session can do only what is in its granted set.

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

bitflags! {
    #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub struct Perms: u32 {
        /// See the screen.
        const VIEW = 1;
        /// Send mouse and keyboard input.
        const INPUT = 1 << 1;
        /// Read and set the clipboard text.
        const CLIPBOARD_TEXT = 1 << 2;
        /// Send files into the host's inbox folder.
        const FILES_TO_HOST = 1 << 3;
        /// List and fetch files from the host's outbox folder.
        const FILES_FROM_HOST = 1 << 4;
    }
}

impl Perms {
    /// Everything the current version knows about.
    pub fn everything() -> Perms {
        Perms::all()
    }

    /// Parse a list like `view,input,clipboard`.
    pub fn parse_list(s: &str) -> anyhow::Result<Perms> {
        let mut p = Perms::empty();
        for part in s.split(',').map(str::trim).filter(|x| !x.is_empty()) {
            p |= match part {
                "view" => Perms::VIEW,
                "input" => Perms::INPUT,
                "clipboard" | "clipboard_text" => Perms::CLIPBOARD_TEXT,
                "files_to_host" | "files-in" => Perms::FILES_TO_HOST,
                "files_from_host" | "files-out" => Perms::FILES_FROM_HOST,
                "files" => Perms::FILES_TO_HOST | Perms::FILES_FROM_HOST,
                "all" => Perms::all(),
                "none" => Perms::empty(),
                other => anyhow::bail!("unknown permission: {other}"),
            };
        }
        Ok(p)
    }

    /// Human readable list.
    pub fn describe(self) -> String {
        let mut v = Vec::new();
        if self.contains(Perms::VIEW) {
            v.push("view");
        }
        if self.contains(Perms::INPUT) {
            v.push("input");
        }
        if self.contains(Perms::CLIPBOARD_TEXT) {
            v.push("clipboard");
        }
        if self.contains(Perms::FILES_TO_HOST) {
            v.push("files_to_host");
        }
        if self.contains(Perms::FILES_FROM_HOST) {
            v.push("files_from_host");
        }
        if v.is_empty() {
            "none".into()
        } else {
            v.join(",")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_describe_round_trip() {
        let p = Perms::parse_list("view, input,files").unwrap();
        assert_eq!(
            p,
            Perms::VIEW | Perms::INPUT | Perms::FILES_TO_HOST | Perms::FILES_FROM_HOST
        );
        assert_eq!(Perms::parse_list(&p.describe()).unwrap(), p);
        assert!(Perms::parse_list("root").is_err());
        assert_eq!(Perms::empty().describe(), "none");
    }
}
