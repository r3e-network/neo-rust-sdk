use std::hash::{Hash, Hasher};

use super::signer::validate_signer_serialization;
use crate::{
	builder::{
		SignerTrait, SignerType, TransactionError, WitnessRule, WitnessScope, hash_rules,
		script_hash_from_uint160, uint160_from_script_hash,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	crypto::{PublicKeyExtension, Secp256r1PublicKey},
	deserialize_scope, deserialize_script_hash, deserialize_vec_script_hash,
	neo_protocol::{Account, AccountTrait},
	neo_types::{deserialize_vec_public_key, serialize_vec_public_key},
	serialize_scope, serialize_script_hash, serialize_vec_script_hash,
};
use getset::{Getters, Setters};
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};
use neo3_protocol::payloads::Signer as CanonicalSigner;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

/// Represents an account signer in the NEO blockchain.
///
/// This struct contains information about the account signer, including
/// the signer hash, scopes, allowed contracts, allowed groups, and witness rules.
#[derive(Debug, Clone, Serialize, Deserialize, Getters, Setters)]
pub struct AccountSigner {
	#[serde(
		serialize_with = "serialize_script_hash",
		deserialize_with = "deserialize_script_hash"
	)]
	pub(crate) signer_hash: H160,
	#[serde(
		rename = "scopes",
		serialize_with = "serialize_scope",
		deserialize_with = "deserialize_scope"
	)]
	pub(crate) scope: WitnessScope,
	#[serde(
		serialize_with = "serialize_vec_script_hash",
		deserialize_with = "deserialize_vec_script_hash"
	)]
	pub(crate) allowed_contracts: Vec<H160>,
	#[serde(
		serialize_with = "serialize_vec_public_key",
		deserialize_with = "deserialize_vec_public_key"
	)]
	pub(crate) allowed_groups: Vec<Secp256r1PublicKey>,
	rules: Vec<WitnessRule>,
	#[getset(get = "pub")]
	pub account: Account,
}

impl AccountSigner {
	/// Creates a new `AccountSigner` with no scope.
	///
	/// # Arguments
	///
	/// * `account` - The account to create the signer for.
	pub fn none(account: &Account) -> Result<Self, TransactionError> {
		Ok(Self::new(account, WitnessScope::NONE))
	}

	/// Creates a new `AccountSigner` with the "Called By Entry" scope.
	///
	/// # Arguments
	///
	/// * `account` - The account to create the signer for.
	pub fn called_by_entry(account: &Account) -> Result<Self, TransactionError> {
		Ok(Self::new(account, WitnessScope::CALLED_BY_ENTRY))
	}

	/// Creates a new `AccountSigner` with the "Global" scope.
	///
	/// # Arguments
	///
	/// * `account` - The account to create the signer for.
	pub fn global(account: &Account) -> Result<Self, TransactionError> {
		Ok(Self::new(account, WitnessScope::GLOBAL))
	}

	/// Checks if the account is a multi-signature account.
	pub fn is_multi_sig(&self) -> bool {
		matches!(&self.account.verification_script(), Some(script) if script.is_multi_sig())
	}

	/// Returns the script hash of the account.
	pub fn get_script_hash(&self) -> H160 {
		self.account.get_script_hash()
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
	/// of [`AccountSigner::to_canonical`]).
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
			account: Account::from(signer_hash),
		}
	}
}

impl NeoSerializable for AccountSigner {
	type Error = TransactionError;

	/// Size of the canonical wire encoding (`neo3_protocol::Signer`).
	fn size(&self) -> usize {
		Serializable::size(&self.to_canonical())
	}

	/// Encodes through the canonical wire codec (`neo3_protocol::Signer`).
	fn encode(&self, writer: &mut Encoder) {
		let mut binary_writer = BinaryWriter::new();
		if let Err(err) = Serializable::serialize(&self.to_canonical(), &mut binary_writer) {
			tracing::warn!(error = %err, "Failed to encode account signer");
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
				"Failed to read account signer: {}",
				err
			))
		})?;
		let mut memory_reader = MemoryReader::new(&bytes);
		let canonical = <CanonicalSigner as Serializable>::deserialize(&mut memory_reader)
			.map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid account signer: {}",
					err
				))
			})?;
		let consumed = bytes.len() - memory_reader.remaining();
		reader.read_bytes(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume account signer: {}",
				err
			))
		})?;
		Ok(Self::from_canonical(canonical))
	}

	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			tracing::warn!(
				error = %err,
				"Failed to serialize account signer via safe path; falling back to legacy encoder"
			);
			let mut writer = Encoder::new();
			self.encode(&mut writer);
			writer.to_bytes()
		})
	}
}

impl PartialEq for AccountSigner {
	fn eq(&self, other: &Self) -> bool {
		self.signer_hash == other.signer_hash
			&& self.scope == other.scope
			&& self.allowed_contracts == other.allowed_contracts
			&& self.allowed_groups == other.allowed_groups
			&& self.rules == other.rules
		// && self.account == other.account
	}
}

impl Hash for AccountSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.signer_hash.hash(state);
		self.scope.hash(state);
		self.allowed_contracts.hash(state);
		for group in self.allowed_groups.iter() {
			group.to_vec().hash(state);
		}
		// self.allowed_groups.to_vec().hash(state);
		hash_rules(&self.rules, state);
		// self.account.hash(state);
		// self.scope.hash(state);
	}
}

impl SignerTrait for AccountSigner {
	fn get_type(&self) -> SignerType {
		SignerType::AccountSigner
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

impl AccountSigner {
	pub fn new(account: &Account, scope: WitnessScope) -> Self {
		Self {
			signer_hash: account.get_script_hash(),
			scope,
			allowed_contracts: vec![],
			allowed_groups: vec![],
			rules: vec![],
			account: account.clone(),
		}
	}

	pub fn none_hash160(account_hash: H160) -> Result<Self, TransactionError> {
		let account = Account::from(account_hash);
		Ok(Self::new(&account, WitnessScope::NONE))
	}

	pub fn called_by_entry_hash160(account_hash: H160) -> Result<Self, TransactionError> {
		let account = Account::from(account_hash);
		Ok(Self::new(&account, WitnessScope::CALLED_BY_ENTRY))
	}

	pub fn global_hash160(account_hash: H160) -> Result<Self, TransactionError> {
		let account = Account::from(account_hash);
		Ok(Self::new(&account, WitnessScope::GLOBAL))
	}
}
