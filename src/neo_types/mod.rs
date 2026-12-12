#![allow(clippy::items_after_test_module)]

//! # Neo Types (v1.0.9)
//!
//! Core data types for the Neo N3 blockchain.
//!
//! ## Overview
//!
//! The neo_types module provides fundamental data types and structures for working with
//! the Neo N3 blockchain. It includes:
//!
//! - Address and ScriptHash types for identifying accounts and contracts
//! - Contract-related types (parameters, manifests, NEF files)
//! - Neo Name Service (NNS) types
//! - Numeric types with blockchain-specific operations
//! - Serialization and deserialization utilities
//! - Stack item representations for VM operations
//! - Blockchain-specific enumerations (OpCode, VmState)
//!
//! This module forms the type foundation for the entire SDK, providing the core data structures
//! that represent Neo N3 blockchain concepts.
//!
//! ## Examples
//!
//! ### Working with Neo N3 addresses and script hashes
//!
//! ```rust,no_run
//! use neo3::prelude::*;
//! use std::str::FromStr;
//!
//! // Create a script hash from a string
//! let script_hash = ScriptHash::from_str("0xd2a4cff31913016155e38e474a2c06d08be276cf").unwrap();
//! println!("Script hash: {}", script_hash);
//!
//! // Convert between address and script hash
//! let address = script_hash.to_address();
//! println!("Address: {}", address);
//!
//! let recovered_hash = ScriptHash::from_str(&address).unwrap();
//! assert_eq!(script_hash, recovered_hash);
//! ```
//!
//! ### Working with contract parameters
//!
//! ```rust,no_run
//! use neo3::prelude::*;
//!
//! // Create different types of contract parameters
//! let string_param = ContractParameter::string("Hello, Neo!".to_string());
//! let integer_param = ContractParameter::integer(42.into());
//! let bool_param = ContractParameter::bool(true);
//!
//! // Create a parameter array for a contract invocation
//! let params = vec![string_param, integer_param, bool_param];
//! ```
//!
//! ### Working with stack items
//!
//! ```rust
//! use neo3::neo_types::{StackItem, StackValueExt};
//!
//! // Create stack items of various types
//! let int_item = StackItem::Integer(123);
//! let bool_item = StackItem::Boolean(true);
//! let bytes_item = StackItem::ByteString(b"Neo".to_vec());
//!
//! // Access values from stack items
//! assert_eq!(int_item.as_int(), Some(123));
//! assert_eq!(bool_item.as_bool(), Some(true));
//! assert_eq!(bytes_item.as_string(), Some("Neo".to_string()));
//! ```

use base64::{Engine, engine::general_purpose};
// Note: tracing macros should be imported directly where needed, not re-exported.
use primitive_types::H256;
use serde::{Deserialize, Serialize};

// Re-export everything from these modules
pub use address::*;
pub use address_or_scripthash::*;
pub use contract::*;
pub use error::*;
pub use nns::*;
// `OpCode` is the canonical node opcode table re-exported from `neo3_vm` —
// the SDK does not maintain its own opcode definitions.
pub use neo3_vm::OpCode;
pub mod script_hash;
pub use neo3_primitives::Hardfork;
pub use script_hash::{
	ScriptHash, ScriptHashExtension, h256_from_uint256, script_hash_from_uint160,
	uint160_from_script_hash, uint256_from_h256,
};
pub use serde_with_utils::*;
pub use stack_item::*;
pub use syncing::*;
pub use tx_pool::*;
pub use util::*;
pub use whitelisted_contract::*;

// Make modules public for direct access
pub mod contract;
pub mod error;
pub mod nns;
pub mod serde_value;
pub mod serde_with_utils;
pub mod whitelisted_contract;

mod address;
mod address_or_scripthash;
pub mod block;
mod stack_item;
mod string;
mod syncing;
mod tx_pool;
mod util;
mod vm_state_helpers;

pub type Byte = u8;
pub type Bytes = Vec<u8>;
pub type TxHash = H256;

pub trait ExternBase64 {
	fn to_base64(&self) -> String;
}

impl ExternBase64 for String {
	fn to_base64(&self) -> String {
		general_purpose::STANDARD.encode(self.as_bytes())
	}
}

// ScryptParams
// Custom serde: JSON "n" field holds the actual N value (2^log_n) per NEP-6.
// Internally we store log_n since the Rust scrypt crate expects it.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ScryptParamsDef {
	pub log_n: u8,
	pub r: u32,
	pub p: u32,
}

impl Serialize for ScryptParamsDef {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		use serde::ser::SerializeStruct;
		let n = 1u64.checked_shl(self.log_n as u32).ok_or_else(|| {
			serde::ser::Error::custom(format!("Scrypt log_n {} out of range for u64", self.log_n))
		})?;
		let mut s = serializer.serialize_struct("ScryptParamsDef", 3)?;
		s.serialize_field("n", &n)?;
		s.serialize_field("r", &self.r)?;
		s.serialize_field("p", &self.p)?;
		s.end()
	}
}

impl<'de> Deserialize<'de> for ScryptParamsDef {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Raw {
			n: u64,
			r: u32,
			p: u32,
		}
		let raw = Raw::deserialize(deserializer)?;
		if raw.n == 0 || !raw.n.is_power_of_two() {
			return Err(serde::de::Error::custom(format!(
				"Scrypt N parameter must be a non-zero power of 2, got {}",
				raw.n
			)));
		}
		let log_n = u8::try_from(raw.n.trailing_zeros()).map_err(|_| {
			serde::de::Error::custom(format!(
				"Scrypt N parameter {} exceeds supported range",
				raw.n
			))
		})?;
		Ok(Self { log_n, r: raw.r, p: raw.p })
	}
}

impl Default for ScryptParamsDef {
	fn default() -> Self {
		Self { log_n: 14, r: 8, p: 8 }
	}
}

// Extend Vec<u8> with a to_base64 method
pub trait Base64Encode {
	fn to_base64(&self) -> String;
}

pub trait TryBase64Encode {
	fn try_to_base64(&self) -> Result<String, TypeError>;
}

impl TryBase64Encode for str {
	fn try_to_base64(&self) -> Result<String, TypeError> {
		let hex_str = self.strip_prefix("0x").or_else(|| self.strip_prefix("0X")).unwrap_or(self);
		// The underlying decoder also accepts a prefix. Reject a second one.
		if hex_str.starts_with("0x") || hex_str.starts_with("0X") {
			return Err(TypeError::InvalidFormat("Repeated hexadecimal prefix".into()));
		}
		hex::decode(hex_str)
			.map(|bytes| general_purpose::STANDARD.encode(bytes))
			.map_err(|err| {
				TypeError::InvalidFormat(format!("invalid hex string for base64 encoding: {err}"))
			})
	}
}

impl TryBase64Encode for String {
	fn try_to_base64(&self) -> Result<String, TypeError> {
		self.as_str().try_to_base64()
	}
}

impl Base64Encode for Vec<u8> {
	fn to_base64(&self) -> String {
		base64::engine::general_purpose::STANDARD.encode(self)
	}
}

impl Base64Encode for &[u8] {
	fn to_base64(&self) -> String {
		base64::engine::general_purpose::STANDARD.encode(self)
	}
}

impl Base64Encode for String {
	fn to_base64(&self) -> String {
		self.try_to_base64().unwrap_or_else(|err| {
			panic!(
				"invalid hex string for base64 encoding; use TryBase64Encode::try_to_base64 for fallible handling: {}",
				err
			)
		})
	}
}

pub fn to_checksum(addr: &ScriptHash, chain_id: Option<u8>) -> String {
	// if !addr.is_valid_address(){
	// 	panic!("invalid address");
	// }
	let prefixed_addr = match chain_id {
		Some(chain_id) => format!("{chain_id}0x{addr:x}"),
		None => format!("{addr:x}"),
	};
	let hash = hex::encode(prefixed_addr);
	let hash = hash.as_bytes();

	let addr_hex = hex::encode(addr.as_bytes());
	let addr_hex = addr_hex.as_bytes();

	addr_hex.iter().zip(hash).fold("0x".to_owned(), |mut encoded, (addr, hash)| {
		encoded.push(if *hash >= 56 {
			addr.to_ascii_uppercase() as char
		} else {
			addr.to_ascii_lowercase() as char
		});
		encoded
	})
}

#[cfg(test)]
mod tests {
	use crate::neo_crypto::utils::{FromBase64String, ToHexString};
	use hex;

	use super::*;

	#[test]
	fn test_base64_encode_bytes() {
		let input = hex::decode("150c14242dbf5e2f6ac2568b59b7822278d571b75f17be0c14242dbf5e2f6ac2568b59b7822278d571b75f17be13c00c087472616e736665720c14897720d8cd76f4f00abfa37c0edd889c208fde9b41627d5b5238").unwrap();
		let expected = "FQwUJC2/Xi9qwlaLWbeCInjVcbdfF74MFCQtv14vasJWi1m3giJ41XG3Xxe+E8AMCHRyYW5zZmVyDBSJdyDYzXb08Aq/o3wO3YicII/em0FifVtSOA==";

		let encoded = input.to_base64();

		assert_eq!(encoded, expected);
	}

	#[test]
	fn test_base64_decode() {
		let encoded = "FQwUJC2/Xi9qwlaLWbeCInjVcbdfF74MFCQtv14vasJWi1m3giJ41XG3Xxe+E8AMCHRyYW5zZmVyDBSJdyDYzXb08Aq/o3wO3YicII/em0FifVtSOA==";
		let expected = "150c14242dbf5e2f6ac2568b59b7822278d571b75f17be0c14242dbf5e2f6ac2568b59b7822278d571b75f17be13c00c087472616e736665720c14897720d8cd76f4f00abfa37c0edd889c208fde9b41627d5b5238";

		let decoded = encoded.from_base64_string().unwrap();
		let decoded_hex = hex::encode(decoded);

		assert_eq!(decoded_hex, expected);
	}

	#[test]
	fn test_try_string_to_base64() {
		assert_eq!("010203".try_to_base64().unwrap(), "AQID");
	}

	#[test]
	fn test_try_string_to_base64_invalid_hex() {
		let err = "not-hex".try_to_base64().unwrap_err();
		assert!(
			matches!(err, TypeError::InvalidFormat(message) if message.contains("invalid hex string"))
		);
	}

	#[test]
	#[should_panic(expected = "invalid hex string for base64 encoding")]
	fn test_string_to_base64_panics_on_invalid_hex() {
		let value = "not-hex".to_string();
		let _ = Base64Encode::to_base64(&value);
	}

	#[test]
	fn test_canonical_op_code_is_shared_table() {
		// Byte values are fixed by the Neo N3 VM spec and must match the node.
		assert_eq!(OpCode::PUSHINT8 as u8, 0x00);
		assert_eq!(OpCode::PUSHDATA1 as u8, 0x0C);
		assert_eq!(OpCode::PUSH1 as u8, 0x11);
		assert_eq!(OpCode::SYSCALL as u8, 0x41);
		assert_eq!(OpCode::ASSERTMSG as u8, 0xE1);
		// The shared table decodes every assigned byte exactly once.
		for op in OpCode::ALL {
			assert_eq!(OpCode::from_u8(op.byte()), Some(op));
		}
	}

	#[test]
	fn test_operand_metadata_matches_node() {
		assert_eq!(OpCode::JMP.operand_size(), 1);
		assert_eq!(OpCode::JMP_L.operand_size(), 4);
		assert_eq!(OpCode::TRY_L.operand_size(), 8);
		assert_eq!(OpCode::PUSHINT256.operand_size(), 32);
		assert_eq!(OpCode::PUSHDATA1.operand_size(), 1);
		assert_eq!(OpCode::PUSHDATA1.operand_prefix(), 1);
		assert_eq!(OpCode::PUSHDATA2.operand_prefix(), 2);
		assert_eq!(OpCode::PUSHDATA4.operand_prefix(), 4);
		assert_eq!(OpCode::PUSH1.operand_size(), 0);
		assert_eq!(OpCode::PUSH1.operand_prefix(), 0);
	}

	#[test]
	fn test_to_hex_string_helper() {
		assert_eq!(OpCode::PUSHDATA1.to_hex_string(), "0C");
		assert_eq!(OpCode::SYSCALL.to_hex_string(), "41");
	}
}

// Re-export serialization functions from serde_with_utils
pub use serde_with_utils::{
	deserialize_h160, deserialize_h256, deserialize_script_hash, deserialize_u64, deserialize_u256,
	deserialize_vec_h256, deserialize_vec_u256, deserialize_wildcard, serialize_h160,
	serialize_h256, serialize_script_hash, serialize_u64, serialize_u256, serialize_vec_h256,
	serialize_vec_u256, serialize_wildcard,
};

// Re-export ValueExtension trait
pub use serde_value::ValueExtension;

// Re-export address types
pub use address::NameOrAddress;

// Other re-exports
pub use string::{StringExt, TryStringExt};
// `VmState` is the canonical node VM-state type, re-exported from `neo3_vm`
// so the SDK exposes a single source of truth for execution states.
pub use neo3_vm::VmState;
// Lenient RPC parsing/rendering helpers for the canonical `VmState`.
pub use vm_state_helpers::{
	VmStateExt, deserialize_vm_state, serialize_vm_state, vm_state_default,
};
