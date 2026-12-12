use std::hash::Hash;

use crate::{
	OpCode,
	builder::{BuilderError, ScriptBuilder, ScriptBuilderExt},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{KeyPair, KeyPairExt, Secp256r1Signature},
	var_size,
};
use getset::{Getters, Setters};
use serde::{Deserialize, Serialize};

/// An invocation script is part of a witness and is simply a sequence of neo-vm instructions.
///
/// The invocation script usually is the input to the verification script.
///
/// In most cases it will contain a signature that is checked in the verification script.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Getters, Setters, Serialize, Deserialize)]
pub struct InvocationScript {
	/// This invocation script as a byte array
	#[getset(get = "pub", set = "pub")]
	script: Vec<u8>,
}

impl Default for InvocationScript {
	fn default() -> Self {
		Self::new()
	}
}

impl InvocationScript {
	/// Import exactly one length-prefixed witness script. Reject non-minimal
	/// lengths, oversize scripts, truncated input and trailing bytes.
	pub fn try_from_serialized_script(bytes: &[u8]) -> Result<Self, BuilderError> {
		Ok(Self { script: super::witness::decode_script_payload(bytes)? })
	}

	/// Consume this wrapper and return the original script without a length prefix.
	pub fn into_script(self) -> Vec<u8> {
		self.script
	}

	/// Constructs an empty invocation script.
	pub fn new() -> Self {
		Self { script: Vec::new() }
	}

	/// Creates an invocation script with the given script.
	///
	/// It is recommended to use `InvocationScript::from_signature` or `InvocationScript::from_message_and_key_pair`
	/// when you need a signature invocation script.
	///
	/// # Arguments
	///
	/// * `script` - The script as a byte array
	pub fn new_with_script(script: Vec<u8>) -> Self {
		Self { script }
	}

	/// Compatibility parser for both raw and length-prefixed scripts.
	/// Use `new_with_script` for known raw input or `try_from_serialized_script`
	/// for a complete length-prefixed input that must pass validation.
	pub fn from_serialized_script(mut script: Vec<u8>) -> Self {
		let mut decoder = Decoder::new(&script);
		if let Ok(payload) = decoder.read_var_bytes_ref(usize::MAX)
			&& decoder.available() == 0
		{
			script.drain(..script.len() - payload.len());
		}
		Self::new_with_script(script)
	}

	/// Creates an invocation script from the given signature.
	///
	/// # Arguments
	///
	/// * `signature` - The signature to use in the script
	///
	/// # Returns
	///
	/// The constructed invocation script
	pub fn from_signature(signature: Secp256r1Signature) -> Self {
		let mut script = ScriptBuilder::new();
		let signature_bytes = signature.to_bytes();
		script.push_data(signature_bytes.to_vec());
		Self { script: script.to_bytes() }
	}

	/// Creates an invocation script from the signature of the given message signed with the given key pair.
	///
	/// # Arguments
	///
	/// * `message` - The message to sign
	/// * `key_pair` - The key to use for signing
	///
	/// # Returns
	///
	/// The constructed invocation script
	pub fn from_message_and_key_pair(
		message: Vec<u8>,
		key_pair: &KeyPair,
	) -> Result<Self, BuilderError> {
		Self::sign_message(&message, key_pair)
	}

	pub(super) fn sign_message(message: &[u8], key_pair: &KeyPair) -> Result<Self, BuilderError> {
		let signature = key_pair
			.private_key_ref()
			.map_err(|e| BuilderError::IllegalState(format!("No private key: {e}")))?
			.sign_tx(message)?;
		Ok(Self::from_signature(signature))
	}

	/// Constructs an invocation script from the given signatures.
	///
	/// # Arguments
	///
	/// * `signatures` - The signatures
	///
	/// # Returns
	///
	/// The invocation script
	pub fn from_signatures(signatures: &[Secp256r1Signature]) -> Self {
		let mut builder = ScriptBuilder::new();
		for signature in signatures {
			let signature_bytes = signature.to_bytes();
			builder.push_data(signature_bytes.to_vec());
		}
		Self { script: builder.to_bytes() }
	}

	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), BuilderError> {
		// The node bounds witness scripts at 1024 bytes (canonical
		// `MAX_INVOCATION_SCRIPT`); align the SDK to the same wire limit.
		if self.script.len() > NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize {
			return Err(BuilderError::InvalidScript(format!(
				"invocation script exceeds maximum witness script size of {} bytes",
				NeoConstants::MAX_WITNESS_SCRIPT_SIZE
			)));
		}

		writer.write_var_bytes(&self.script).map_err(|err| {
			BuilderError::InvalidScript(format!("Failed to encode invocation script: {}", err))
		})?;

		Ok(())
	}

	pub fn try_to_array(&self) -> Result<Vec<u8>, BuilderError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.into_bytes())
	}
}

impl InvocationScript {
	/// Read consecutive 64-byte signature pushes. Reject any malformed suffix.
	/// This checks the instruction layout only.
	pub fn try_get_signatures(&self) -> Result<Vec<Secp256r1Signature>, BuilderError> {
		decode_signatures(&self.script)
	}

	/// Return an empty list if the script is not entirely made of signature pushes.
	pub fn get_signatures(&self) -> Vec<Secp256r1Signature> {
		self.try_get_signatures().unwrap_or_default()
	}
}

pub(super) fn decode_signatures(script: &[u8]) -> Result<Vec<Secp256r1Signature>, BuilderError> {
	const SIZE: usize = NeoConstants::SIGNATURE_SIZE as usize;
	let (chunks, remainder) = script.as_chunks::<{ SIZE + 2 }>();
	if !remainder.is_empty() {
		return Err(BuilderError::InvalidScript("Incomplete signature push".into()));
	}
	chunks
		.iter()
		.enumerate()
		.map(|(index, chunk)| {
			if chunk[0] != OpCode::PUSHDATA1.byte() || chunk[1] as usize != SIZE {
				return Err(BuilderError::InvalidScript(format!(
					"Invalid signature push at index {index}"
				)));
			}
			Ok(Secp256r1Signature::from_bytes(&chunk[2..])?)
		})
		.collect()
}

impl NeoSerializable for InvocationScript {
	type Error = BuilderError;

	fn size(&self) -> usize {
		var_size(self.script.len()) + self.script.len()
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode invocation script");
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error> {
		let script =
			reader.read_var_bytes_bounded(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)?;
		Ok(Self { script })
	}
	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to encode invocation script");
			Vec::new()
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	use crate::neo_crypto::utils::ToHexString;

	#[test]
	fn test_from_message_and_key_pair() {
		let message = vec![0u8; 10];
		let key_pair = KeyPair::generate().unwrap();
		let script =
			InvocationScript::from_message_and_key_pair(message.clone(), &key_pair).unwrap();
		let expected_signature = key_pair.private_key_ref().unwrap().sign_tx(&message).unwrap();
		let expected = format!(
			"{}40{}",
			OpCode::PUSHDATA1.to_hex_string(),
			hex::encode(expected_signature.to_bytes())
		);
		assert_eq!(hex::decode(&expected).unwrap(), script.script);
		assert_eq!(hex::decode(format!("42{}", expected)).unwrap(), script.to_array());
	}

	#[test]
	fn test_serialize_random_invocation_script() {
		let message = vec![1; 10];
		let script = InvocationScript::new_with_script(message.clone());
		assert_eq!(message, script.script);
	}

	#[test]
	fn test_deserialize_custom_invocation_script() {
		let message = vec![1; 256];
		let script = format!("{}0001{}", OpCode::PUSHDATA2.to_hex_string(), hex::encode(&message));
		let serialized_script = format!("FD0301{}", script);
		let deserialized =
			InvocationScript::from_serialized_script(hex::decode(&serialized_script).unwrap());
		assert_eq!(deserialized.script, hex::decode(&script).unwrap());
	}

	#[test]
	fn test_deserialize_signature_invocation_script() {
		let message = vec![0u8; 10];
		let key_pair = KeyPair::generate().unwrap();
		let signature = key_pair.private_key_ref().unwrap().sign_tx(&message).unwrap();
		let script =
			format!("{}40{}", OpCode::PUSHDATA1.to_hex_string(), hex::encode(signature.to_bytes()));
		let deserialized =
			InvocationScript::from_serialized_script(hex::decode(format!("42{}", script)).unwrap());
		assert_eq!(deserialized.script, hex::decode(&script).unwrap());
	}

	#[test]
	fn test_size() {
		let script = hex::decode("147e5f3c929dd830d961626551dbea6b70e4b2837ed2fe9089eed2072ab3a655523ae0fa8711eee4769f1913b180b9b3410bbb2cf770f529c85f6886f22cbaaf").unwrap();
		let s = InvocationScript::new_with_script(script);
		assert_eq!(s.size(), 65);
	}

	#[test]
	fn test_get_signatures() {
		let message = vec![0u8; 10];
		let key_pair = KeyPair::generate().unwrap();
		let signature = key_pair.private_key_ref().unwrap().sign_tx(&message).unwrap();
		let inv = InvocationScript::from_signatures(&[
			signature.clone(),
			signature.clone(),
			signature.clone(),
		]);
		assert_eq!(inv.try_get_signatures().unwrap(), vec![signature; 3]);
	}

	#[test]
	fn strict_script_import_checks_prefix_width_limits_and_trailing_bytes() {
		use crate::builder::VerificationScript;

		for len in [0, 1, 252, 253, 256, NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize] {
			let raw = vec![0x41; len];
			let mut wire = InvocationScript::new_with_script(raw.clone()).try_to_array().unwrap();
			assert_eq!(
				InvocationScript::try_from_serialized_script(&wire).unwrap().into_script(),
				raw
			);
			assert_eq!(
				VerificationScript::try_from_serialized_script(&wire).unwrap().into_script(),
				raw
			);
			wire.push(0);
			assert!(InvocationScript::try_from_serialized_script(&wire).is_err());
			assert!(VerificationScript::try_from_serialized_script(&wire).is_err());
		}
		let mut oversized = Encoder::new();
		oversized
			.write_var_bytes(&vec![0x41; NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize + 1])
			.unwrap();
		for bad in
			[&[][..], &[1], &[0xfd, 1, 0, 0x41], &[0xfe, 255, 255, 255, 255], oversized.as_bytes()]
		{
			assert!(InvocationScript::try_from_serialized_script(bad).is_err());
			assert!(VerificationScript::try_from_serialized_script(bad).is_err());
		}
	}

	#[test]
	fn malformed_signature_tail_never_returns_a_partial_list() {
		let signature = Secp256r1Signature::from_bytes(&[1; 64]).unwrap();
		let mut script = InvocationScript::from_signature(signature);
		script.script.push(OpCode::PUSHDATA1.byte());
		assert!(script.try_get_signatures().is_err());
		assert!(script.get_signatures().is_empty());
	}

	#[test]
	fn test_from_serialized_script_accepts_raw_script() {
		let message = vec![0u8; 10];
		let key_pair = KeyPair::generate().unwrap();
		let signature = key_pair.private_key_ref().unwrap().sign_tx(&message).unwrap();
		let script =
			format!("{}40{}", OpCode::PUSHDATA1.to_hex_string(), hex::encode(signature.to_bytes()));
		let raw = hex::decode(&script).unwrap();
		let deserialized = InvocationScript::from_serialized_script(raw.clone());
		assert_eq!(deserialized.script, raw);
	}

	#[test]
	fn test_try_to_array_rejects_oversized_script() {
		// The node bounds witness scripts at 1024 bytes (canonical
		// `MAX_INVOCATION_SCRIPT`).
		let script = InvocationScript::new_with_script(vec![
			0_u8;
			NeoConstants::MAX_WITNESS_SCRIPT_SIZE
				as usize
				+ 1
		]);

		assert!(matches!(
			script.try_to_array(),
			Err(BuilderError::InvalidScript(message))
				if message.contains("invocation script exceeds maximum witness script size")
		));
	}
}
