use super::signer::validate_signer_serialization;
use crate::{
	ContractParameter,
	builder::{
		SignerTrait, SignerType, TransactionError, WitnessRule, WitnessScope, hash_rules,
		script_hash_from_uint160, uint160_from_script_hash,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	crypto::Secp256r1PublicKey,
	deserialize_scope, deserialize_script_hash, deserialize_vec_script_hash,
	neo_types::{deserialize_vec_public_key, serialize_vec_public_key},
	serialize_scope, serialize_script_hash, serialize_vec_script_hash,
};
use getset::{Getters, Setters};
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};
use neo3_protocol::payloads::Signer as CanonicalSigner;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// Represents a contract signer in the NEO blockchain.
///
/// This struct contains information about the contract signer, including
/// the signer hash, scopes, allowed contracts, allowed groups, and witness rules.
#[derive(Debug, Clone, Serialize, PartialEq, Deserialize, Getters, Setters)]
pub struct ContractSigner {
	#[serde(
		serialize_with = "serialize_script_hash",
		deserialize_with = "deserialize_script_hash"
	)]
	signer_hash: H160,
	#[serde(
		rename = "scopes",
		serialize_with = "serialize_scope",
		deserialize_with = "deserialize_scope"
	)]
	scope: WitnessScope,
	#[serde(
		serialize_with = "serialize_vec_script_hash",
		deserialize_with = "deserialize_vec_script_hash"
	)]
	allowed_contracts: Vec<H160>,
	#[serde(
		serialize_with = "serialize_vec_public_key",
		deserialize_with = "deserialize_vec_public_key"
	)]
	allowed_groups: Vec<Secp256r1PublicKey>,
	rules: Vec<WitnessRule>,
	#[getset(get = "pub")]
	verify_params: Vec<ContractParameter>,
	#[serde(
		serialize_with = "serialize_script_hash",
		deserialize_with = "deserialize_script_hash"
	)]
	#[serde(skip_deserializing)]
	contract_hash: H160,
}

impl Hash for ContractSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.signer_hash.hash(state);
		self.scope.hash(state);
		// self.allowed_contracts.hash(state);
		// self.allowed_groups.hash(state);
		hash_rules(&self.rules, state);
		self.verify_params.hash(state);
		self.contract_hash.hash(state);
	}
}

impl SignerTrait for ContractSigner {
	fn get_type(&self) -> SignerType {
		SignerType::ContractSigner
	}

	fn get_signer_hash(&self) -> &H160 {
		&self.signer_hash
	}

	fn set_signer_hash(&mut self, signer_hash: H160) {
		self.signer_hash = signer_hash;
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
		&self.allowed_contracts
	}

	fn get_allowed_contracts_mut(&mut self) -> &mut Vec<H160> {
		&mut self.allowed_contracts
	}

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey> {
		&self.allowed_groups
	}

	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey> {
		&mut self.allowed_groups
	}

	fn get_rules(&self) -> &Vec<WitnessRule> {
		&self.rules
	}

	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule> {
		&mut self.rules
	}
}

impl ContractSigner {
	fn new(
		contract_hash: H160,
		scope: WitnessScope,
		verify_params: Vec<ContractParameter>,
	) -> Self {
		Self {
			signer_hash: contract_hash,
			scope,
			allowed_contracts: vec![],
			allowed_groups: vec![],
			rules: vec![],
			verify_params,
			contract_hash,
		}
	}

	/// Creates a new `ContractSigner` with the "Called By Entry" scope.
	///
	/// # Arguments
	///
	/// * `contract_hash` - The hash of the contract.
	/// * `verify_params` - The parameters for contract verification.
	pub fn called_by_entry(contract_hash: H160, verify_params: &[ContractParameter]) -> Self {
		Self::new(contract_hash, WitnessScope::CALLED_BY_ENTRY, verify_params.to_vec())
	}

	/// Creates a new `ContractSigner` with the "Global" scope.
	///
	/// # Arguments
	///
	/// * `contract_hash` - The hash of the contract.
	/// * `verify_params` - The parameters for contract verification.
	pub fn global(contract_hash: H160, verify_params: &[ContractParameter]) -> Self {
		Self::new(contract_hash, WitnessScope::GLOBAL, verify_params.to_vec())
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
			account: uint160_from_script_hash(&self.signer_hash),
			scopes: self.scope,
			allowed_contracts: self
				.allowed_contracts
				.iter()
				.map(uint160_from_script_hash)
				.collect(),
			allowed_groups: self.allowed_groups.clone(),
			rules: self.rules.clone(),
		}
	}

	/// Restores an SDK signer from the canonical node payload (the inverse
	/// of [`ContractSigner::to_canonical`]).
	#[must_use]
	fn from_canonical(signer: CanonicalSigner) -> Self {
		let signer_hash = script_hash_from_uint160(&signer.account);
		Self {
			signer_hash,
			scope: signer.scopes,
			allowed_contracts: signer
				.allowed_contracts
				.iter()
				.map(script_hash_from_uint160)
				.collect(),
			allowed_groups: signer.allowed_groups,
			rules: signer.rules,
			verify_params: vec![],
			contract_hash: signer_hash,
		}
	}
}

impl NeoSerializable for ContractSigner {
	type Error = TransactionError;

	/// Size of the canonical wire encoding (`neo3_protocol::Signer`).
	fn size(&self) -> usize {
		Serializable::size(&self.to_canonical())
	}

	/// Encodes through the canonical wire codec (`neo3_protocol::Signer`).
	fn encode(&self, writer: &mut Encoder) {
		let mut binary_writer = BinaryWriter::new();
		if let Err(err) = Serializable::serialize(&self.to_canonical(), &mut binary_writer) {
			tracing::warn!(error = %err, "Failed to encode contract signer");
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
				"Failed to read contract signer: {}",
				err
			))
		})?;
		let mut memory_reader = MemoryReader::new(&bytes);
		let canonical = <CanonicalSigner as Serializable>::deserialize(&mut memory_reader)
			.map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid contract signer: {}",
					err
				))
			})?;
		let consumed = bytes.len() - memory_reader.remaining();
		reader.read_bytes(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume contract signer: {}",
				err
			))
		})?;
		Ok(Self::from_canonical(canonical))
	}

	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(
				error = %err,
				"Failed to serialize contract signer via safe path; falling back to legacy encoder"
			);
			let mut writer = Encoder::new();
			self.encode(&mut writer);
			writer.to_bytes()
		})
	}
}
