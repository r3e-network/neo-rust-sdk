#![doc = include_str!("../../docs/neo-x/README.md")]

/// Bridge operations between Neo N3 and Neo X
pub mod bridge;
/// EVM compatibility helpers for Neo X
pub mod evm;

pub use bridge::*;
pub use evm::*;
