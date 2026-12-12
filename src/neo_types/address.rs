// This module demonstrates extensions for blockchain address manipulation, focusing on converting between addresses, script hashes,
// and handling various formats like Base58 and hexadecimal strings. It leverages cryptographic functions, serialization, and
// deserialization to work with blockchain-specific data types.

use primitive_types::H160;
use rand::Rng;
use serde::{Deserialize, Serialize};

use neo3_primitives::base58_check;

use crate::{
	config::DEFAULT_ADDRESS_VERSION,
	crypto::HashableForVec,
	neo_crypto::utils::FromHexString,
	neo_types::{ScriptHash, ScriptHashExtension, TypeError},
};

pub type Address = String;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameOrAddress {
	Name(String),
	Address(Address),
}

// Implementations below provide concrete behavior for the `AddressExtension` trait,
// applicable to `String` and `&str` types.
pub trait AddressExtension {
	/// Converts a Base58-encoded address (common in many blockchain systems) to a `ScriptHash`.
	///
	/// # Examples
	///
	/// Basic usage:
	///
	/// ```
	/// use neo3::neo_types::AddressExtension;
	/// // Example with a valid Neo N3 address format
	/// let address = "NNLi44dJNXtDNSBkofB48aTVYtb1zZrNEs";
	/// let result = address.address_to_script_hash();
	/// // This demonstrates the function's capability to convert addresses
	/// ```
	fn address_to_script_hash(&self) -> Result<ScriptHash, TypeError>;

	/// Decodes a hex-encoded script into a `ScriptHash`, demonstrating error handling for invalid hex strings.
	///
	/// # Examples
	///
	/// Basic usage:
	///
	/// ```
	/// use neo3::neo_types::AddressExtension;
	/// let script = "abcdef1234567890";
	/// let script_hash = script.script_to_script_hash().unwrap();
	/// ```
	fn script_to_script_hash(&self) -> Result<ScriptHash, TypeError>;

	/// Validates a hex string and converts it to a `ScriptHash`, showcasing error handling for non-hex strings.
	///
	/// # Examples
	///
	/// Basic usage:
	///
	/// ```
	/// use neo3::neo_types::AddressExtension;
	/// let hex_string = "abcdef1234567890abcdef1234567890abcdef12";
	/// let script_hash = hex_string.hex_to_script_hash().unwrap();
	/// ```
	fn hex_to_script_hash(&self) -> Result<ScriptHash, TypeError>;

	/// Generates a random address using cryptographic-safe random number generation, ideal for creating new wallet addresses.
	///
	/// # Examples
	///
	/// Basic usage:
	///
	/// ```
	/// use neo3::neo_types::AddressExtension;
	/// let random_address = String::random();
	/// ```
	fn random() -> Self;
}

impl AddressExtension for String {
	fn address_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		<H160 as ScriptHashExtension>::from_address(self.as_str())
	}

	fn script_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		self.from_hex_string()
			.map(|data| ScriptHash::from_script(data.as_slice()))
			.map_err(|_| TypeError::InvalidScript("Invalid hex string".to_string()))
	}

	fn hex_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		if self.len().is_multiple_of(2) && self.chars().all(|c| c.is_ascii_hexdigit()) {
			ScriptHash::from_hex(self.as_str())
				.map_err(|_| TypeError::InvalidFormat("Invalid hex format".to_string()))
		} else {
			Err(TypeError::InvalidFormat("Invalid hex format".to_string()))
		}
	}

	fn random() -> Self {
		let mut rng = rand::rng();
		let mut bytes = [0u8; 20];
		rng.fill(&mut bytes);
		let script_hash = bytes.sha256_ripemd160();
		// Address payload math is delegated to the canonical neo-primitives
		// implementation (see crate::neo_core).
		base58_check::encode_address_payload(DEFAULT_ADDRESS_VERSION, &script_hash)
	}
}

impl AddressExtension for &str {
	fn address_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		<H160 as ScriptHashExtension>::from_address(self)
	}

	fn script_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		self.from_hex_string()
			.map(|data| ScriptHash::from_script(data.as_slice()))
			.map_err(|_| TypeError::InvalidScript("Invalid hex string".to_string()))
	}

	fn hex_to_script_hash(&self) -> Result<ScriptHash, TypeError> {
		if self.len().is_multiple_of(2) && self.chars().all(|c| c.is_ascii_hexdigit()) {
			ScriptHash::from_hex(self)
				.map_err(|_| TypeError::InvalidFormat("Invalid hex format".to_string()))
		} else {
			Err(TypeError::InvalidFormat("Invalid hex format".to_string()))
		}
	}

	fn random() -> Self {
		// This implementation is not feasible for &str as it requires returning a borrowed string
		// Users should use String::random() instead
		""
	}
}

#[allow(deprecated)]
pub fn from_script_hash(script_hash: &H160) -> Result<String, crate::neo_error::NeoError> {
	Ok(script_hash.to_address())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_address_to_script_hash() {
		// Test case 1: Valid N3 address
		let n3_address = "NTGYC16CN5QheM4ZwfhUp9JKq8bMjWtcAp";
		let expected_script_hash_hex = "87c06be672d5600dce4a260e7b2d497112c0ac50";
		let result = n3_address
			.address_to_script_hash()
			.expect("Should be able to convert valid N3 address to script hash");
		assert_eq!(hex::encode(result), expected_script_hash_hex);

		// Test case 3: Invalid N3 address
		let n3_address = "Invalid_Address";
		let result = n3_address.to_string().address_to_script_hash();
		assert!(result.is_err());
	}

	#[test]
	fn test_from_script_hash() {
		let script_hash = <ScriptHash as ScriptHashExtension>::from_slice(
			&hex::decode("87c06be672d5600dce4a260e7b2d497112c0ac50")
				.expect("script hash hex should decode"),
		)
		.expect("script hash bytes should be valid");

		let address =
			from_script_hash(&script_hash).expect("script hash should convert to address");
		assert_eq!(address, "NTGYC16CN5QheM4ZwfhUp9JKq8bMjWtcAp");
	}

	#[test]
	fn test_random_address_follows_canonical_payload_format() {
		let address = String::random();
		let payload = base58_check::decode_address_payload(&address, DEFAULT_ADDRESS_VERSION)
			.expect("random address should follow the canonical payload format");
		assert_eq!(payload.len(), 20);

		let hash = <H160 as ScriptHashExtension>::from_address(&address)
			.expect("random address should parse");
		assert_eq!(hash.to_address(), address);
	}
}
