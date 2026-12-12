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
use neo3_codec::{MemoryReader, Serializable};
use neo3_protocol::payloads::Signer as CanonicalSigner;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// Represents a contract signer in the NEO blockchain.
///
/// This struct contains information about the contract signer, including
/// the signer hash, scopes, allowed contracts, allowed groups, and witness rules.
#[derive(Debug, Clone, Serialize, PartialEq, Getters, Setters)]
pub struct ContractSigner {
	#[serde(serialize_with = "serialize_script_hash")]
	signer_hash: H160,
	#[serde(rename = "scopes", serialize_with = "serialize_scope")]
	scope: WitnessScope,
	#[serde(serialize_with = "serialize_vec_script_hash")]
	allowed_contracts: Vec<H160>,
	#[serde(serialize_with = "serialize_vec_public_key")]
	allowed_groups: Vec<Secp256r1PublicKey>,
	rules: Vec<WitnessRule>,
	/// Parameters in VM push order, last method argument first.
	#[getset(get = "pub")]
	verify_params: Vec<ContractParameter>,
	// Preserve the legacy standalone JSON field. The wire format uses signer_hash.
	#[serde(serialize_with = "serialize_script_hash")]
	contract_hash: H160,
}

impl<'de> Deserialize<'de> for ContractSigner {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Fields {
			#[serde(deserialize_with = "deserialize_script_hash")]
			signer_hash: H160,
			#[serde(rename = "scopes", deserialize_with = "deserialize_scope")]
			scope: WitnessScope,
			#[serde(deserialize_with = "deserialize_vec_script_hash")]
			allowed_contracts: Vec<H160>,
			#[serde(deserialize_with = "deserialize_vec_public_key")]
			allowed_groups: Vec<Secp256r1PublicKey>,
			rules: Vec<WitnessRule>,
			verify_params: Vec<ContractParameter>,
			#[serde(
				default,
				deserialize_with = "crate::neo_types::deserialize_script_hash_option"
			)]
			contract_hash: Option<H160>,
		}
		let fields = Fields::deserialize(deserializer)?;
		if fields.contract_hash.is_some_and(|hash| hash != fields.signer_hash) {
			return Err(serde::de::Error::custom("Contract hash must match the signer hash"));
		}
		let signer = Self {
			signer_hash: fields.signer_hash,
			contract_hash: fields.signer_hash,
			scope: fields.scope,
			allowed_contracts: fields.allowed_contracts,
			allowed_groups: fields.allowed_groups,
			rules: fields.rules,
			verify_params: fields.verify_params,
		};
		validate_signer_serialization(&signer).map_err(serde::de::Error::custom)?;
		Ok(signer)
	}
}

impl Hash for ContractSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.signer_hash.hash(state);
		self.scope.hash(state);
		self.allowed_contracts.hash(state);
		self.allowed_groups.hash(state);
		hash_rules(&self.rules, state);
		self.verify_params.hash(state);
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
		self.contract_hash = signer_hash;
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
	/// * `verify_params` - Verification parameters in VM push order, last method argument first.
	pub fn called_by_entry(contract_hash: H160, verify_params: &[ContractParameter]) -> Self {
		Self::new(contract_hash, WitnessScope::CALLED_BY_ENTRY, verify_params.to_vec())
	}

	/// Creates a new `ContractSigner` with the "Global" scope.
	///
	/// # Arguments
	///
	/// * `contract_hash` - The hash of the contract.
	/// * `verify_params` - Verification parameters in VM push order, last method argument first.
	pub fn global(contract_hash: H160, verify_params: &[ContractParameter]) -> Self {
		Self::new(contract_hash, WitnessScope::GLOBAL, verify_params.to_vec())
	}

	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError> {
		validate_signer_serialization(self)?;
		super::signer::write_signer(self.to_canonical(), writer)
	}

	pub fn try_to_array(&self) -> Result<Vec<u8>, TransactionError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.into_bytes())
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
	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode contract signer");
		}
	}

	/// Decodes through the canonical wire codec (`neo3_protocol::Signer`).
	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		// Parse with the canonical codec directly from the unread slice, then
		// advance the real decoder by exactly the bytes the signer used.
		let bytes = reader.remaining_slice();
		let mut memory_reader = MemoryReader::new(bytes);
		let canonical = <CanonicalSigner as Serializable>::deserialize(&mut memory_reader)
			.map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid contract signer: {}",
					err
				))
			})?;
		let consumed = bytes.len() - memory_reader.remaining();
		reader.advance(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume contract signer: {}",
				err
			))
		})?;
		Ok(Self::from_canonical(canonical))
	}

	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to encode contract signer");
			Vec::new()
		})
	}
}
