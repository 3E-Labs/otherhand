//! Connections between the members of a network.
//!
//! Every connection is QUIC through `iroh`, authenticated by the device keys
//! themselves: the peer's id is its public key, so there is nothing a server
//! could swap. Where a device can be found comes from the members themselves (signed
//! address records, Tailscale addresses) and from the network's own relay. n0's public relays
//! and lookup are not used.

pub mod ctrl;
pub mod endpoint;
pub mod host;
pub mod join;
pub mod mesh;
pub mod relay;

pub use endpoint::NetOptions;
