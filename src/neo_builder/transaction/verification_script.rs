use std::fmt::Debug;

use getset::{Getters, Setters};
use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::{
	crypto::Secp256r1PublicKey, neo_crypto::utils::ToHexString, neo_types::OpCode, prelude::Bytes,
};

use crate::{
	builder::{BuilderError, InteropService, ScriptBuilder, ScriptBuilderExt},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{HashableForVec, Secp256r1PublicKeyExt, Secp256r1Signature},
	var_size,
};
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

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
	pub fn new() -> Self {
		Self { script: Bytes::new() }
	}

	pub fn from(script: Bytes) -> Self {
		Self { script: script.to_vec() }
	}

	pub fn from_public_key(public_key: &Secp256r1PublicKey) -> Self {
		let mut builder = ScriptBuilder::new();
		builder
			.push_data(public_key.get_encoded(true))
			.sys_call(InteropService::SystemCryptoCheckSig);
		Self::from(builder.to_bytes())
	}

	pub fn from_multi_sig(public_keys: &mut [Secp256r1PublicKey], threshold: u8) -> Self {
		// Build multi-sig script
		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(threshold));
		// Canonical Neo N3 sort: by compressed encoded bytes (via Ord impl)
		public_keys.sort();
		for key in public_keys.iter() {
			builder.push_data(key.get_encoded(true));
		}
		builder
			.push_integer(BigInt::from(public_keys.len()))
			.sys_call(InteropService::SystemCryptoCheckMultiSig);
		Self::from(builder.to_bytes())
	}

	/// Checks if this verification script is from a single signature account.
	///
	/// Returns `true` if this script is from a single signature account, otherwise `false`.
	pub fn is_single_sig(&self) -> bool {
		if self.script.len() != 40 {
			return false;
		}

		let interop_service = &self.script[self.script.len() - 4..]; // Get the last 4 bytes
		let interop_service_hex = interop_service.to_hex_string();

		self.script[0] == OpCode::PUSHDATA1.byte()
			&& self.script[1] == 33
			&& self.script[35] == OpCode::SYSCALL.byte()
			&& interop_service_hex == InteropService::SystemCryptoCheckSig.hash() // Assuming `hash` returns a hex string
	}

	/// Checks if this verification script is from a multi-signature account.
	///
	/// Returns `true` if this script is from a multi-signature account.
	/// Otherwise returns `false`.
	#[doc(hidden)]
	pub fn is_multi_sig(&self) -> bool {
		if self.script.len() < 42 {
			return false;
		}

		let mut reader = Decoder::new(&self.script);

		let threshold = match reader.by_ref().read_push_int() {
			Ok(n) => n,
			Err(_) => return false,
		};
		let threshold_u32 = match threshold.to_u32() {
			Some(value) => value,
			None => return false,
		};
		if !(1..=NeoConstants::MAX_PUBLIC_KEYS_PER_MULTI_SIG).contains(&threshold_u32) {
			return false;
		}

		let mut m: BigInt = BigInt::zero();
		while reader.available() > 0 && reader.by_ref().read_u8() == OpCode::PUSHDATA1.byte() {
			if reader.available() == 0 {
				return false;
			}
			let len = reader.by_ref().read_u8();
			if len != 33 {
				return false;
			}
			let public_key_bytes = match reader.by_ref().read_bytes(33) {
				Ok(bytes) => bytes,
				Err(_) => return false,
			};
			if <Secp256r1PublicKey as Secp256r1PublicKeyExt>::from_bytes(&public_key_bytes).is_err()
			{
				return false;
			}
			m += 1;
			reader.mark();
		}

		if !(m >= threshold && m <= BigInt::from(NeoConstants::MAX_PUBLIC_KEYS_PER_MULTI_SIG)) {
			return false;
		}

		reader.reset();

		match reader.by_ref().read_push_int() {
			Ok(count) if count == m => {},
			_ => return false,
		};
		if reader.available() == 0 || reader.by_ref().read_u8() != OpCode::SYSCALL.byte() {
			return false;
		}

		let service_bytes = match reader.by_ref().read_bytes(4) {
			Ok(bytes) => bytes.to_hex_string(),
			Err(_) => return false,
		};
		let hash = InteropService::SystemCryptoCheckMultiSig.hash(); //.from_hex().unwrap();
		//assert_eq!(service_bytes, hash);
		if service_bytes != hash {
			return false;
		}

		// match reader.by_ref().read_var_int() {
		// 	Ok(v) =>
		// 		if BigInt::from(v) != m {
		// 			return false
		// 		},
		// 	Err(_) => return false,
		// }

		// if reader.by_ref().read_u8() != OpCode::SYSCALL as u8 {
		// 	return false
		// }

		true
	}

	// other methods
	pub fn hash(&self) -> H160 {
		let mut script_hash = self.script.sha256_ripemd160();
		script_hash.reverse();
		H160::from_slice(&script_hash)
	}

	pub fn get_signatures(&self) -> Vec<Secp256r1Signature> {
		let mut reader = Decoder::new(&self.script);
		let mut signatures = vec![];

		while reader.available() > 0 {
			let opcode = reader.read_u8();
			if opcode != OpCode::PUSHDATA1.byte() {
				break;
			}
			if reader.available() == 0 {
				break;
			}
			let len = reader.read_u8() as usize;
			let bytes = match reader.read_bytes(len) {
				Ok(bytes) => bytes,
				Err(_) => break,
			};
			let signature = match Secp256r1Signature::from_bytes(&bytes) {
				Ok(sig) => sig,
				Err(_) => break,
			};
			signatures.push(signature);
		}

		signatures
	}

	pub fn get_public_keys(&self) -> Result<Vec<Secp256r1PublicKey>, BuilderError> {
		if self.is_single_sig() {
			let mut reader = Decoder::new(&self.script);
			reader.by_ref().read_u8(); // skip pushdata1
			let len = reader.by_ref().read_u8(); // skip length
			if len != 33 {
				return Err(BuilderError::InvalidScript(
					"Invalid single-sig verification script".to_string(),
				));
			}

			let point = reader.by_ref().read_bytes(33)?;
			let key = Secp256r1PublicKeyExt::from_bytes(&point)?;
			return Ok(vec![key]);
		}

		if self.is_multi_sig() {
			let mut reader = Decoder::new(&self.script);
			reader.by_ref().read_push_int()?; // skip threshold

			let mut keys = vec![];
			while reader.available() > 0 && reader.by_ref().read_u8() == OpCode::PUSHDATA1.byte() {
				if reader.available() == 0 {
					return Err(BuilderError::InvalidScript(
						"Invalid multi-sig verification script".to_string(),
					));
				}
				let len = reader.by_ref().read_u8();
				if len != 33 {
					return Err(BuilderError::InvalidScript(
						"Invalid multi-sig verification script".to_string(),
					));
				}
				let point = reader.by_ref().read_bytes(33)?;
				keys.push(Secp256r1PublicKeyExt::from_bytes(&point)?);
			}

			return Ok(keys);
		}

		Err(BuilderError::InvalidScript("Invalid verification script".to_string()))
	}

	pub fn get_signing_threshold(&self) -> Result<usize, BuilderError> {
		if self.is_single_sig() {
			Ok(1)
		} else if self.is_multi_sig() {
			let reader = &mut Decoder::new(&self.script);
			reader
				.by_ref()
				.read_push_int()?
				.to_usize()
				.ok_or_else(|| BuilderError::InvalidScript("Invalid signing threshold".to_string()))
		//Ok(reader.by_ref().read_bigint()?.to_usize().unwrap())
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
		Ok(writer.to_bytes())
	}
}

impl NeoSerializable for VerificationScript {
	type Error = BuilderError;

	fn size(&self) -> usize {
		var_size(self.script.len()) + self.script.len()
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(
				error = ?err,
				"Failed to serialize verification script via safe path; falling back to legacy encoder"
			);
			if let Err(legacy_err) = writer.write_var_bytes(&self.script) {
				tracing::warn!(error = %legacy_err, "Failed to encode verification script");
			}
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error> {
		let script =
			reader.read_var_bytes_bounded(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)?;
		Ok(Self { script })
	}
	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(
				error = ?err,
				"Failed to serialize verification script via safe path; falling back to legacy encoder"
			);
			let mut writer = Encoder::new();
			if let Err(legacy_err) = writer.write_var_bytes(&self.script) {
				tracing::warn!(error = %legacy_err, "Failed to encode verification script");
			}
			writer.to_bytes()
		})
	}
}

#[cfg(test)]
mod tests {
	use hex_literal::hex;

	use super::*;
	use crate::neo_crypto::utils::FromHexString;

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

		// Manually deserialize
		let deserialized = VerificationScript::from(serialized[1..].to_vec());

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
