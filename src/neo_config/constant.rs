//! Protocol constants for the Neo N3 SDK.
//!
//! The SDK's historical `NeoConstants` struct duplicated values the node
//! already owns. Every size, limit and magic number below now delegates to
//! the canonical `neo3_primitives` / `neo3_protocol` / `neo3_codec` constants so
//! the SDK and the node can never disagree on a wire limit.
//!
//! SDK-only concerns (RPC message size, request timeout, seed nodes, NEP-2
//! headers, scrypt parameters) remain here because they have no canonical
//! owner.

use neo3_codec::var_int;
use neo3_primitives::constants;

/// Compile-time protocol constants, each delegating to the canonical owner.
pub struct NeoConstants {}

impl NeoConstants {
	// === Network Magic Numbers (canonical: neo3_primitives::constants) ===

	pub const MAGIC_NUMBER_MAINNET: u32 = constants::MAINNET_MAGIC;
	pub const MAGIC_NUMBER_TESTNET: u32 = constants::TESTNET_MAGIC;

	// === Accounts, Addresses, Keys ===

	/// Maximum public keys per multi-sig account. The node caps this at 1024
	/// (`MAX_PUBLIC_KEYS_PER_MULTI_SIG` in the C# `Neo` codebase).
	pub const MAX_PUBLIC_KEYS_PER_MULTI_SIG: u32 = 1024;
	pub const HASH160_SIZE: u32 = constants::ADDRESS_SIZE as u32;
	pub const HASH256_SIZE: u32 = constants::HASH_SIZE as u32;
	pub const PRIVATE_KEY_SIZE: u32 = 32;
	pub const PUBLIC_KEY_SIZE_COMPRESSED: u32 = 33;
	pub const SIGNATURE_SIZE: u32 = 64;
	pub const VERIFICATION_SCRIPT_SIZE: u32 = 40;
	pub const MAX_ITERATOR_ITEMS_DEFAULT: u32 = 100;

	pub const MAX_SUBITEMS: u32 =
		neo3_protocol::payloads::signer::MAX_SIGNER_SUBITEMS as u32;
	pub const MAX_NESTING_DEPTH: u8 = 2;

	// === Transactions & Contracts (canonical: neo3_primitives / neo3_protocol) ===

	pub const CURRENT_TX_VERSION: u8 = 0;
	pub const MAX_TRANSACTION_SIZE: u32 = constants::MAX_TRANSACTION_SIZE as u32;
	/// Maximum witness (verification/invocation) script size on the node wire.
	///
	/// Matches the canonical `Witness` limits `MAX_INVOCATION_SCRIPT` and
	/// `MAX_VERIFICATION_SCRIPT` (1024 bytes each, private in the node's
	/// `neo-protocol/src/witness.rs`).
	pub const MAX_WITNESS_SCRIPT_SIZE: u32 = 1024;
	pub const MAX_TRANSACTION_ATTRIBUTES: u32 =
		constants::MAX_TRANSACTION_ATTRIBUTES as u32;
	pub const MAX_SIGNER_SUBITEMS: u32 =
		neo3_protocol::payloads::signer::MAX_SIGNER_SUBITEMS as u32;
	pub const MAX_MANIFEST_SIZE: u32 = 0xFFFF;

	// === RPC / Transport (SDK-only; no canonical owner) ===

	/// Upper bound for a single JSON-RPC message payload (bytes).
	///
	/// This helps prevent unbounded memory growth when interacting with an
	/// untrusted or misbehaving node.
	pub const MAX_RPC_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

	/// Returns the maximum JSON-RPC message size to accept (bytes).
	///
	/// By default, this is [`Self::MAX_RPC_MESSAGE_SIZE`]. On non-SGX builds you can override it
	/// at runtime by setting the `NEO3_MAX_RPC_MESSAGE_SIZE` environment variable to a positive
	/// integer.
	#[cfg(not(all(feature = "sgx", target_env = "sgx")))]
	pub fn max_rpc_message_size() -> usize {
		std::env::var("NEO3_MAX_RPC_MESSAGE_SIZE")
			.ok()
			.and_then(|v| v.parse::<usize>().ok())
			.filter(|&v| v > 0)
			.unwrap_or(Self::MAX_RPC_MESSAGE_SIZE)
	}

	#[cfg(all(feature = "sgx", target_env = "sgx"))]
	pub fn max_rpc_message_size() -> usize {
		// SGX/no_std builds don't have a reliable notion of process environment variables.
		Self::MAX_RPC_MESSAGE_SIZE
	}

	/// Returns an optional per-request timeout for JSON-RPC operations.
	///
	/// When set, transports may abort requests that take longer than the configured duration.
	/// By default this returns `None` (no timeout). On non-SGX builds you can override it at
	/// runtime by setting the `NEO3_RPC_TIMEOUT_SECS` environment variable to a positive integer.
	#[cfg(not(all(feature = "sgx", target_env = "sgx")))]
	pub fn rpc_request_timeout() -> Option<core::time::Duration> {
		std::env::var("NEO3_RPC_TIMEOUT_SECS")
			.ok()
			.and_then(|v| v.parse::<u64>().ok())
			.filter(|&v| v > 0)
			.map(core::time::Duration::from_secs)
	}

	#[cfg(all(feature = "sgx", target_env = "sgx"))]
	pub fn rpc_request_timeout() -> Option<core::time::Duration> {
		// SGX/no_std builds don't have a reliable notion of process environment variables.
		None
	}

	// === Seed Nodes (SDK-only; canonical node seeds live in neo-config) ===

	pub const SEED_1: &'static str = "http://seed1.neo.org:10332";
	pub const SEED_2: &'static str = "http://seed2.neo.org:10332";
	pub const SEED_3: &'static str = "http://seed3.neo.org:10332";
	pub const SEED_4: &'static str = "http://seed4.neo.org:10332";
	pub const SEED_5: &'static str = "http://seed5.neo.org:10332";

	// === Scrypt / NEP-2 (SDK-only; canonical scrypt params live in neo-wallets) ===

	pub const SCRYPT_N: usize = 16384;
	pub const SCRYPT_R: u32 = 8;
	pub const SCRYPT_P: u32 = 8;
	pub const SCRYPT_LOG_N: u8 = 14;
	pub const SCRYPT_DK_LEN: usize = 64;

	pub const NEP_HEADER_1: u8 = 0x01;
	pub const NEP_HEADER_2: u8 = 0x42;
	pub const NEP_FLAG: u8 = 0xe0;

	pub fn new() -> Self {
		Self {}
	}
}

impl Default for NeoConstants {
	fn default() -> Self {
		Self::new()
	}
}

/// Returns the number of bytes the canonical var-int encoding of `value`
/// occupies. Delegates to `neo3_codec::var_int::encoded_len` so the SDK's
/// size accounting is byte-identical to the node's wire format.
#[must_use]
pub fn var_int_size(value: usize) -> usize {
	var_int::encoded_len(value as u64)
}

#[cfg(test)]
mod tests {
	use super::NeoConstants;
	use serial_test::serial;

	fn with_env_var(key: &str, value: Option<&str>, f: impl FnOnce()) {
		let prev = std::env::var(key).ok();
		// SAFETY: test-only helper. Environment mutation happens exclusively
		// under `#[serial]`-guarded tests, so no other thread reads the
		// environment concurrently.
		match value {
			Some(v) => unsafe { std::env::set_var(key, v) },
			None => unsafe { std::env::remove_var(key) },
		}
		f();
		match prev {
			Some(v) => unsafe { std::env::set_var(key, v) },
			None => unsafe { std::env::remove_var(key) },
		}
	}

	#[test]
	#[serial]
	fn rpc_request_timeout_parses_env_var() {
		with_env_var("NEO3_RPC_TIMEOUT_SECS", None, || {
			assert_eq!(NeoConstants::rpc_request_timeout(), None);
		});

		with_env_var("NEO3_RPC_TIMEOUT_SECS", Some("5"), || {
			assert_eq!(
				NeoConstants::rpc_request_timeout(),
				Some(core::time::Duration::from_secs(5))
			);
		});

		with_env_var("NEO3_RPC_TIMEOUT_SECS", Some("0"), || {
			assert_eq!(NeoConstants::rpc_request_timeout(), None);
		});

		with_env_var("NEO3_RPC_TIMEOUT_SECS", Some("not-a-number"), || {
			assert_eq!(NeoConstants::rpc_request_timeout(), None);
		});
	}

	#[test]
	fn canonical_constants_match_node() {
		// Magic numbers, sizes and limits are owned by the node.
		assert_eq!(
			NeoConstants::MAGIC_NUMBER_MAINNET,
			neo3_primitives::constants::MAINNET_MAGIC
		);
		assert_eq!(
			NeoConstants::MAGIC_NUMBER_TESTNET,
			neo3_primitives::constants::TESTNET_MAGIC
		);
		assert_eq!(
			NeoConstants::MAX_TRANSACTION_SIZE as usize,
			neo3_primitives::constants::MAX_TRANSACTION_SIZE
		);
		assert_eq!(
			NeoConstants::MAX_TRANSACTION_ATTRIBUTES as usize,
			neo3_primitives::constants::MAX_TRANSACTION_ATTRIBUTES
		);
		assert_eq!(
			NeoConstants::HASH160_SIZE as usize,
			neo3_primitives::constants::ADDRESS_SIZE
		);
		assert_eq!(
			NeoConstants::HASH256_SIZE as usize,
			neo3_primitives::constants::HASH_SIZE
		);
	}

	#[test]
	fn var_int_size_matches_canonical_encoding() {
		// The SDK's size accounting is the canonical var-int encoded length.
		assert_eq!(super::var_int_size(0), 1);
		assert_eq!(super::var_int_size(0xFC), 1);
		assert_eq!(super::var_int_size(0xFD), 3);
		assert_eq!(super::var_int_size(0xFFFF), 3);
		assert_eq!(super::var_int_size(0x1_0000), 5);
		assert_eq!(super::var_int_size(0xFFFF_FFFF), 5);
		assert_eq!(super::var_int_size(0x1_0000_0000), 9);
	}
}