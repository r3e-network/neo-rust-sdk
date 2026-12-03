//! Witness facade: re-exports the canonical node [`Witness`].
//!
//! The node's `Witness` (in `neo3-protocol`) is the C#-exact protocol type:
//! private invocation/verification script bytes with a cached script hash,
//! canonical var-bytes wire encoding and the `{"invocation", "verification"}`
//! base64 JSON form. The SDK-domain constructors (transaction signing,
//! multi-sig assembly, contract witness creation) and the SDK codec surface
//! live in the [`WitnessExt`] extension trait; import it wherever a witness
//! is constructed or encoded.
//!
//! # Example
//!
//! ```
//! use neo3::builder::{Witness, WitnessExt};
//!
//! let witness = Witness::from_scripts(vec![1, 2, 3], vec![4, 5, 6]);
//! assert_eq!(witness.invocation_script(), [1, 2, 3]);
//! assert_eq!(witness.verification_script(), [4, 5, 6]);
//! ```

use crate::{
	Bytes, ContractParameter,
	builder::{
		BuilderError, InvocationScript, ScriptBuilder, ScriptBuilderExt, VerificationScript,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{KeyPair, KeyPairExt, Secp256r1PublicKey, Secp256r1Signature},
};
pub use neo3_protocol::witness::Witness;

/// SDK-domain witness API implemented for the canonical node `Witness`.
pub trait WitnessExt
where
	Self: Sized,
{
	/// Creates a witness from raw invocation and verification script bytes.
	fn from_scripts(invocation_script: Bytes, verification_script: Bytes) -> Self;

	/// Creates a witness from the SDK script wrapper types.
	fn from_scripts_obj(
		invocation_script: InvocationScript,
		verification_script: VerificationScript,
	) -> Self;

	/// Creates a witness signing `message_to_sign` with `key_pair`.
	fn create(message_to_sign: Bytes, key_pair: &KeyPair) -> Result<Self, BuilderError>;

	/// Creates a multi-sig witness, re-ordering `signatures` to match the
	/// public-key order produced by [`VerificationScript::from_multi_sig`].
	fn create_multi_sig_witness(
		signing_threshold: u8,
		signatures: Vec<(Secp256r1PublicKey, Secp256r1Signature)>,
		public_keys: Vec<Secp256r1PublicKey>,
	) -> Result<Self, BuilderError>;

	/// Creates a multi-sig witness from pre-ordered signatures and a
	/// verification script.
	///
	/// **Important:** Signatures must be ordered to match the public key order in the
	/// verification script. The Neo N3 VM requires this correspondence for
	/// `System.Crypto.CheckMultiSig` to succeed.
	fn create_multi_sig_witness_script(
		signatures: Vec<Secp256r1Signature>,
		verification_script: VerificationScript,
	) -> Result<Self, BuilderError>;

	/// Creates a contract witness whose invocation script pushes `params`.
	fn create_contract_witness(params: Vec<ContractParameter>) -> Result<Self, BuilderError>;

	/// Encodes the witness via the SDK [`Encoder`].
	fn try_encode(&self, writer: &mut Encoder) -> Result<(), BuilderError>;

	/// Encodes the witness to a byte vector via the SDK [`Encoder`].
	fn try_to_array(&self) -> Result<Vec<u8>, BuilderError>;
}

impl WitnessExt for Witness {
	fn from_scripts(invocation_script: Bytes, verification_script: Bytes) -> Self {
		Self::new_with_scripts(invocation_script, verification_script)
	}

	fn from_scripts_obj(
		invocation_script: InvocationScript,
		verification_script: VerificationScript,
	) -> Self {
		Self::new_with_scripts(
			invocation_script.script().clone(),
			verification_script.script().clone(),
		)
	}

	fn create(message_to_sign: Bytes, key_pair: &KeyPair) -> Result<Self, BuilderError> {
		let invocation_script =
			InvocationScript::from_message_and_key_pair(message_to_sign, key_pair)?;
		let verification_script = VerificationScript::from_public_key(&key_pair.public_key_ref());
		Ok(Self::new_with_scripts(
			invocation_script.script().clone(),
			verification_script.script().clone(),
		))
	}

	fn create_multi_sig_witness(
		signing_threshold: u8,
		signatures: Vec<(Secp256r1PublicKey, Secp256r1Signature)>,
		mut public_keys: Vec<Secp256r1PublicKey>,
	) -> Result<Self, BuilderError> {
		let verification_script =
			VerificationScript::from_multi_sig(public_keys.as_mut_slice(), signing_threshold);
		// public_keys is now sorted by from_multi_sig; reorder signatures to match
		let mut ordered_sigs = Vec::new();
		for pk in &public_keys {
			if let Some((_, sig)) = signatures.iter().find(|(k, _)| k == pk) {
				ordered_sigs.push(sig.clone());
			}
		}
		Self::create_multi_sig_witness_script(ordered_sigs, verification_script)
	}

	fn create_multi_sig_witness_script(
		signatures: Vec<Secp256r1Signature>,
		verification_script: VerificationScript,
	) -> Result<Self, BuilderError> {
		let threshold = verification_script.get_signing_threshold()?;
		if signatures.len() < threshold {
			return Err(BuilderError::SignerConfiguration(
				"Not enough signatures provided for the required signing threshold.".to_string(),
			));
		}

		let invocation_script = InvocationScript::from_signatures(&signatures[..threshold]);
		Ok(Self::new_with_scripts(
			invocation_script.script().clone(),
			verification_script.script().clone(),
		))
	}

	fn create_contract_witness(params: Vec<ContractParameter>) -> Result<Self, BuilderError> {
		if params.is_empty() {
			return Ok(Self::new());
		}

		let mut builder = ScriptBuilder::new();
		for param in params {
			builder.push_param(&param).map_err(|e| {
				BuilderError::IllegalArgument(format!("Failed to push parameter: {}", e))
			})?;
		}
		let invocation_script = builder.to_bytes();

		Ok(Self::new_with_scripts(invocation_script, Vec::new()))
	}

	fn try_encode(&self, writer: &mut Encoder) -> Result<(), BuilderError> {
		// The node bounds each witness script at 1024 bytes (canonical
		// `MAX_INVOCATION_SCRIPT`/`MAX_VERIFICATION_SCRIPT`); align the SDK
		// to the same wire limit.
		for (name, script) in
			[("invocation", self.invocation_script()), ("verification", self.verification_script())]
		{
			if script.len() > NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize {
				return Err(BuilderError::InvalidScript(format!(
					"{name} script exceeds maximum witness script size of {} bytes",
					NeoConstants::MAX_WITNESS_SCRIPT_SIZE
				)));
			}
		}
		// Wire encoding is the canonical var-bytes pair (byte-identical to the
		// node's `Serializable` implementation; the SDK codec's var-int tables
		// delegate to the same canonical `neo-io` implementation).
		for script in [self.invocation_script(), self.verification_script()] {
			writer.write_var_bytes(script).map_err(|err| {
				BuilderError::InvalidScript(format!("Failed to encode witness script: {}", err))
			})?;
		}
		Ok(())
	}

	fn try_to_array(&self) -> Result<Vec<u8>, BuilderError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.to_bytes())
	}
}

impl NeoSerializable for Witness {
	type Error = BuilderError;

	fn size(&self) -> usize {
		self.size()
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(
				error = ?err,
				"Failed to serialize witness via safe path; falling back to legacy encoder"
			);
			for script in [self.invocation_script(), self.verification_script()] {
				if let Err(legacy_err) = writer.write_var_bytes(script) {
					tracing::warn!(error = %legacy_err, "Failed to encode witness script");
				}
			}
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error> {
		let invocation = reader
			.read_var_bytes_bounded(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)
			.map_err(|err| {
				BuilderError::InvalidScript(format!("Failed to decode witness: {err}"))
			})?;
		let verification = reader
			.read_var_bytes_bounded(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)
			.map_err(|err| {
				BuilderError::InvalidScript(format!("Failed to decode witness: {err}"))
			})?;
		Ok(Self::new_with_scripts(invocation, verification))
	}

	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(
				error = ?err,
				"Failed to serialize witness via safe path; falling back to legacy encoder"
			);
			let mut writer = Encoder::new();
			for script in [self.invocation_script(), self.verification_script()] {
				if let Err(legacy_err) = writer.write_var_bytes(script) {
					tracing::warn!(error = %legacy_err, "Failed to encode witness script");
				}
			}
			writer.to_bytes()
		})
	}
}
