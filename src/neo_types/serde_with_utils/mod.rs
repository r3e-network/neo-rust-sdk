//! Serde serialization/deserialization helpers for Neo types.
//!
//! This module provides custom serialization and deserialization functions for types
//! that require special handling when converting to/from JSON or other formats used
//! in the Neo blockchain protocol.
//!
//! # Overview
//!
//! The helpers in this module are designed to be used with serde's `serialize_with`
//! and `deserialize_with` attributes. They handle various Neo-specific types including:
//!
//! - **Hash types** (`H160`, `H256`): Ethereum-style hashes used for addresses and transaction IDs
//! - **Numeric types** (`U256`, `u32`, `u64`): Large integers with hex/decimal encoding
//! - **Byte arrays**: Hex-encoded byte vectors with `0x` prefix
//! - **Cryptographic keys**: Secp256r1 public and private keys
//! - **Script hashes**: Neo address representations
//! - **Witness scopes**: Transaction witness scopes
//! - **Collections**: Maps and vectors of the above types
//!
//! # Usage
//!
//! These helpers are typically used as field attributes on structs:
//!
//! ```rust,no_run
//! use neo3::neo_types::serde_with_utils::{serialize_h160, deserialize_h160};
//! use primitive_types::H160;
//! use serde::{Serialize, Deserialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Transaction {
//!     #[serde(serialize_with = "serialize_h160", deserialize_with = "deserialize_h160")]
//!     sender: H160,
//! }
//! ```
//!
//! # Helper Categories
//!
//! ## Hash Types
//! - [`serialize_h160`] / [`deserialize_h160`]: H160 hashes (addresses)
//! - [`serialize_h256`] / [`deserialize_h256`]: H256 hashes (transaction/block IDs)
//! - [`serialize_script_hash`] / [`deserialize_script_hash`]: Neo script hashes
//!
//! ## Numeric Types
//! - [`serialize_u256`] / [`deserialize_u256`]: 256-bit unsigned integers
//! - [`serialize_u64`] / [`deserialize_u64`]: 64-bit integers
//!
//! ## Byte Arrays
//! - [`serialize_bytes`] / [`deserialize_bytes`]: Hex-encoded byte vectors
//!
//! ## Cryptographic Keys
//! - [`serialize_public_key`] / [`deserialize_public_key`]: Secp256r1 public keys
//! - [`serialize_private_key`] / [`deserialize_private_key`]: Secp256r1 private keys
//!
//! ## Collections
//! - [`serialize_vec_h256`] / [`deserialize_vec_h256`]: Vectors of H256 hashes
//! - [`serialize_hash_map_h160_account`]: Maps with H160 keys

mod collections;
mod hashes;
mod keys;
mod primitives;

pub use collections::*;
pub use hashes::*;
pub use keys::*;
pub use primitives::*;

#[cfg(test)]
#[path = "tests.rs"]
mod test;
