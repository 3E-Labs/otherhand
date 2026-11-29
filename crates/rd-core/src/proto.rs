//! Messages on the wire. Our own format, not compatible with any other tool.

use crate::mesh::SignedRecord;
use crate::roster::{Roles, SignedRoster};
use crate::{Perms, PublicKey};
use serde::{Deserialize, Serialize};

/// One monitor on the host, in host desktop pixels.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub index: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// Mouse buttons, X11 numbering for the first three.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Controller to host, on the control stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum C2H {
    /// First message of every session.
    Hello {
        client_name: String,
        request: Perms,
        roster: Option<SignedRoster>,
    },
    /// Pointer position in pixels inside the selected monitor.
    PointerMove { x: i32, y: i32 },
    PointerButton { button: Button, down: bool },
    /// Scroll steps; positive y is down, positive x is right.
    Scroll { dx: i32, dy: i32 },
    /// An X11 keysym (also used as the portable key code on other systems).
    Key { keysym: u32, down: bool },
    /// Type a whole string (each character pressed and released).
    TypeText { text: String },
    ClipboardSet { text: String },
    ClipboardGet,
    SelectMonitor { index: u32 },
    RequestKeyframe,
    /// Start sending a file into the host's inbox.
    FileOffer { name: String, size: u64 },
    FileChunk { data: Vec<u8> },
    /// Ends the file; sha256 of the whole content.
    FileEnd { sha256: [u8; 32] },
    /// List the host's outbox.
    FileList,
    /// Fetch a file from the host's outbox.
    FileGet { name: String },
    Bye,
}

/// Host to controller, on the control stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum H2C {
    Welcome {
        session_id: u64,
        host_name: String,
        granted: Perms,
        monitors: Vec<Monitor>,
        /// Sent when the host's roster is newer than the controller's.
        roster: Option<SignedRoster>,
    },
    Denied { reason: String },
    ClipboardText { text: String },
    FileStored { name: String, size: u64 },
    FileListing { files: Vec<(String, u64)> },
    FileStart { name: String, size: u64 },
    FileChunk { data: Vec<u8> },
    FileEnd { sha256: [u8; 32] },
    /// A request failed; the session stays up.
    Failed { what: String, reason: String },
    /// The session is ending because of a rule; the reason says which.
    Closing { reason: String },
}

/// Messages on the join protocol (a new device joining a network with a join code).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Pair {
    /// SPAKE2 message (both sides send one).
    Spake { msg: Vec<u8> },
    /// Key confirmation (both sides send one).
    Confirm { mac: [u8; 32] },
    /// The joining device describes itself, with its own signed address record.
    DeviceInfo {
        name: String,
        roles: Roles,
        record: SignedRecord,
        mac: [u8; 32],
    },
    /// The network key's device sends the signed roster that now includes the joiner, and the
    /// address records it knows, so the joiner can reach every member at once.
    Adopt {
        owner: PublicKey,
        roster: SignedRoster,
        inviter_name: String,
        records: Vec<SignedRecord>,
        mac: [u8; 32],
    },
    /// The joining device showed the check words and its person said they match.
    /// Sent before the network key's device signs anything.
    Accept { mac: [u8; 32] },
    /// The joining device stored it.
    Done,
    /// Joining stopped.
    Abort { reason: String },
}

/// Members keeping each other up to date. Both sides send one and read one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Mesh {
    Sync {
        /// The sender's current signed roster.
        roster: Option<SignedRoster>,
        /// Signed address records the sender knows, its own included.
        records: Vec<SignedRecord>,
    },
}
