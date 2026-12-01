//! The product name lives here and in `crates/rd-app/Cargo.toml` (`[[bin]] name`) and
//! `crates/rd-gui/Cargo.toml`. Up to 0.2.0-dev the program was called "farhand"; that name
//! is kept only as `LEGACY_NAME`, so an old config folder can be carried over.

#[macro_export]
macro_rules! app_name {
    () => {
        "otherhand"
    };
}

/// Product name, used for the config folder, messages and protocol names.
pub const APP_NAME: &str = app_name!();

/// Protocol name for pairing a new device.
pub const ALPN_PAIR: &[u8] = concat!(app_name!(), "/pair/1").as_bytes();

/// Protocol name for joining a network with an invite code.
pub const ALPN_JOIN: &[u8] = concat!(app_name!(), "/join/1").as_bytes();

/// Protocol name for the members of a network keeping each other up to date
/// (roster, addresses, who is online).
pub const ALPN_MESH: &[u8] = concat!(app_name!(), "/mesh/1").as_bytes();

/// Protocol name for a remote session.
pub const ALPN_SESSION: &[u8] = concat!(app_name!(), "/session/1").as_bytes();

/// Prefix of a join code (what the first device shows, what a new device enters).
pub const JOIN_PREFIX: &str = concat!(app_name!(), "-join-1:");

/// What this program was called before it was `otherhand`: the name of its old config folders.
pub const LEGACY_NAME: &str = "farhand";

/// The same name as a macro, for `concat!`: the signed texts and the key backup of a network made
/// before the rename start with it, and still have to verify (see `roster::SignedRoster::open`).
#[macro_export]
macro_rules! legacy_name {
    () => {
        "farhand"
    };
}

/// Environment variable that overrides the config folder.
pub const HOME_ENV: &str = "OTHERHAND_HOME";

/// Prefix of a pairing invite string.
pub const INVITE_PREFIX: &str = concat!(app_name!(), "-invite-1:");

/// Default UDP port a host listens on, so saved addresses stay valid.
pub const DEFAULT_PORT: u16 = 47110;
