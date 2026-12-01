use std::hash::{Hash, Hasher};

use super::signer::validate_signer_serialization;
use crate::{
	builder::{
		BuilderError, SignerTrait, SignerType, TransactionError, WitnessRule, WitnessScope,
		hash_rules,
	},
	codec::{Decoder, Encoder, NeoSerializable, VarSizeTrait},
	config::NeoConstants,
	crypto::Secp256r1PublicKey,
	deserialize_scope, deserialize_script_hash, deserialize_vec_script_hash_option,
	neo_types::{deserialize_vec_public_key_option, serialize_vec_public_key_option},
	serialize_scope, serialize_script_hash, serialize_vec_script_hash_option,
};
use lazy_static::lazy_static;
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

	/// Calculates the size of the serialized `TransactionSigner`.
	fn size(&self) -> usize {
		let mut size = (NeoConstants::HASH160_SIZE + 1) as usize;
		if self.scope.contains(WitnessScope::CUSTOM_CONTRACTS) {
			size += self.get_allowed_contracts().var_size();
		}
		if self.scope.contains(WitnessScope::CUSTOM_GROUPS) {
			size += self.get_allowed_groups().var_size();
		}

		if self.scope.contains(WitnessScope::WITNESS_RULES) {
			size += self.get_rules().var_size();
		}

		size
	}

	/// Encodes the `TransactionSigner` into bytes.
	fn encode(&self, writer: &mut Encoder) {
		writer.write_serializable_fixed(self.get_signer_hash());
		writer.write_u8(self.scope.to_byte());
		if self.scope.contains(WitnessScope::CUSTOM_CONTRACTS)
			&& let Err(e) = writer.write_serializable_variable_list(self.get_allowed_contracts())
		{
			tracing::warn!(error = %e, "Failed to encode transaction signer allowed contracts");
		}
		if self.scope.contains(WitnessScope::CUSTOM_GROUPS)
			&& let Err(e) = writer.write_serializable_variable_list(self.get_allowed_groups())
		{
			tracing::warn!(error = %e, "Failed to encode transaction signer allowed groups");
		}
		if self.scope.contains(WitnessScope::WITNESS_RULES)
			&& let Err(e) = writer.write_serializable_variable_list(self.get_rules())
		{
			tracing::warn!(error = %e, "Failed to encode transaction signer rules");
		}
	}

	/// Decodes a `TransactionSigner` from bytes.
	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		fn read_bounded_list<T: NeoSerializable>(
			reader: &mut Decoder,
			max_len: usize,
			item_name: &str,
		) -> Result<Vec<T>, TransactionError> {
			let len = reader.read_var_int()?;
			let len: usize = len.try_into().map_err(|_| {
				crate::codec::CodecError::InvalidEncoding("Invalid list length".into())
			})?;

			if len > max_len {
				return Err(BuilderError::SignerConfiguration(format!(
					"A signer's scope can only contain {} {}. The input data contained {} {}.",
					max_len, item_name, len, item_name
				))
				.into());
			}

			let mut items = Vec::with_capacity(len);
			for _ in 0..len {
				items.push(reader.read_serializable::<T>()?);
			}
			Ok(items)
		}

		let mut signer = TransactionSigner::default();
		signer.set_signer_hash(reader.read_serializable()?);
		let scope = WitnessScope::from_byte(reader.read_u8_safe()?)
			.ok_or(TransactionError::InvalidTransaction)?;
		validate_scope(scope)?;
		signer.set_scope(scope);
		if signer.get_scope().contains(WitnessScope::CUSTOM_CONTRACTS) {
			signer.allowed_contracts = Some(read_bounded_list::<H160>(
				reader,
				NeoConstants::MAX_SIGNER_SUBITEMS as usize,
				"allowed contracts",
			)?);
		}
		if signer.get_scope().contains(WitnessScope::CUSTOM_GROUPS) {
			signer.allowed_groups = Some(read_bounded_list::<Secp256r1PublicKey>(
				reader,
				NeoConstants::MAX_SIGNER_SUBITEMS as usize,
				"allowed contract groups",
			)?);
		}
		if signer.get_scope().contains(WitnessScope::WITNESS_RULES) {
			signer.rules = Some(read_bounded_list::<WitnessRule>(
				reader,
				NeoConstants::MAX_SIGNER_SUBITEMS as usize,
				"rules",
			)?);
		}
		Ok(signer)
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
