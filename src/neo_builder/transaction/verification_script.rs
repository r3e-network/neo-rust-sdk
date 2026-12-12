use std::fmt::Debug;

use getset::{Getters, Setters};
use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::{crypto::Secp256r1PublicKey, neo_types::OpCode, prelude::Bytes};

use crate::{
	builder::{BuilderError, InteropService, ScriptBuilder, ScriptBuilderExt},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{HashableForVec, Secp256r1PublicKeyExt, Secp256r1Signature},
	var_size,
};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Getters, Setters, Serialize, Deserialize)]
pub struct VerificationScript {
	#[getset(get = "pub", set = "pub")]
	script: Bytes,
}

impl Default for VerificationScript {
	fn default() -> Self {
		Self::new()
	}
}

impl VerificationScript {
	/// Import exactly one length-prefixed witness script. Reject non-minimal
	/// lengths, oversize scripts, truncated input and trailing bytes.
	pub fn try_from_serialized_script(bytes: &[u8]) -> Result<Self, BuilderError> {
		Ok(Self { script: super::witness::decode_script_payload(bytes)? })
	}

	/// Consume this wrapper and return the original script without a length prefix.
	pub fn into_script(self) -> Vec<u8> {
		self.script
	}

	pub fn new() -> Self {
		Self { script: Bytes::new() }
	}

	pub fn from(script: Bytes) -> Self {
		Self { script }
	}

	pub(super) fn validate_key(key: &Secp256r1PublicKey) -> Result<(), BuilderError> {
		if key.curve() != neo3_cryptography::ECCurve::Secp256r1 || key.is_infinity() {
			return Err(BuilderError::SignerConfiguration(
				"Expected a finite secp256r1 public key for an N3 signature".into(),
			));
		}
		Ok(())
	}

	/// Build a standard signature script for a finite secp256r1 public key.
	/// The underlying ECPoint type can also represent other curves.
	pub fn try_from_public_key(public_key: &Secp256r1PublicKey) -> Result<Self, BuilderError> {
		Self::validate_key(public_key)?;
		Ok(Self::from_public_key(public_key))
	}

	/// Assemble a script without checking the curve. Use [Self::try_from_public_key]
	/// for keys supplied by another application.
	pub fn from_public_key(public_key: &Secp256r1PublicKey) -> Self {
		let mut builder = ScriptBuilder::new();
		builder
			.emit_push(public_key.as_bytes())
			.sys_call(InteropService::SystemCryptoCheckSig);
		Self::from(builder.to_bytes())
	}

	/// Build a multisignature script after checking participant count, uniqueness
	/// and threshold. On success the keys are sorted in script order.
	pub fn try_from_multi_sig(
		public_keys: &mut [Secp256r1PublicKey],
		threshold: u8,
	) -> Result<Self, BuilderError> {
		if public_keys.len() > NeoConstants::MAX_PUBLIC_KEYS_PER_MULTI_SIG as usize
			|| threshold == 0
			|| threshold as usize > public_keys.len()
		{
			return Err(BuilderError::SignerConfiguration(format!(
				"Invalid multi-sig threshold {threshold} for {} participants (maximum {})",
				public_keys.len(),
				NeoConstants::MAX_PUBLIC_KEYS_PER_MULTI_SIG
			)));
		}
		Self::validate_distinct_keys(public_keys)?;
		Ok(Self::from_multi_sig(public_keys, threshold))
	}

	pub(super) fn validate_distinct_keys(keys: &[Secp256r1PublicKey]) -> Result<(), BuilderError> {
		let mut seen = std::collections::HashSet::with_capacity(keys.len());
		for key in keys {
			Self::validate_key(key)?;
			if !seen.insert(key) {
				return Err(BuilderError::SignerConfiguration(
					"Duplicate multi-sig public key".into(),
				));
			}
		}
		Ok(())
	}

	/// Assemble a script without checking the participant list. Prefer
	/// `try_from_multi_sig` when constructing a signing account.
	pub fn from_multi_sig(public_keys: &mut [Secp256r1PublicKey], threshold: u8) -> Self {
		// Build multi-sig script
		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(threshold));
		// Neo N3 compares X coordinates first, then Y.
		public_keys.sort();
		for key in public_keys.iter() {
			builder.emit_push(key.as_bytes());
		}
		builder
			.push_integer(BigInt::from(public_keys.len()))
			.sys_call(InteropService::SystemCryptoCheckMultiSig);
		Self::from(builder.to_bytes())
	}

	pub(super) fn single_sig_key(script: &[u8]) -> Option<Secp256r1PublicKey> {
		if script.len() != 40 {
			return None;
		}
		if script[0] != OpCode::PUSHDATA1.byte()
			|| script[1] != 33
			|| script[35] != OpCode::SYSCALL.byte()
			|| script[36..] != InteropService::SystemCryptoCheckSig.hash_bytes()
		{
			return None;
		}
		<Secp256r1PublicKey as Secp256r1PublicKeyExt>::from_bytes(&script[2..35]).ok()
	}

	/// Inspect the threshold and participant keys in the exact order encoded
	/// in the script. Imported scripts need not use this SDK's sort order.
	pub fn multi_sig_parameters(&self) -> Option<(usize, Vec<Secp256r1PublicKey>)> {
		Self::multi_sig_keys(&self.script)
	}

	pub(super) fn multi_sig_keys(script: &[u8]) -> Option<(usize, Vec<Secp256r1PublicKey>)> {
		if script.len() < 42 {
			return None;
		}

		let mut reader = Decoder::new(script);
		let threshold = reader.read_push_int().ok()?.to_usize()?;
		let max_keys = NeoConstants::MAX_PUBLIC_KEYS_PER_MULTI_SIG as usize;
		if !(1..=max_keys).contains(&threshold) {
			return None;
		}

		let mut keys = Vec::new();
		while reader.remaining_slice().first() == Some(&OpCode::PUSHDATA1.byte()) {
			if keys.len() == max_keys || reader.read_bytes_ref(2).ok()?[1] != 33 {
				return None;
			}
			let bytes = reader.read_bytes_ref(33).ok()?;
			keys.push(<Secp256r1PublicKey as Secp256r1PublicKeyExt>::from_bytes(bytes).ok()?);
		}
		if keys.len() < threshold || reader.read_push_int().ok()?.to_usize()? != keys.len() {
			return None;
		}
		if reader.read_u8_safe().ok()? != OpCode::SYSCALL.byte()
			|| reader.remaining_slice() != InteropService::SystemCryptoCheckMultiSig.hash_bytes()
		{
			return None;
		}

		Some((threshold, keys))
	}

	/// Checks if this verification script is from a single signature account.
	///
	/// Returns `true` if this script is from a single signature account, otherwise `false`.
	pub fn is_single_sig(&self) -> bool {
		Self::single_sig_key(&self.script).is_some()
	}

	/// Checks if this verification script is from a multi-signature account.
	///
	/// Returns `true` if this script is from a multi-signature account.
	/// Otherwise returns `false`.
	#[doc(hidden)]
	pub fn is_multi_sig(&self) -> bool {
		self.multi_sig_parameters().is_some()
	}

	// other methods
	pub fn hash(&self) -> H160 {
		let mut script_hash = self.script.sha256_ripemd160();
		script_hash.reverse();
		H160::from_slice(&script_hash)
	}

	/// Read signature pushes from a raw invocation payload. Standard
	/// verification scripts contain public keys and return an empty list.
	pub fn get_signatures(&self) -> Vec<Secp256r1Signature> {
		super::invocation_script::decode_signatures(&self.script).unwrap_or_default()
	}

	pub fn get_public_keys(&self) -> Result<Vec<Secp256r1PublicKey>, BuilderError> {
		if let Some(key) = Self::single_sig_key(&self.script) {
			return Ok(vec![key]);
		}

		if let Some((_, keys)) = self.multi_sig_parameters() {
			return Ok(keys);
		}

		Err(BuilderError::InvalidScript("Invalid verification script".to_string()))
	}

	pub fn get_signing_threshold(&self) -> Result<usize, BuilderError> {
		if Self::single_sig_key(&self.script).is_some() {
			Ok(1)
		} else if let Some((threshold, _)) = self.multi_sig_parameters() {
			Ok(threshold)
		} else {
			Err(BuilderError::InvalidScript("Invalid verification script".to_string()))
		}
	}

	pub fn get_nr_of_accounts(&self) -> Result<usize, BuilderError> {
		match self.get_public_keys() {
			Ok(keys) => Ok(keys.len()),
			Err(e) => Err(e),
		}
	}

	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), BuilderError> {
		// The node bounds witness scripts at 1024 bytes (canonical
		// `MAX_VERIFICATION_SCRIPT`); align the SDK to the same wire limit.
		if self.script.len() > NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize {
			return Err(BuilderError::InvalidScript(format!(
				"verification script exceeds maximum witness script size of {} bytes",
				NeoConstants::MAX_WITNESS_SCRIPT_SIZE
			)));
		}

		writer.write_var_bytes(&self.script).map_err(|err| {
			BuilderError::InvalidScript(format!("Failed to encode verification script: {}", err))
		})?;

		Ok(())
	}

	pub fn try_to_array(&self) -> Result<Vec<u8>, BuilderError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.into_bytes())
	}
}

impl NeoSerializable for VerificationScript {
	type Error = BuilderError;

	fn size(&self) -> usize {
		var_size(self.script.len()) + self.script.len()
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode verification script");
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error> {
		let script =
			reader.read_var_bytes_bounded(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)?;
		Ok(Self { script })
	}
	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to encode verification script");
			Vec::new()
		})
	}
}

#[cfg(test)]
mod tests {
	use hex_literal::hex;

	use super::*;
	use crate::neo_crypto::utils::{FromHexString, ToHexString};

	#[test]
	fn test_from_public_key() {
		let key = "035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50";
		let pubkey = Secp256r1PublicKey::from_encoded(key).unwrap();
		let script = VerificationScript::from_public_key(&pubkey);
		let expected = format!(
			"{}21{}{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			key,
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		)
		.from_hex_string()
		.unwrap();

		assert_eq!(script.script(), &expected);
	}

	#[test]
	fn test_from_public_keys() {
		let key1 =
			hex!("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50").to_vec();
		let key2 =
			hex!("03eda286d19f7ee0b472afd1163d803d620a961e1581a8f2704b52c0285f6e022d").to_vec();
		let key3 =
			hex!("03ac81ec17f2f15fd6d193182f927c5971559c2a32b9408a06fec9e711fb7ca02e").to_vec();

		let mut pubkeys = vec![
			Secp256r1PublicKeyExt::from_bytes(&key1).unwrap(),
			Secp256r1PublicKeyExt::from_bytes(&key2).unwrap(),
			Secp256r1PublicKeyExt::from_bytes(&key3).unwrap(),
		];

		let script = VerificationScript::from_multi_sig(&mut pubkeys, 2);

		let expected = format!(
			"{}{}21{}{}21{}{}21{}{}{}{}",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			key1.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			key3.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			key2.to_hex_string(),
			OpCode::PUSH3.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckMultiSig.hash()
		)
		.from_hex_string()
		.unwrap();

		assert_eq!(script.script(), &expected);
	}

	#[test]
	fn test_serialize_deserialize() {
		let key = "035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50";
		let pubkey = Secp256r1PublicKey::from_encoded(key).unwrap();

		let script = VerificationScript::from_public_key(&pubkey);

		let expected = format!(
			"{}21{}{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			key,
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		);

		let serialized = script.to_array();

		let deserialized = VerificationScript::try_from_serialized_script(&serialized).unwrap();

		// Check deserialized script matches
		assert_eq!(deserialized.script(), &expected.from_hex_string().unwrap());
	}

	#[test]
	fn test_get_signing_threshold() {
		// let key = hex!("...").to_vec();
		//
		// let script = VerificationScript::from(key);
		// assert_eq!(script.get_signing_threshold(), 2);
		//
		// let script = VerificationScript::from(long_script);
		// assert_eq!(script.get_signing_threshold(), 127);
	}

	#[test]
	fn test_invalid_script() {
		let script = VerificationScript::from(hex!("0123456789abcdef").to_vec());

		assert!(script.get_signing_threshold().is_err());
		assert!(script.get_public_keys().is_err());
		assert!(script.get_nr_of_accounts().is_err());
	}

	#[test]
	fn test_is_single_sig_script() -> Result<(), BuilderError> {
		let script = format!(
			"{}2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);
		assert!(verification.is_single_sig());

		Ok(())
	}

	#[test]
	fn test_is_multi_sig() -> Result<(), BuilderError> {
		let script = format!(
			"{}{}{}{}{}{}{}{}{}{}",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSHDATA1.to_hex_string(),
			"2103f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b",
			OpCode::PUSH3.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckMultiSig.hash()
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);
		assert!(verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_too_short() -> Result<(), BuilderError> {
		let script = hex::decode("a89429c3be9f")
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;
		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_n_less_than_one() -> Result<(), BuilderError> {
		let script = format!(
			"{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH0.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSH1.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_abrupt_end() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_wrong_push_data() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"43031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_n_greater_than_m() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH3.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string(),
			OpCode::SYSCALL.to_hex_string()
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_m_incorrect() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH3.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string(),
			OpCode::SYSCALL.to_hex_string()
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_missing_push_null() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH2.to_hex_string(),
			OpCode::SYSCALL.to_hex_string()
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_missing_syscall() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}3073b3bb",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string()
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_fail_is_multi_sig_wrong_interop_service() -> Result<(), BuilderError> {
		let script = hex::decode(format!(
			"{}{}{}{}{}{}{}{}103ab300",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSH3.to_hex_string(),
			OpCode::PUSHNULL.to_hex_string(),
			OpCode::SYSCALL.to_hex_string()
		))
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

		let verification = VerificationScript::from(script);
		assert!(!verification.is_multi_sig());

		Ok(())
	}

	#[test]
	fn test_public_keys_from_single_sig() -> Result<(), BuilderError> {
		let script = format!(
			"{}{}{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);

		let keys = verification.get_public_keys().unwrap();

		assert_eq!(keys.len(), 1);

		let encoded = keys[0].get_encoded(true);

		assert_eq!(
			hex::encode(&encoded),
			"02028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef"
		);

		Ok(())
	}

	#[test]
	fn test_get_signatures_returns_empty_for_verification_script() -> Result<(), BuilderError> {
		let script = format!(
			"{}{}{}{}",
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckSig.hash()
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);

		assert!(verification.get_signatures().is_empty());
		Ok(())
	}

	#[test]
	fn test_public_keys_from_multi_sig() -> Result<(), BuilderError> {
		let script = format!(
			"{}{}{}{}{}{}{}{}{}{}",
			OpCode::PUSH2.to_hex_string(),
			OpCode::PUSHDATA1.to_hex_string(),
			"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
			OpCode::PUSHDATA1.to_hex_string(),
			"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
			OpCode::PUSHDATA1.to_hex_string(),
			"2103f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b",
			OpCode::PUSH3.to_hex_string(),
			OpCode::SYSCALL.to_hex_string(),
			InteropService::SystemCryptoCheckMultiSig.hash()
		);

		let verification =
			VerificationScript::from(hex::decode(&script).map_err(|e| {
				BuilderError::InvalidScript(format!("Failed to decode hex: {}", e))
			})?);

		let keys = verification.get_public_keys()?;

		assert_eq!(keys.len(), 3);

		let key1 = keys[0].get_encoded(true);
		let key2 = keys[1].get_encoded(true);
		let key3 = keys[2].get_encoded(true);

		assert_eq!(
			hex::encode(&key1),
			"02028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef"
		);
		assert_eq!(
			hex::encode(&key2),
			"031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9"
		);
		assert_eq!(
			hex::encode(&key3),
			"03f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b"
		);

		Ok(())
	}

	#[test]
	fn test_try_to_array_rejects_oversized_script() {
		// The node bounds witness scripts at 1024 bytes (canonical
		// `MAX_VERIFICATION_SCRIPT`).
		let script = VerificationScript::from(vec![
			0_u8;
			NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize
				+ 1
		]);

		assert!(matches!(
			script.try_to_array(),
			Err(BuilderError::InvalidScript(message))
				if message.contains("verification script exceeds maximum witness script size")
		));
	}
}
