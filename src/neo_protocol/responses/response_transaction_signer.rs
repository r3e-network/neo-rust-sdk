use crate::{
	builder::{SignerTrait, SignerType, WitnessRule, WitnessScope, hash_rules},
	crypto::Secp256r1PublicKey,
	deserialize_scope, deserialize_script_hash, deserialize_vec_script_hash,
	neo_types::{deserialize_vec_public_key, serialize_vec_public_key},
	serialize_scope, serialize_script_hash, serialize_vec_script_hash,
};
use neo3::TypeError;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// A transaction signer as returned by the RPC `getblock` responses.
///
/// This mirrors the JSON structure used by the Neo node when describing the
/// signers attached to a transaction, including the witness scope, the
/// contracts and groups the signer is allowed to act for, and any witness
/// rules that further constrain the signer.
#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RTransactionSigner {
	/// The script hash of the account that is the signer.
	#[serde(rename = "account")]
	#[serde(serialize_with = "serialize_script_hash")]
	#[serde(deserialize_with = "deserialize_script_hash")]
	pub account: H160,

	/// The witness scope that describes what the signer is allowed to sign for.
	#[serde(rename = "scopes", default)]
	#[serde(serialize_with = "serialize_scope")]
	#[serde(deserialize_with = "deserialize_scope")]
	pub scope: WitnessScope,

	/// The list of contract script hashes the signer is explicitly allowed to
	/// invoke. An empty list means no contract-specific restriction.
	#[serde(rename = "allowedcontracts", default)]
	#[serde(serialize_with = "serialize_vec_script_hash")]
	#[serde(deserialize_with = "deserialize_vec_script_hash")]
	pub allowed_contracts: Vec<H160>,

	/// The list of public keys (group identifiers) the signer is allowed to
	/// act on behalf of. An empty list means no group-specific restriction.
	#[serde(rename = "allowedgroups", default)]
	#[serde(serialize_with = "serialize_vec_public_key")]
	#[serde(deserialize_with = "deserialize_vec_public_key")]
	pub allowed_groups: Vec<Secp256r1PublicKey>,

	/// Additional witness rules that further constrain what the signer may
	/// sign. An empty list means no additional rules.
	#[serde(rename = "rules", default)]
	// #[serde(default)]
	pub rules: Vec<WitnessRule>,
}

impl Hash for RTransactionSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.account.hash(state);
		self.scope.hash(state);
		self.allowed_contracts.hash(state);
		self.allowed_groups.hash(state);
		hash_rules(&self.rules, state);
	}
}

impl RTransactionSigner {
	/// Creates a new `RTransactionSigner` with the given account and scope and
	/// with no allowed contracts, allowed groups or witness rules.
	pub fn new(account: H160, scope: WitnessScope) -> Self {
		Self { account, scope, allowed_contracts: vec![], allowed_groups: vec![], rules: vec![] }
	}

	/// Creates a new `RTransactionSigner` with all fields specified.
	pub fn new_full(
		account: H160,
		scope: WitnessScope,
		allowed_contracts: Vec<H160>,
		allowed_groups: Vec<Secp256r1PublicKey>,
		rules: Vec<WitnessRule>,
	) -> Self {
		Self { account, scope, allowed_contracts, allowed_groups, rules }
	}

	/// Returns the first allowed contract.
	///
	/// Returns an error if no allowed contracts are present.
	pub fn get_first_allowed_contract(&self) -> Result<&H160, TypeError> {
		if self.allowed_contracts.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This transaction signer does not allow any specific contract.".to_string(),
			));
		}
		self.get_allowed_contract(0)
	}

	/// Returns the allowed contract at the given index.
	///
	/// Returns an error if `index` is out of bounds.
	pub fn get_allowed_contract(&self, index: usize) -> Result<&H160, TypeError> {
		if index >= self.allowed_contracts.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This transaction signer only allows {} contracts. Tried to access index {}.",
				self.allowed_contracts.len(),
				index
			)));
		}
		Ok(&self.allowed_contracts[index])
	}

	/// Returns the first allowed group.
	///
	/// Returns an error if no allowed groups are present.
	pub fn get_first_allowed_group(&self) -> Result<&Secp256r1PublicKey, TypeError> {
		if self.allowed_groups.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This transaction signer does not allow any specific group.".to_string(),
			));
		}
		self.get_allowed_group(0)
	}

	/// Returns the allowed group at the given index.
	///
	/// Returns an error if `index` is out of bounds.
	pub fn get_allowed_group(&self, index: usize) -> Result<&Secp256r1PublicKey, TypeError> {
		if index >= self.allowed_groups.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This transaction signer only allows {} groups. Tried to access index {}.",
				self.allowed_groups.len(),
				index
			)));
		}
		Ok(&self.allowed_groups[index])
	}

	/// Returns the first witness rule.
	///
	/// Returns an error if no witness rules are present.
	pub fn get_first_rule(&self) -> Result<&WitnessRule, TypeError> {
		if self.rules.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This transaction signer does not have any witness rules.".to_string(),
			));
		}
		self.get_rule(0)
	}

	/// Returns the witness rule at the given index.
	///
	/// Returns an error if `index` is out of bounds.
	pub fn get_rule(&self, index: usize) -> Result<&WitnessRule, TypeError> {
		if index >= self.rules.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This transaction signer only has {} witness rules. Tried to access index {}.",
				self.rules.len(),
				index
			)));
		}
		Ok(&self.rules[index])
	}
}

impl SignerTrait for RTransactionSigner {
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
