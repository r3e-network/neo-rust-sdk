use std::hash::{Hash, Hasher};

use super::signer::validate_signer_serialization;
use crate::{
	builder::{
		BuilderError, SignerTrait, SignerType, TransactionError, WitnessRule, WitnessScope,
		hash_rules, script_hash_from_uint160, uint160_from_script_hash,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	crypto::Secp256r1PublicKey,
	deserialize_scope, deserialize_script_hash, deserialize_vec_script_hash_option,
	neo_types::{deserialize_vec_public_key_option, serialize_vec_public_key_option},
	serialize_scope, serialize_script_hash, serialize_vec_script_hash_option,
};
use lazy_static::lazy_static;
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};
use neo3_protocol::payloads::Signer as CanonicalSigner;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

lazy_static! {
	static ref EMPTY_CONTRACTS: Vec<H160> = Vec::new();
	static ref EMPTY_GROUPS: Vec<Secp256r1PublicKey> = Vec::new();
	static ref EMPTY_RULES: Vec<WitnessRule> = Vec::new();
}

/// Validates that a witness scope combination is serializable
/// (the global scope cannot be combined with other flags).
fn validate_scope(scope: WitnessScope) -> Result<(), BuilderError> {
	if scope.is_valid() {
		Ok(())
	} else {
		Err(BuilderError::SignerConfiguration(
			"Global scope cannot be combined with other scopes".to_string(),
		))
	}
}

/// Represents a transaction signer in the NEO blockchain.
///
/// This struct contains information about the signer, including the account,
/// scopes, allowed contracts, allowed groups, and witness rules.
#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TransactionSigner {
	#[serde(rename = "account")]
	#[serde(serialize_with = "serialize_script_hash")]
	#[serde(deserialize_with = "deserialize_script_hash")]
	pub account: H160,

	#[serde(rename = "scopes")]
	#[serde(serialize_with = "serialize_scope")]
	#[serde(deserialize_with = "deserialize_scope")]
	pub scope: WitnessScope,

	#[serde(rename = "allowedcontracts")]
	#[serde(serialize_with = "serialize_vec_script_hash_option")]
	#[serde(deserialize_with = "deserialize_vec_script_hash_option")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(default)]
	pub allowed_contracts: Option<Vec<H160>>,

	#[serde(rename = "allowedgroups")]
	#[serde(serialize_with = "serialize_vec_public_key_option")]
	#[serde(deserialize_with = "deserialize_vec_public_key_option")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(default)]
	pub allowed_groups: Option<Vec<Secp256r1PublicKey>>,

	#[serde(rename = "rules")]
	#[serde(default)]
	pub rules: Option<Vec<WitnessRule>>,
}

impl Hash for TransactionSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.account.hash(state);
		self.scope.hash(state);
		self.allowed_contracts.hash(state);
		self.allowed_groups.hash(state);
		// Witness rules are hashed through their canonical binary encoding
		// (the node-owned `WitnessRule` type does not implement `Hash`).
		self.rules.is_some().hash(state);
		hash_rules(self.get_rules(), state);
	}
}

impl TransactionSigner {
	/// Creates a new `TransactionSigner` with basic information.
	///
	/// # Arguments
	///
	/// * `account` - The account hash of the signer.
	/// * `scope` - The witness scope flags for this signer.
	pub fn new(account: H160, scope: WitnessScope) -> Result<Self, BuilderError> {
		validate_scope(scope)?;
		Ok(Self { account, scope, allowed_contracts: None, allowed_groups: None, rules: None })
	}

	/// Creates a new `TransactionSigner` with full information.
	///
	/// # Arguments
	///
	/// * `account` - The account hash of the signer.
	/// * `scope` - The witness scope flags for this signer.
	/// * `allowed_contracts` - The list of allowed contract script hashes.
	/// * `allowed_groups` - The list of allowed group public keys.
	/// * `rules` - The list of witness rules.
	pub fn new_full(
		account: H160,
		scope: WitnessScope,
		allowed_contracts: Vec<H160>,
		allowed_groups: Vec<Secp256r1PublicKey>,
		rules: Vec<WitnessRule>,
	) -> Result<Self, BuilderError> {
		validate_scope(scope)?;
		Ok(Self {
			account,
			scope,
			allowed_contracts: Some(allowed_contracts),
			allowed_groups: Some(allowed_groups),
			rules: Some(rules),
		})
	}

	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError> {
		validate_signer_serialization(self)?;
		self.encode(writer);
		Ok(())
	}

	pub fn try_to_array(&self) -> Result<Vec<u8>, TransactionError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.to_bytes())
	}

	/// Converts this signer into the canonical node payload, mapping the
	/// SDK big-endian script hashes to canonical little-endian `UInt160`s.
	#[must_use]
	pub fn to_canonical(&self) -> CanonicalSigner {
		CanonicalSigner {
			account: uint160_from_script_hash(&self.account),
			scopes: self.scope,
			allowed_contracts: self
				.get_allowed_contracts()
				.iter()
				.map(uint160_from_script_hash)
				.collect(),
			allowed_groups: self.get_allowed_groups().clone(),
			rules: self.get_rules().clone(),
		}
	}

	/// Restores an SDK signer from the canonical node payload (the inverse
	/// of [`TransactionSigner::to_canonical`]).
	#[must_use]
	pub(crate) fn from_canonical(signer: CanonicalSigner) -> Self {
		Self {
			account: script_hash_from_uint160(&signer.account),
			scope: signer.scopes,
			allowed_contracts: Some(
				signer.allowed_contracts.iter().map(script_hash_from_uint160).collect(),
			),
			allowed_groups: Some(signer.allowed_groups),
			rules: Some(signer.rules),
		}
	}
}

impl SignerTrait for TransactionSigner {
	fn get_type(&self) -> SignerType {
		SignerType::TransactionSigner
	}

	fn get_signer_hash(&self) -> &H160 {
		&self.account
	}

	fn set_signer_hash(&mut self, signer_hash: H160) {
		self.account = signer_hash;
	}

	fn get_scope(&self) -> WitnessScope {
		self.scope
	}

	fn get_scope_mut(&mut self) -> &mut WitnessScope {
		&mut self.scope
	}

	fn set_scope(&mut self, scope: WitnessScope) {
		self.scope = scope;
	}

	fn get_allowed_contracts(&self) -> &Vec<H160> {
		self.allowed_contracts.as_ref().unwrap_or(&EMPTY_CONTRACTS)
	}

	fn get_allowed_contracts_mut(&mut self) -> &mut Vec<H160> {
		self.allowed_contracts.get_or_insert_with(Vec::new)
	}

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey> {
		self.allowed_groups.as_ref().unwrap_or(&EMPTY_GROUPS)
	}

	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey> {
		self.allowed_groups.get_or_insert_with(Vec::new)
	}

	fn get_rules(&self) -> &Vec<WitnessRule> {
		self.rules.as_ref().unwrap_or(&EMPTY_RULES)
	}

	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule> {
		self.rules.get_or_insert_with(Vec::new)
	}
}

impl NeoSerializable for TransactionSigner {
	type Error = TransactionError;

	/// Size of the canonical wire encoding (`neo3_protocol::Signer`).
	fn size(&self) -> usize {
		Serializable::size(&self.to_canonical())
	}

	/// Encodes through the canonical wire codec (`neo3_protocol::Signer`).
	fn encode(&self, writer: &mut Encoder) {
		let mut binary_writer = BinaryWriter::new();
		if let Err(err) = Serializable::serialize(&self.to_canonical(), &mut binary_writer) {
			tracing::warn!(error = %err, "Failed to encode transaction signer");
		}
		writer.write_bytes(&binary_writer.into_bytes());
	}

	/// Decodes through the canonical wire codec (`neo3_protocol::Signer`).
	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		// Parse with the canonical codec on a copy of the decoder, then
		// advance the real decoder by exactly the bytes the signer used.
		let mut peek = reader.clone();
		let bytes = peek.read_bytes(peek.available()).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to read transaction signer: {}",
				err
			))
		})?;
		let mut memory_reader = MemoryReader::new(&bytes);
		let canonical = <CanonicalSigner as Serializable>::deserialize(&mut memory_reader)
			.map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid transaction signer: {}",
					err
				))
			})?;
		let consumed = bytes.len() - memory_reader.remaining();
		reader.read_bytes(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume transaction signer: {}",
				err
			))
		})?;
		Ok(Self::from_canonical(canonical))
	}

	/// Converts the `TransactionSigner` into a byte array.
	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(
				error = %err,
				"Failed to serialize transaction signer via safe path; falling back to legacy encoder"
			);
			let writer = &mut Encoder::new();
			self.encode(writer);
			writer.to_bytes()
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_types::ScriptHashExtension;
	use serde_json::json;

	// NeoToken's native contract hash, as the node prints it.
	const NEO_TOKEN: &str = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";

	#[test]
	fn json_account_is_the_node_display_form() {
		// The node parses `account` as a `UInt160` display string; a derived hash
		// (here a key pair's script hash, read from a display text) must travel as
		// that same text, never byte-swapped.
		let account = H160::from_hex(NEO_TOKEN).unwrap();
		let signer = TransactionSigner::new(account, WitnessScope::CALLED_BY_ENTRY).unwrap();
		let wire = serde_json::to_value(&signer).unwrap();
		assert_eq!(wire["account"], json!(NEO_TOKEN));
		assert_eq!(wire["account"], json!(uint160_from_script_hash(&account).to_string()));

		let allowed = H160::from_hex("0x23ba2703c53263e8d6e522dc32203339dcd8eee9").unwrap();
		let scoped = TransactionSigner::new_full(
			account,
			WitnessScope::CUSTOM_CONTRACTS,
			vec![allowed],
			vec![],
			vec![],
		)
		.unwrap();
		let wire = serde_json::to_value(&scoped).unwrap();
		// `allowedcontracts` is bare hex of the same display digits.
		assert_eq!(wire["allowedcontracts"], json!([allowed.to_hex()]));

		// The JSON form and the canonical payload name the same account.
		let back: TransactionSigner = serde_json::from_value(wire).unwrap();
		assert_eq!(back, scoped);
		assert_eq!(back.to_canonical().account.to_string(), NEO_TOKEN);
	}
}
