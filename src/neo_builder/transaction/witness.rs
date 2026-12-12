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
	crypto::{KeyPair, KeyPairExt, Secp256r1PublicKey, Secp256r1PublicKeyExt, Secp256r1Signature},
};
pub use neo3_protocol::witness::Witness;

pub(super) fn contract_invocation(
	params: &[ContractParameter],
) -> Result<ScriptBuilder, BuilderError> {
	let mut builder = ScriptBuilder::new();
	let max = NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize;
	for param in params {
		crate::builder::emit_parameter(&mut builder, param, max)?;
	}
	Ok(builder)
}

pub(super) fn single_sig_witness(
	message: &[u8],
	key_pair: &KeyPair,
) -> Result<Witness, BuilderError> {
	let invocation = InvocationScript::sign_message(message, key_pair)?;
	let verification = VerificationScript::from_public_key(&key_pair.public_key_ref());
	Ok(Witness::from_scripts_obj(invocation, verification))
}

pub(super) fn contract_witness(params: &[ContractParameter]) -> Result<Witness, BuilderError> {
	let invocation = contract_invocation(params)?;
	Ok(Witness::new_with_scripts(invocation.to_bytes(), Vec::new()))
}

pub(super) fn decode_script_payload(bytes: &[u8]) -> Result<Bytes, BuilderError> {
	let mut reader = Decoder::new(bytes);
	let script = reader.read_var_bytes_ref(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize)?;
	if reader.available() != 0 {
		return Err(BuilderError::InvalidScript("Unexpected bytes after witness script".into()));
	}
	Ok(script.to_vec())
}

fn from_ordered_signatures(
	script: VerificationScript,
	threshold: usize,
	signatures: &[Secp256r1Signature],
) -> Result<Witness, BuilderError> {
	let max = NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize;
	if script.script().len() > max || threshold > max / (NeoConstants::SIGNATURE_SIZE as usize + 2)
	{
		return Err(BuilderError::InvalidScript(format!(
			"Multi-sig witness exceeds maximum script size of {max} bytes"
		)));
	}
	let required = signatures.get(..threshold).ok_or_else(|| {
		BuilderError::SignerConfiguration(format!(
			"Multi-sig witness requires {threshold} signatures but only {} valid participant signatures were collected.",
			signatures.len()
		))
	})?;
	Ok(Witness::from_scripts_obj(InvocationScript::from_signatures(required), script))
}

pub(super) fn checked_multi_sig_witness(
	script: &VerificationScript,
	expected_hash: primitive_types::H160,
	account: Option<&crate::neo_protocol::Account>,
	collected: &[(Secp256r1PublicKey, Secp256r1Signature)],
	message: &[u8],
) -> Result<Witness, BuilderError> {
	let (threshold, keys) = checked_multi_sig_parameters(script, expected_hash, account)?;
	assemble_multi_sig_witness(script.clone(), threshold, &keys, collected, Some(message))
}

pub(super) fn checked_multi_sig_parameters(
	script: &VerificationScript,
	expected_hash: primitive_types::H160,
	account: Option<&crate::neo_protocol::Account>,
) -> Result<(usize, Vec<Secp256r1PublicKey>), BuilderError> {
	if script.script().len() > NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize {
		return Err(BuilderError::InvalidScript(
			"Multi-sig verification script exceeds the witness size limit".into(),
		));
	}
	if script.hash() != expected_hash {
		return Err(BuilderError::SignerConfiguration(
			"Multi-sig script does not match the account hash".into(),
		));
	}
	let (threshold, keys) = script.multi_sig_parameters().ok_or_else(|| {
		BuilderError::InvalidScript("Invalid multi-sig verification script".into())
	})?;
	if let Some(account) = account {
		if account.is_locked {
			return Err(BuilderError::SignerConfiguration("Signing account is locked".into()));
		}
		if (account.signing_threshold.is_some() || account.nr_of_participants.is_some())
			&& (account.signing_threshold != Some(threshold as u32)
				|| account.nr_of_participants != Some(keys.len() as u32))
		{
			return Err(BuilderError::SignerConfiguration(
				"Multi-sig account threshold or participant count does not match its script".into(),
			));
		}
	}
	VerificationScript::validate_distinct_keys(&keys)?;
	Ok((threshold, keys))
}

// Walk participants in script order. A duplicate submission cannot count
// twice. With a transaction message, skip signatures for other transactions.
fn assemble_multi_sig_witness(
	script: VerificationScript,
	threshold: usize,
	keys: &[Secp256r1PublicKey],
	signatures: &[(Secp256r1PublicKey, Secp256r1Signature)],
	message: Option<&[u8]>,
) -> Result<Witness, BuilderError> {
	let ordered: Vec<_> = keys
		.iter()
		.filter_map(|key| {
			signatures.iter().find_map(|(participant, signature)| {
				(participant == key
					&& message.is_none_or(|data| key.verify(data, signature).is_ok()))
				.then(|| signature.clone())
			})
		})
		.take(threshold)
		.collect();
	from_ordered_signatures(script, threshold, &ordered)
}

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
	/// This constructor has no message to verify. `TransactionBuilder::sign`
	/// also checks each selected signature against the transaction hash data.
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

	/// Creates a contract witness by pushing the parameters in the supplied order.
	/// Put the last method argument first. The invocation must fit the witness limit.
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
		Self::new_with_scripts(invocation_script.into_script(), verification_script.into_script())
	}

	fn create(message_to_sign: Bytes, key_pair: &KeyPair) -> Result<Self, BuilderError> {
		single_sig_witness(&message_to_sign, key_pair)
	}

	fn create_multi_sig_witness(
		signing_threshold: u8,
		signatures: Vec<(Secp256r1PublicKey, Secp256r1Signature)>,
		mut public_keys: Vec<Secp256r1PublicKey>,
	) -> Result<Self, BuilderError> {
		let script = VerificationScript::try_from_multi_sig(&mut public_keys, signing_threshold)?;
		assemble_multi_sig_witness(
			script,
			signing_threshold as usize,
			&public_keys,
			&signatures,
			None,
		)
	}

	fn create_multi_sig_witness_script(
		signatures: Vec<Secp256r1Signature>,
		verification_script: VerificationScript,
	) -> Result<Self, BuilderError> {
		let (threshold, keys) = verification_script.multi_sig_parameters().ok_or_else(|| {
			BuilderError::InvalidScript("Expected a multi-sig verification script".into())
		})?;
		VerificationScript::validate_distinct_keys(&keys)?;
		from_ordered_signatures(verification_script, threshold, &signatures)
	}

	fn create_contract_witness(params: Vec<ContractParameter>) -> Result<Self, BuilderError> {
		contract_witness(&params)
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
		Ok(writer.into_bytes())
	}
}

impl NeoSerializable for Witness {
	type Error = BuilderError;

	fn size(&self) -> usize {
		self.size()
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode witness");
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
			tracing::warn!(error = %err, "Failed to encode witness");
			Vec::new()
		})
	}
}
