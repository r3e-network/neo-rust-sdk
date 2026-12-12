//! Network and runtime configuration for the Neo N3 SDK.
//!
//! [`NeoConfig`] contains offline presets and the process-wide defaults.
//! [`Neo::builder`](crate::sdk::Neo::builder) verifies built-in networks
//! against the connected node. It keeps the node's network magic and
//! transaction validity limit on the client, leaving global defaults alone.
//! Use [`NeoBuilder::expected_network_magic`](crate::sdk::NeoBuilder::expected_network_magic)
//! to require a particular chain for a custom RPC endpoint.
//!
//! ## What's here
//!
//! - [`NeoConfig`] — runtime mutable configuration (network magic, block
//!   interval, validators, NNS resolver address, etc.).
//! - [`NeoConstants`] — compile-time protocol constants (seed nodes, well-
//!   known contract hashes, gas constants, …).
//! - [`TestConstants`] — fixtures used by SDK tests and quick demos; not
//!   intended for production code paths.

pub use config::*;
pub use constant::*;
pub use test_properties::*;

mod config;
mod constant;
mod test_properties;
