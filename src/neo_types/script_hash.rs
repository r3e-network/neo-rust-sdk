use neo3_cryptography::Base58;
use neo3_primitives::base58_check;
use neo3_primitives::{UInt160, UInt256};
use primitive_types::{H160, H256};

use crate::{config::DEFAULT_ADDRESS_VERSION, crypto::HashableForVec, neo_types::TypeError};

/// The SDK script-hash type.
///
/// An `H160` always holds a script hash in big-endian display order: the byte
/// order of the `0x…` text the node prints (`UInt160` `Display`). The node's
/// `UInt160` holds the same value as little-endian wire bytes, so every crossing
/// between the two goes through [`uint160_from_script_hash`] and
/// [`script_hash_from_uint160`].
pub type ScriptHash = H160;

/// Converts the SDK [`ScriptHash`] into the canonical [`UInt160`] representing
/// the same script hash.
///
/// The canonical `UInt160` stores the little-endian wire form, the reverse of
/// the display order held by `H160`.
#[must_use]
pub fn uint160_from_script_hash(hash: &H160) -> UInt160 {
	let mut wire = *hash.as_fixed_bytes();
	wire.reverse();
	UInt160::from(wire)
}

/// Converts a canonical [`UInt160`] into the SDK [`ScriptHash`] representing
/// the same script hash (the inverse of [`uint160_from_script_hash`]).
#[must_use]
pub fn script_hash_from_uint160(hash: &UInt160) -> H160 {
	let mut display = hash.to_array();
	display.reverse();
	H160(display)
}

/// Converts the SDK [`H256`] into the canonical [`UInt256`] representing the
/// same hash (little-endian wire form).
#[must_use]
pub fn uint256_from_h256(hash: &H256) -> UInt256 {
	let mut wire = *hash.as_fixed_bytes();
	wire.reverse();
	UInt256::from(wire)
}

/// Converts a canonical [`UInt256`] into the SDK [`H256`] representing the
/// same hash (the inverse of [`uint256_from_h256`]).
#[must_use]
pub fn h256_from_uint256(hash: &UInt256) -> H256 {
	let mut display = hash.to_array();
	display.reverse();
	H256(display)
}

/// Trait that provides additional methods for types related to `ScriptHash`.
pub trait ScriptHashExtension
where
	Self: Sized,
{
	/// Returns a string representation of the object.
	fn to_bs58_string(&self) -> String;

	/// Creates an instance for a zero-value hash.
	/// Returns a zero-value hash
	fn zero() -> Self;

	/// Creates an instance from a byte slice.
	///
	/// # Errors
	///
	/// Returns an error if the slice has an invalid length.
	fn from_slice(slice: &[u8]) -> Result<Self, TypeError>;

	/// Creates an instance from a hex string.
	///
	/// The text is the display form: with or without the `0x` prefix, the digits
	/// are read left to right into the stored bytes.
	///
	/// # Errors
	///
	/// Returns an error if the hex string is invalid.
	fn from_hex(hex: &str) -> Result<Self, hex::FromHexError>;

	/// Creates an instance from an address string representation.
	///
	/// # Errors
	///
	/// Returns an error if the address is invalid.
	fn from_address(address: &str) -> Result<Self, TypeError>;

	/// Converts the object into its address string representation.
	fn to_address(&self) -> String;

	/// Converts the object into its hex string representation.
	fn to_hex(&self) -> String;

	/// Converts the object into its `0x`-prefixed display text, the form the
	/// node prints for a `UInt160`.
	fn to_hex_big_endian(&self) -> String;

	/// Converts the object into a byte vector.
	fn to_vec(&self) -> Vec<u8>;

	/// Converts the object into its little-endian byte vector, the node's wire
	/// form of a script hash.
	fn to_le_vec(&self) -> Vec<u8>;

	/// Creates an instance from a script byte slice.
	fn from_script(script: &[u8]) -> Self;

	fn from_public_key(public_key: &[u8]) -> Result<Self, TypeError>;
}

impl ScriptHashExtension for H160 {
	fn to_bs58_string(&self) -> String {
		Base58::encode(self.as_bytes())
	}

	fn zero() -> Self {
		let arr = [0u8; 20];
		Self(arr)
	}

	fn from_slice(slice: &[u8]) -> Result<Self, TypeError> {
		if slice.len() != 20 {
			return Err(TypeError::InvalidAddress);
		}

		let mut arr = [0u8; 20];
		arr.copy_from_slice(slice);
		Ok(Self(arr))
	}

	fn from_hex(hex: &str) -> Result<Self, hex::FromHexError> {
		// A `0x` prefix marks the node's display form, which is the stored
		// order, so nothing is reversed.
		let bytes = hex::decode(hex.trim_start_matches("0x"))?;
		<Self as ScriptHashExtension>::from_slice(&bytes)
			.map_err(|_| hex::FromHexError::InvalidHexCharacter { c: '0', index: 0 })
	}

	fn from_address(address: &str) -> Result<Self, TypeError> {
		// Address payload math (base58, checksum, length and version checks) is
		// delegated to the canonical neo-primitives implementation (see
		// `crate::neo_core`). The SDK keeps its big-endian storage convention for
		// `H160`, so the wire-order payload is reversed before storage.
		let bytes = base58_check::decode_address_payload(address, DEFAULT_ADDRESS_VERSION)
			.map_err(|_| TypeError::InvalidAddress)?;
		let mut rev = [0u8; 20];
		rev.copy_from_slice(&bytes);
		rev.reverse();
		<Self as ScriptHashExtension>::from_slice(&rev)
	}

	fn to_address(&self) -> String {
		// Address payload math is delegated to the canonical neo-primitives
		// implementation (see `crate::neo_core`). The SDK stores `H160` in
		// big-endian display order, so the wire-order payload is the reverse.
		let mut payload = self.as_bytes().to_vec();
		payload.reverse();
		base58_check::encode_address_payload(DEFAULT_ADDRESS_VERSION, &payload)
	}

	fn to_hex(&self) -> String {
		hex::encode(self.0)
	}

	fn to_hex_big_endian(&self) -> String {
		format!("0x{}", hex::encode(self.0))
	}

	fn to_vec(&self) -> Vec<u8> {
		self.0.to_vec()
	}

	fn to_le_vec(&self) -> Vec<u8> {
		let mut wire = self.0;
		wire.reverse();
		wire.to_vec()
	}

	fn from_script(script: &[u8]) -> Self {
		script_hash_from_uint160(&UInt160::from_script(script))
	}

	fn from_public_key(public_key: &[u8]) -> Result<Self, TypeError> {
		// Validate public key length: 33 bytes (compressed) or 65 bytes (uncompressed)
		if public_key.len() != 33 && public_key.len() != 65 {
			return Err(TypeError::InvalidPublicKey);
		}

		// Create a proper verification script for the public key
		// Format: PushData1 + length + public_key + Syscall + SystemCryptoCheckSig.hash()
		let mut script = Vec::new();

		// PushData1 opcode (0x0c)
		script.push(0x0c);

		// Length of public key
		script.push(public_key.len() as u8);

		// Public key bytes
		script.extend_from_slice(public_key);

		// Syscall opcode (0x41)
		script.push(0x41);

		// SystemCryptoCheckSig hash (4 bytes); interop descriptor hashes are
		// single SHA256 digests of the UTF-8 name.
		let interop_hash = "System.Crypto.CheckSig".as_bytes().sha256();
		script.extend_from_slice(&interop_hash[..4]);

		// Hash the script to get the script hash
		Ok(Self::from_script(&script))
	}
}

// =============================================================================
// Convenient type conversions for ScriptHash (H160)
// =============================================================================

/// Wrapper type for Neo addresses that provides type safety and convenient conversions.
///
/// This type wraps a Neo N3 address string and provides conversions to/from `ScriptHash`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address(pub String);

impl Address {
	/// Creates a new Address from a string.
	///
	/// # Note
	///
	/// This does not validate the address format. Use `try_from` for validation.
	pub fn new(address: impl Into<String>) -> Self {
		Self(address.into())
	}

	/// Returns the address string.
	pub fn as_str(&self) -> &str {
		&self.0
	}

	/// Converts this address to a ScriptHash.
	///
	/// # Errors
	///
	/// Returns `TypeError::InvalidAddress` if the address is invalid.
	pub fn to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		ScriptHash::from_address(&self.0)
	}
}

impl std::fmt::Display for Address {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.0)
	}
}

impl From<String> for Address {
	fn from(s: String) -> Self {
		Self(s)
	}
}

impl From<&str> for Address {
	fn from(s: &str) -> Self {
		Self(s.to_string())
	}
}

impl TryFrom<Address> for ScriptHash {
	type Error = TypeError;

	fn try_from(address: Address) -> Result<Self, Self::Error> {
		ScriptHash::from_address(&address.0)
	}
}

impl TryFrom<&Address> for ScriptHash {
	type Error = TypeError;

	fn try_from(address: &Address) -> Result<Self, Self::Error> {
		ScriptHash::from_address(&address.0)
	}
}

impl From<ScriptHash> for Address {
	fn from(hash: ScriptHash) -> Self {
		Self(hash.to_address())
	}
}

impl From<&ScriptHash> for Address {
	fn from(hash: &ScriptHash) -> Self {
		Self(hash.to_address())
	}
}

impl std::str::FromStr for Address {
	type Err = TypeError;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		// Delegate validation to the canonical `UInt160::from_address` so the
		// SDK keeps a single source of truth for address parsing.
		UInt160::from_address(s).map_err(|_| TypeError::InvalidAddress)?;
		Ok(Self(s.to_string()))
	}
}

impl Default for Address {
	fn default() -> Self {
		Self(String::new())
	}
}

/// Extension trait for convenient ScriptHash creation from various types.
pub trait IntoScriptHash {
	/// Converts this value into a ScriptHash.
	///
	/// # Errors
	///
	/// Returns an error if the conversion fails.
	fn into_script_hash(self) -> Result<ScriptHash, TypeError>;
}

impl IntoScriptHash for &str {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		// Try to parse as address first (starts with 'N')
		if self.starts_with('N') {
			ScriptHash::from_address(self)
		} else if self.starts_with("0x") || self.len() == 40 {
			// Try to parse as hex
			ScriptHash::from_hex(self).map_err(|_| TypeError::InvalidAddress)
		} else {
			Err(TypeError::InvalidAddress)
		}
	}
}

impl IntoScriptHash for String {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		self.as_str().into_script_hash()
	}
}

impl IntoScriptHash for &String {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		self.as_str().into_script_hash()
	}
}

impl IntoScriptHash for Address {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		ScriptHash::from_address(&self.0)
	}
}

impl IntoScriptHash for &Address {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		ScriptHash::from_address(&self.0)
	}
}

impl IntoScriptHash for ScriptHash {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		Ok(self)
	}
}

impl IntoScriptHash for &ScriptHash {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		Ok(*self)
	}
}

impl IntoScriptHash for [u8; 20] {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		Ok(ScriptHash::from(self))
	}
}

impl IntoScriptHash for &[u8] {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		<ScriptHash as ScriptHashExtension>::from_slice(self)
	}
}

impl IntoScriptHash for Vec<u8> {
	fn into_script_hash(self) -> Result<ScriptHash, TypeError> {
		<ScriptHash as ScriptHashExtension>::from_slice(&self)
	}
}

// Add tests for new conversion traits
#[cfg(test)]
mod conversion_tests {
	use super::*;

	#[test]
	fn test_address_type() {
		let addr = Address::new("NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke");
		assert_eq!(addr.as_str(), "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke");
		assert!(addr.to_script_hash().is_ok());
	}

	#[test]
	fn test_into_script_hash_from_address_string() {
		let result = "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke".into_script_hash();
		assert!(result.is_ok());
	}

	#[test]
	fn test_into_script_hash_from_hex() {
		let result = "23ba2703c53263e8d6e522dc32203339dcd8eee9".into_script_hash();
		assert!(result.is_ok());
	}

	#[test]
	fn test_address_to_script_hash_roundtrip() {
		let original_addr = "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke";
		let hash = original_addr.into_script_hash().unwrap();
		let addr: Address = hash.into();
		assert_eq!(addr.as_str(), original_addr);
	}
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
	use std::str::FromStr;

	use crate::{
		neo_builder::InteropService,
		neo_codec::{Encoder, NeoSerializable},
	};

	use super::*;

	use crate::neo_crypto::utils::ToHexString;
	use neo3_vm::OpCode;

	#[test]
	fn test_from_valid_hash() {
		assert_eq!(
			hex::encode(
				H160::from_hex("23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap().as_bytes()
			),
			"23ba2703c53263e8d6e522dc32203339dcd8eee9".to_string()
		);

		// A `0x` prefix marks the display form, the stored order; nothing reverses.
		assert_eq!(
			hex::encode(
				H160::from_hex("0x23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap().as_bytes()
			),
			"23ba2703c53263e8d6e522dc32203339dcd8eee9".to_string()
		);
	}

	#[test]
	fn test_display_forms_agree_with_the_node_uint160() {
		// The display text, the bare hex and the node's own rendering of the same
		// hash all carry the stored digit order, while the node keeps the reverse
		// as its wire bytes.
		let hash = H160::from_hex("0x23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap();
		assert_eq!(hash, H160::from_str("23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap());
		assert_eq!(hash.to_hex_big_endian(), "0x23ba2703c53263e8d6e522dc32203339dcd8eee9");
		assert_eq!(hash.to_hex(), "23ba2703c53263e8d6e522dc32203339dcd8eee9");
		assert_eq!(
			hash.to_le_vec(),
			hex::decode("e9eed8dc39332032dc22e5d6e86332c50327ba23").unwrap()
		);

		let canonical = uint160_from_script_hash(&hash);
		assert_eq!(canonical.to_string(), hash.to_hex_big_endian());
		assert_eq!(canonical.to_array().to_vec(), hash.to_le_vec());
		assert_eq!(script_hash_from_uint160(&canonical), hash);
		// Both sides derive the same address from the same script hash.
		assert_eq!(canonical.to_address(), hash.to_address());
	}

	#[test]
	fn test_creation_failures() {
		// Test odd length hex string
		assert!(H160::from_hex("23ba2703c53263e8d6e522dc32203339dcd8eee").is_err());
		// Test invalid hex character
		assert!(H160::from_hex("g3ba2703c53263e8d6e522dc32203339dcd8eee9").is_err());
		// Test too short hex string
		assert!(H160::from_hex("23ba2703c53263e8d6e522dc32203339dcd8ee").is_err());
		// Test too long hex string
		assert!(
			H160::from_hex("c56f33fc6ecfcd0c225c4ab356fee59390af8560be0e930faebe74a6daff7c9b")
				.is_err()
		);
	}

	#[test]
	fn test_to_array() {
		let hash = H160::from_str("23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap();
		assert_eq!(hash.to_vec(), hex::decode("23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap());
	}

	#[test]
	fn test_serialize_and_deserialize() {
		let hex_str = "23ba2703c53263e8d6e522dc32203339dcd8eee9";
		let data = hex::decode(hex_str).unwrap();

		let mut buffer = Encoder::new();
		H160::from_hex(hex_str).unwrap().encode(&mut buffer);

		// The codec writes the node's little-endian `UInt160` wire form; the
		// SDK `H160` stores big-endian display order (the reverse).
		let mut expected = data.clone();
		expected.reverse();
		assert_eq!(buffer.to_bytes(), expected);
		assert_eq!(
			hex::encode(<H160 as ScriptHashExtension>::from_slice(&data).unwrap().as_bytes()),
			hex_str
		);
	}

	#[test]
	fn test_equals() {
		let hash1 = H160::from_script(&hex::decode("01a402d8").unwrap());
		let hash2 = H160::from_script(&hex::decode("d802a401").unwrap());
		assert_ne!(hash1, hash2);
		assert_eq!(hash1, hash1);
	}

	#[test]
	fn test_from_address() {
		let hash = H160::from_address("NeE8xcV4ohHi9rjyj4nPdCYTGyXnWZ79UU").unwrap();
		let mut expected = hex::decode(
			"2102208aea0068c429a03316e37be0e3e8e21e6cda5442df4c5914a19b3a9b6de37568747476aa",
		)
		.unwrap()
		.sha256_ripemd160();
		// Stored display order is the reverse of the wire bytes.
		assert_eq!(hash.to_le_vec(), expected);
		expected.reverse();
		assert_eq!(hash.to_vec(), expected);
	}

	#[test]
	// #[should_panic]
	fn test_from_invalid_address() {
		// assert that this should return Err
		assert_eq!(
			H160::from_address("NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8keas"),
			Err(TypeError::InvalidAddress)
		);
	}

	#[test]
	fn test_from_public_key_bytes() {
		let public_key = "035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50";
		let script = format!(
			"{}21{}{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			public_key,
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		);

		let hash = H160::from_public_key(&hex::decode(public_key).unwrap()).unwrap();
		// The codec `to_array` now yields the node's little-endian wire form,
		// which is the digest order (no display-order reversal).
		let hash = hash.to_array();
		let expected = hex::decode(&script).unwrap().sha256_ripemd160();
		assert_eq!(hash, expected);
	}

	#[test]
	fn test_to_address() {
		let mut script_hash = hex::decode(
			"0c2102249425a06b5a1f8e6133fc79afa2c2b8430bf9327297f176761df79e8d8929c50b4195440d78",
		)
		.unwrap()
		.sha256_ripemd160();
		script_hash.reverse();
		let hash = H160::from_hex(&hex::encode(script_hash)).unwrap();
		let address = hash.to_address();
		assert_eq!(address, "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke".to_string());
	}

	#[test]
	fn test_from_address_rejects_bad_checksum() {
		// Valid base58 and length, but a corrupted checksum byte.
		assert_eq!(
			H160::from_address("NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8kf"),
			Err(TypeError::InvalidAddress)
		);
	}

	#[test]
	fn test_address_format_matches_canonical_uint160() {
		// Same logical script hash: the canonical `UInt160` stores wire (LE)
		// order, the SDK `H160` stores big-endian display order (the reverse).
		let wire_bytes: [u8; 20] = hex::decode("23ba2703c53263e8d6e522dc32203339dcd8eee9")
			.expect("script hash hex should decode")
			.try_into()
			.expect("script hash should be 20 bytes");
		let canonical = neo3_primitives::UInt160::from(wire_bytes);
		let sdk_hash = <H160 as ScriptHashExtension>::from_slice(
			&wire_bytes.iter().rev().copied().collect::<Vec<u8>>(),
		)
		.unwrap();

		// Both sides must produce the same address (default version 0x35).
		assert_eq!(sdk_hash.to_address(), canonical.to_address());

		// The canonical parser accepts the SDK address and recovers the wire bytes.
		let back = neo3_primitives::UInt160::from_address(&sdk_hash.to_address()).unwrap();
		assert_eq!(back.to_array().to_vec(), wire_bytes.to_vec());
	}

	#[test]
	fn test_to_bs58_string_matches_canonical_base58() {
		let hash = <H160 as ScriptHashExtension>::from_slice(
			&hex::decode("23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap(),
		)
		.unwrap();
		assert_eq!(hash.to_bs58_string(), neo3_cryptography::Base58::encode(hash.as_bytes()));
	}
}
