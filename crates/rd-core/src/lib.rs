//! Core of the remote desktop app: everything that decides who may connect and
//! what a session may do. No networking and no OS screen code lives here, so all
//! of it can be tested on any machine.

pub mod audit;
pub mod files;
pub mod frame;
pub mod gate;
pub mod keybackup;
pub mod mesh;
pub mod names;
pub mod perms;
pub mod proto;
pub mod roster;
pub mod store;
pub mod wire;
pub mod words;

pub use iroh_base::{PublicKey, SecretKey, Signature};
pub use perms::Perms;

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Fill a buffer with random bytes from the OS.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("OS random source");
    b
}
