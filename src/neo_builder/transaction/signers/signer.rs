#![allow(
	clippy::from_over_into,
	clippy::to_string_in_format_args,
	clippy::unnecessary_to_owned,
	clippy::clone_on_copy
)]

use crate::{
	builder::{
		AccountSigner, BuilderError, ContractSigner, TransactionError, TransactionSigner,
		WitnessCondition, WitnessRule, WitnessScope,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::Secp256r1PublicKey,
};
use primitive_types::H160;
use serde::{Deserialize, Serialize, Serializer};
use std::hash::{Hash, Hasher};

use neo3_protocol::payloads::Signer as CanonicalSigner;

/// Represents the type of signer in the NEO blockchain.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SignerType {
	AccountSigner,
	ContractSigner,
	TransactionSigner,
}

/// A trait for common signer operations in the NEO blockchain.
pub trait SignerTrait {
	fn get_type(&self) -> SignerType;

	fn get_signer_hash(&self) -> &H160;

	fn set_signer_hash(&mut self, signer_hash: H160);

	/// Returns the witness scope flags for this signer.
	fn get_scope(&self) -> WitnessScope;
	fn get_scope_mut(&mut self) -> &mut WitnessScope;

	fn set_scope(&mut self, scope: WitnessScope);

	fn get_allowed_contracts(&self) -> &Vec<H160>;

	fn get_allowed_contracts_mut(&mut self) -> &mut Vec<H160>;

	// fn set_allowed_contracts(&mut self, allowed_contracts: Vec<H160>);

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey>;
	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey>;

	fn get_rules(&self) -> &Vec<WitnessRule>;
	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule>;

	// Set allowed contracts
	fn set_allowed_contracts(&mut self, contracts: Vec<H160>) -> Result<(), BuilderError> {
		// Validate
		if self.get_scope().has_flag(WitnessScope::GLOBAL) {
			return Err(BuilderError::SignerConfiguration(
				"Trying to set allowed contracts on a Signer with global scope.".to_string(),
			));
		}

		if self.get_allowed_contracts().len() + contracts.len()
			> NeoConstants::MAX_SIGNER_SUBITEMS as usize
		{
			return Err(BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contracts on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			)));
		}

		// Update state. NONE carries no bits, so combining the flag simply
		// drops it and marks the signer as scoped to the allowed contracts.
		*self.get_scope_mut() |= WitnessScope::CUSTOM_CONTRACTS;

		self.get_allowed_contracts_mut().extend(contracts);

		Ok(())
	}

	// Set allowed groups
	fn set_allowed_groups(&mut self, groups: Vec<Secp256r1PublicKey>) -> Result<(), BuilderError> {
		if self.get_scope().has_flag(WitnessScope::GLOBAL) {
			return Err(BuilderError::SignerConfiguration(
				"Trying to set allowed contract groups on a Signer with global scope.".to_string(),
			));
		}

		if self.get_allowed_groups().len() + groups.len()
			> NeoConstants::MAX_SIGNER_SUBITEMS as usize
		{
			return Err(BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contract groups on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			)));
		}

		*self.get_scope_mut() |= WitnessScope::CUSTOM_GROUPS;

		self.get_allowed_groups_mut().extend(groups);

		Ok(())
	}

	fn set_rules(&mut self, mut rules: Vec<WitnessRule>) -> Result<&mut Self, BuilderError> {
		if !rules.is_empty() {
			if self.get_scope().has_flag(WitnessScope::GLOBAL) {
				return Err(BuilderError::SignerConfiguration(
					"Trying to set witness rules on a Signer with global scope.".to_string(),
				));
			}

			if self.get_rules().len() + rules.len() > NeoConstants::MAX_SIGNER_SUBITEMS as usize {
				return Err(BuilderError::SignerConfiguration(format!(
					"Trying to set more than {} allowed witness rules on a signer.",
					NeoConstants::MAX_SIGNER_SUBITEMS
				)));
			}

			for rule in &rules {
				if !rule.is_valid() {
					return Err(BuilderError::IllegalState(format!(
						"A maximum nesting depth of {} is allowed for witness conditions",
						WitnessCondition::MAX_NESTING_DEPTH
					)));
				}
			}

			*self.get_scope_mut() |= WitnessScope::WITNESS_RULES;

			self.get_rules_mut().append(&mut rules);
		}

		Ok(self)
	}

	fn validate_subitems(&self, count: usize, _name: &str) -> Result<(), BuilderError> {
		if count > NeoConstants::MAX_SIGNER_SUBITEMS as usize {
			return Err(BuilderError::TooManySigners("".to_string()));
		}
		Ok(())
	}
}

/// Represents a signer in the NEO blockchain.
///
/// This enum can be either an `AccountSigner`, `ContractSigner`, or `TransactionSigner`.
///
/// JSON exports the account hash, witness scope and restrictions. As with
/// the binary encoding, reading that data produces a transaction signer.
#[derive(Debug, Clone)]
pub enum Signer {
	AccountSigner(AccountSigner),
	ContractSigner(ContractSigner),
	TransactionSigner(TransactionSigner),
}

impl PartialEq for Signer {
	fn eq(&self, other: &Self) -> bool {
		match (self, other) {
			(Signer::AccountSigner(left), Signer::AccountSigner(right)) => left == right,
			(Signer::ContractSigner(left), Signer::ContractSigner(right)) => left == right,
			(Signer::TransactionSigner(left), Signer::TransactionSigner(right)) => left == right,
			_ => false,
		}
	}
}

impl SignerTrait for Signer {
	fn get_type(&self) -> SignerType {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_type(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_type(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_type(),
		}
	}

	fn get_signer_hash(&self) -> &H160 {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_signer_hash(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_signer_hash(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_signer_hash(),
		}
	}

	fn set_signer_hash(&mut self, signer_hash: H160) {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.set_signer_hash(signer_hash),
			Signer::ContractSigner(contract_signer) => contract_signer.set_signer_hash(signer_hash),
			Signer::TransactionSigner(transaction_signer) => {
				transaction_signer.set_signer_hash(signer_hash)
			},
		}
	}

	fn get_scope(&self) -> WitnessScope {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_scope(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_scope(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_scope(),
		}
	}

	fn get_scope_mut(&mut self) -> &mut WitnessScope {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_scope_mut(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_scope_mut(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_scope_mut(),
		}
	}

	fn set_scope(&mut self, scope: WitnessScope) {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.set_scope(scope),
			Signer::ContractSigner(contract_signer) => contract_signer.set_scope(scope),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.set_scope(scope),
		}
	}

	fn get_allowed_contracts(&self) -> &Vec<H160> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_allowed_contracts(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_allowed_contracts(),
			Signer::TransactionSigner(transaction_signer) => {
				transaction_signer.get_allowed_contracts()
			},
		}
	}

	fn get_allowed_contracts_mut(&mut self) -> &mut Vec<H160> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_allowed_contracts_mut(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_allowed_contracts_mut(),
			Signer::TransactionSigner(transaction_signer) => {
				transaction_signer.get_allowed_contracts_mut()
			},
		}
	}

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_allowed_groups(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_allowed_groups(),
			Signer::TransactionSigner(transaction_signer) => {
				transaction_signer.get_allowed_groups()
			},
		}
	}

	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_allowed_groups_mut(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_allowed_groups_mut(),
			Signer::TransactionSigner(transaction_signer) => {
				transaction_signer.get_allowed_groups_mut()
			},
		}
	}

	fn get_rules(&self) -> &Vec<WitnessRule> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_rules(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_rules(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_rules(),
		}
	}

	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_rules_mut(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_rules_mut(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_rules_mut(),
		}
	}
}

pub(crate) fn validate_signer_serialization<S: SignerTrait>(
	signer: &S,
) -> Result<(), TransactionError> {
	let scope = signer.get_scope();
	if !scope.is_valid() {
		return Err(TransactionError::TransactionConfiguration(
			"Global scope cannot be combined with other scopes".into(),
		));
	}
	for (flag, count, field) in [
		(WitnessScope::CUSTOM_CONTRACTS, signer.get_allowed_contracts().len(), "allowed contracts"),
		(WitnessScope::CUSTOM_GROUPS, signer.get_allowed_groups().len(), "allowed contract groups"),
		(WitnessScope::WITNESS_RULES, signer.get_rules().len(), "rules"),
	] {
		if count > NeoConstants::MAX_SIGNER_SUBITEMS as usize {
			let mut label = field.to_owned();
			label[..1].make_ascii_uppercase();
			return Err(TransactionError::TransactionConfiguration(format!(
				"{label} limit exceeded. A signer can have at most {} {field}, received {count}.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			)));
		}
		if count != 0 && !scope.contains(flag) {
			return Err(TransactionError::TransactionConfiguration(format!(
				"Signer has {field} without the corresponding witness scope"
			)));
		}
	}
	if scope.contains(WitnessScope::WITNESS_RULES) {
		for rule in signer.get_rules() {
			if !rule.is_valid() {
				return Err(TransactionError::TransactionConfiguration(format!(
					"Invalid witness condition: maximum nesting depth of {} exceeded",
					WitnessCondition::MAX_NESTING_DEPTH
				)));
			}
		}
	}

	Ok(())
}

// Only append bytes after the entire canonical signer has been encoded.
pub(super) fn write_signer(
	signer: CanonicalSigner,
	writer: &mut Encoder,
) -> Result<(), TransactionError> {
	writer.write_canonical(&signer).map_err(|err| {
		TransactionError::TransactionConfiguration(format!("Failed to encode signer: {err}"))
	})
}

impl Signer {
	/// Creates a `Signer` from a byte array.
	///
	/// # Arguments
	///
	/// * `data` - The byte array containing the serialized signer data.
	///
	/// # Returns
	///
	/// A `Result` containing the deserialized `Signer` or a `TransactionError`.
	pub fn from_bytes(data: &[u8]) -> Result<Signer, TransactionError> {
		let mut reader = Decoder::new(data);
		let signer = Signer::decode(&mut reader)?;
		if !reader.remaining_slice().is_empty() {
			return Err(TransactionError::TransactionConfiguration(
				"Unexpected bytes after the transaction signer".into(),
			));
		}
		if signer.try_to_array()? != data {
			return Err(TransactionError::TransactionConfiguration(
				"Non-canonical signer encoding".into(),
			));
		}
		Ok(signer)
	}

	/// Converts this signer into the canonical node payload. SDK-side extras
	/// (`AccountSigner`'s wallet account, `ContractSigner`'s verify params)
	/// are not part of the wire form and are dropped.
	#[must_use]
	pub fn to_canonical(&self) -> CanonicalSigner {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.to_canonical(),
			Signer::ContractSigner(contract_signer) => contract_signer.to_canonical(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.to_canonical(),
		}
	}

	/// Restores the wire data of a canonical node payload as a
	/// `TransactionSigner` variant (wire data carries no SDK-side extras).
	#[must_use]
	pub fn from_canonical(signer: CanonicalSigner) -> Signer {
		Signer::TransactionSigner(TransactionSigner::from_canonical(signer))
	}

	/// Returns the type of the signer.
	pub fn get_type(&self) -> SignerType {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_type(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_type(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_type(),
		}
	}
	/// Returns a reference to the signer's script hash.
	pub fn get_signer_hash(&self) -> &H160 {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.get_signer_hash(),
			Signer::ContractSigner(contract_signer) => contract_signer.get_signer_hash(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.get_signer_hash(),
		}
	}

	pub fn as_account_signer(&self) -> Option<&AccountSigner> {
		match self {
			Signer::AccountSigner(account_signer) => Some(account_signer),
			_ => None,
		}
	}

	pub fn as_contract_signer(&self) -> Option<&ContractSigner> {
		match self {
			Signer::ContractSigner(contract_signer) => Some(contract_signer),
			_ => None,
		}
	}

	pub fn as_transaction_signer(&self) -> Option<&TransactionSigner> {
		match self {
			Signer::TransactionSigner(transaction_signer) => Some(transaction_signer),
			_ => None,
		}
	}

	/// Safely converts to AccountSigner
	///
	/// # Errors
	///
	/// Returns `BuilderError::IllegalState` if the signer is not an AccountSigner.
	pub fn to_account_signer(self) -> Result<AccountSigner, BuilderError> {
		match self {
			Signer::AccountSigner(account_signer) => Ok(account_signer),
			Signer::ContractSigner(_) => Err(BuilderError::IllegalState(
				"Cannot convert ContractSigner into AccountSigner".to_string(),
			)),
			Signer::TransactionSigner(_) => Err(BuilderError::IllegalState(
				"Cannot convert TransactionSigner into AccountSigner".to_string(),
			)),
		}
	}

	/// Safely converts to ContractSigner
	///
	/// # Errors
	///
	/// Returns `BuilderError::IllegalState` if the signer is not a ContractSigner.
	pub fn to_contract_signer(self) -> Result<ContractSigner, BuilderError> {
		match self {
			Signer::AccountSigner(_) => Err(BuilderError::IllegalState(
				"Cannot convert AccountSigner into ContractSigner".to_string(),
			)),
			Signer::ContractSigner(contract_signer) => Ok(contract_signer),
			Signer::TransactionSigner(_) => Err(BuilderError::IllegalState(
				"Cannot convert TransactionSigner into ContractSigner".to_string(),
			)),
		}
	}

	/// Check the signer identity, witness scope and all restrictions.
	pub fn validate(&self) -> Result<(), TransactionError> {
		if let Self::AccountSigner(signer) = self {
			signer.validate_account()?;
		}
		validate_signer_serialization(self)
	}

	// The protocol bounds this slice at 16 entries. Check the bound first,
	// then compare earlier hashes without allocating a temporary collection.
	pub(crate) fn validate_list(signers: &[Self]) -> Result<(), TransactionError> {
		Self::validate_identities(signers)?;
		signers.iter().try_for_each(Self::validate)
	}

	pub(crate) fn validate_identities(signers: &[Self]) -> Result<(), TransactionError> {
		if signers.len() > NeoConstants::MAX_TRANSACTION_ATTRIBUTES as usize {
			return Err(TransactionError::TooManySigners);
		}
		for (i, signer) in signers.iter().enumerate() {
			if signers[..i].iter().any(|s| s.get_signer_hash() == signer.get_signer_hash()) {
				return Err(TransactionError::DuplicateSigner);
			}
		}
		Ok(())
	}

	/// Safely converts any signer variant into a transaction signer.
	pub fn try_to_transaction_signer(&self) -> Result<TransactionSigner, BuilderError> {
		self.validate().map_err(signer_configuration_error)?;
		Ok(self.into())
	}

	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError> {
		self.validate()?;
		write_signer(self.to_canonical(), writer)
	}

	pub fn try_to_array(&self) -> Result<Vec<u8>, TransactionError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.into_bytes())
	}
}

impl Hash for Signer {
	fn hash<H: Hasher>(&self, state: &mut H) {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.hash(state),
			Signer::ContractSigner(contract_signer) => contract_signer.hash(state),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.hash(state),
		}
	}
}

impl From<AccountSigner> for Signer {
	fn from(account_signer: AccountSigner) -> Self {
		Signer::AccountSigner(account_signer)
	}
}

impl From<ContractSigner> for Signer {
	fn from(contract_signer: ContractSigner) -> Self {
		Signer::ContractSigner(contract_signer)
	}
}

pub(super) fn signer_configuration_error(err: TransactionError) -> BuilderError {
	match err {
		TransactionError::TransactionConfiguration(detail) => {
			BuilderError::SignerConfiguration(detail)
		},
		other => BuilderError::SignerConfiguration(other.to_string()),
	}
}

// Keep the existing Into implementations for backward compatibility.
// Note: These will panic if called with the wrong variant. Use the fallible helpers for safe conversion.
impl Into<AccountSigner> for Signer {
	#[track_caller]
	fn into(self) -> AccountSigner {
		match self {
			Signer::AccountSigner(account_signer) => account_signer,
			Signer::ContractSigner(_) => {
				panic!(
					"Cannot convert ContractSigner into AccountSigner. Use Signer::to_account_signer() instead."
				)
			},
			Signer::TransactionSigner(_) => {
				panic!(
					"Cannot convert TransactionSigner into AccountSigner. Use Signer::to_account_signer() instead."
				)
			},
		}
	}
}

// Infallible conversions project the public fields without changing the
// scope. Use Signer::try_to_transaction_signer to validate before conversion.
impl From<&Signer> for TransactionSigner {
	fn from(signer: &Signer) -> Self {
		if let Signer::TransactionSigner(public) = signer {
			return public.clone();
		}
		Self {
			account: *signer.get_signer_hash(),
			scope: signer.get_scope(),
			allowed_contracts: Some(signer.get_allowed_contracts().clone()),
			allowed_groups: Some(signer.get_allowed_groups().clone()),
			rules: Some(signer.get_rules().clone()),
		}
	}
}

impl From<Signer> for TransactionSigner {
	fn from(signer: Signer) -> Self {
		match signer {
			Signer::TransactionSigner(public) => public,
			other => Self::from(&other),
		}
	}
}

impl From<&mut Signer> for TransactionSigner {
	fn from(signer: &mut Signer) -> Self {
		Self::from(&*signer)
	}
}

impl Into<ContractSigner> for &mut Signer {
	#[track_caller]
	fn into(self) -> ContractSigner {
		match self {
			Signer::ContractSigner(contract_signer) => contract_signer.clone(),
			Signer::AccountSigner(_) => {
				panic!(
					"Cannot convert AccountSigner into ContractSigner. Use Signer::to_contract_signer() instead."
				)
			},
			Signer::TransactionSigner(_) => {
				panic!(
					"Cannot convert TransactionSigner into ContractSigner. Use Signer::to_contract_signer() instead."
				)
			},
		}
	}
}

impl Into<ContractSigner> for Signer {
	#[track_caller]
	fn into(self) -> ContractSigner {
		match self {
			Signer::ContractSigner(contract_signer) => contract_signer,
			Signer::AccountSigner(_) => {
				panic!(
					"Cannot convert AccountSigner into ContractSigner. Use Signer::to_contract_signer() instead."
				)
			},
			Signer::TransactionSigner(_) => {
				panic!(
					"Cannot convert TransactionSigner into ContractSigner. Use Signer::to_contract_signer() instead."
				)
			},
		}
	}
}

impl Serialize for Signer {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		if let Signer::TransactionSigner(signer) = self {
			self.validate().map_err(serde::ser::Error::custom)?;
			return signer.serialize(serializer);
		}
		self.try_to_transaction_signer()
			.map_err(serde::ser::Error::custom)?
			.serialize(serializer)
	}
}

impl<'de> Deserialize<'de> for Signer {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		// Prior SDK versions read externally tagged signers and wrote the
		// inner signer directly. Accept both formats during migration.
		#[derive(Deserialize)]
		enum Tagged {
			#[serde(rename = "AccountSigner")]
			Account(AccountSigner),
			#[serde(rename = "ContractSigner")]
			Contract(ContractSigner),
			#[serde(rename = "TransactionSigner")]
			Transaction(TransactionSigner),
		}
		#[derive(Deserialize)]
		#[serde(untagged)]
		enum Repr {
			Transaction(TransactionSigner),
			Tagged(Tagged),
			Account(AccountSigner),
			Contract(ContractSigner),
		}
		let signer = match Repr::deserialize(deserializer)? {
			Repr::Transaction(s) | Repr::Tagged(Tagged::Transaction(s)) => {
				Self::TransactionSigner(s)
			},
			Repr::Account(s) | Repr::Tagged(Tagged::Account(s)) => Self::AccountSigner(s),
			Repr::Contract(s) | Repr::Tagged(Tagged::Contract(s)) => Self::ContractSigner(s),
		};
		signer.validate().map_err(serde::de::Error::custom)?;
		Ok(signer)
	}
}

impl NeoSerializable for Signer {
	type Error = TransactionError;

	fn size(&self) -> usize {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.size(),
			Signer::ContractSigner(contract_signer) => contract_signer.size(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.size(),
		}
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.encode(writer),
			Signer::ContractSigner(contract_signer) => contract_signer.encode(writer),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.encode(writer),
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		Ok(Signer::TransactionSigner(TransactionSigner::decode(reader)?))
	}

	fn to_array(&self) -> Vec<u8> {
		match self {
			Signer::AccountSigner(account_signer) => account_signer.to_array(),
			Signer::ContractSigner(contract_signer) => contract_signer.to_array(),
			Signer::TransactionSigner(transaction_signer) => transaction_signer.to_array(),
		}
	}
}

#[cfg(test)]
mod tests {
	use std::{collections::HashSet, ops::Deref};

	use lazy_static::lazy_static;
	use primitive_types::H160;

	use crate::{
		ScriptHash, ScriptHashExtension,
		builder::{
			AccountSigner, BuilderError, ContractSigner, SignerTrait, TransactionError,
			TransactionSigner, WitnessCondition, WitnessRule, WitnessRuleAction, WitnessScope,
			uint160_from_script_hash,
		},
		codec::{Decoder, Encoder, NeoSerializable},
		config::NeoConstants,
		crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
		neo_protocol::{Account, AccountTrait},
	};
	use neo3::builder::Signer;

	lazy_static! {
		pub static ref SCRIPT_HASH: ScriptHash = {
			Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ")
				.unwrap()
				.get_script_hash()
		};
		pub static ref SCRIPT_HASH1: H160 = H160::from_script(&hex::decode("d802a401").unwrap());
		pub static ref SCRIPT_HASH2: H160 = H160::from_script(&hex::decode("c503b112").unwrap());
		pub static ref GROUP_PUB_KEY1: Secp256r1PublicKey = Secp256r1PublicKey::from_encoded(
			"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
		)
		.unwrap();
		pub static ref GROUP_PUB_KEY2: Secp256r1PublicKey = Secp256r1PublicKey::from_encoded(
			"02958ab88e4cea7ae1848047daeb8883daf5fdf5c1301dbbfe973f0a29fe75de60",
		)
		.unwrap();
	}

	#[test]
	fn test_create_signer_with_call_by_entry_scope() {
		let signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();

		assert_eq!(signer.signer_hash, *SCRIPT_HASH);
		assert_eq!(signer.scope, WitnessScope::CALLED_BY_ENTRY);
		assert!(signer.get_allowed_contracts().is_empty());
		assert!(signer.get_allowed_groups().is_empty());
	}

	#[test]
	fn test_create_signer_with_global_scope() {
		let signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

		assert_eq!(signer.signer_hash, *SCRIPT_HASH);
		assert_eq!(signer.scope, WitnessScope::GLOBAL);
		assert!(signer.get_allowed_contracts().is_empty());
		assert!(signer.get_allowed_groups().is_empty());
	}

	#[test]
	fn test_build_valid_signer1() {
		let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
			.expect("Should be able to create AccountSigner with called_by_entry scope in test");
		signer
			.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2])
			.expect("Should be able to set allowed contracts in test");

		assert_eq!(signer.signer_hash, *SCRIPT_HASH);
		assert_eq!(
			signer.get_scope(),
			WitnessScope::CALLED_BY_ENTRY | WitnessScope::CUSTOM_CONTRACTS
		);
		assert_eq!(
			signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
			vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
		);
		assert!(signer.get_allowed_groups().is_empty());
	}

	#[test]
	fn test_build_valid_signer2() {
		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into())
			.expect("Should be able to create AccountSigner with none scope in test");
		signer
			.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2])
			.expect("Should be able to set allowed contracts in test");

		assert_eq!(signer.signer_hash, *SCRIPT_HASH);
		assert_eq!(signer.get_scope(), WitnessScope::CUSTOM_CONTRACTS);
		assert_eq!(
			signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
			vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
		);
		assert!(signer.get_allowed_groups().is_empty());
	}

	#[test]
	fn test_build_valid_signer3() {
		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into())
			.expect("Should be able to create AccountSigner with none scope in test");
		signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("Should be able to set allowed groups in test");

		assert_eq!(signer.signer_hash, *SCRIPT_HASH);
		assert_eq!(signer.get_scope(), WitnessScope::CUSTOM_GROUPS);
		assert_eq!(
			signer.get_allowed_groups().iter().cloned().collect::<HashSet<_>>(),
			vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()].into_iter().collect()
		);
		assert!(signer.get_allowed_contracts().is_empty());
	}

	#[test]
	fn test_fail_building_signer_with_global_scope_and_custom_contracts() {
		let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
		let err = signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(
				"Trying to set allowed contracts on a Signer with global scope.".to_string()
			)
		);
	}

	#[test]
	fn test_fail_building_signer_with_global_scope_and_custom_groups() {
		let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
		let err = signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(
				"Trying to set allowed contract groups on a Signer with global scope.".to_string()
			)
		);
	}

	#[test]
	fn test_fail_building_signer_too_many_contracts() {
		let script = H160::from_hex("3ab0be8672e25cf475219d018ded961ec684ca88").unwrap();
		let contracts = (0..=16).map(|_| script.clone()).collect::<Vec<_>>();

		let err = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
			.unwrap()
			.set_allowed_contracts(contracts)
			.unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contracts on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			))
		);
	}

	#[test]
	fn test_fail_building_signer_too_many_contracts_added_separately() {
		let script = H160::from_hex("3ab0be8672e25cf475219d018ded961ec684ca88").unwrap();
		let contracts = (0..=15).map(|_| script.clone()).collect::<Vec<_>>();

		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
		signer.set_allowed_contracts(vec![script]).expect("");

		let err = signer.set_allowed_contracts(contracts).unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contracts on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			))
		);
	}

	#[test]
	fn test_fail_building_signer_too_many_groups() {
		let public_key = Secp256r1PublicKey::from_encoded(
			"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
		)
		.unwrap();
		let groups = (0..=16).map(|_| public_key.clone()).collect::<Vec<_>>();

		let err = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
			.unwrap()
			.set_allowed_groups(groups)
			.unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contract groups on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			))
		);
	}

	#[test]
	fn test_fail_building_signer_too_many_groups_added_separately() {
		let public_key = Secp256r1PublicKey::from_encoded(
			"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
		)
		.unwrap();
		let groups = (0..=15).map(|_| public_key.clone()).collect::<Vec<_>>();

		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
		signer.set_allowed_groups(vec![public_key]).expect("");

		let err = signer.set_allowed_groups(groups).unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed contract groups on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			))
		);
	}

	#[test]
	fn checked_signer_paths_reject_mutated_scopes_and_inactive_restrictions() {
		let invalid = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
		let mut account = AccountSigner::called_by_entry_hash160(*SCRIPT_HASH).unwrap();
		let mut contract = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
		let mut raw = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::NONE).unwrap();
		account.set_scope(invalid);
		contract.set_scope(invalid);
		raw.set_scope(invalid);
		assert!(account.try_to_array().is_err());
		assert!(contract.try_to_array().is_err());
		assert!(raw.try_to_array().is_err());
		let mut hidden = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::NONE).unwrap();
		hidden.get_allowed_contracts_mut().push(*SCRIPT_HASH1);
		let mut mismatch = AccountSigner::none_hash160(*SCRIPT_HASH).unwrap();
		mismatch.set_signer_hash(*SCRIPT_HASH1);
		for signer in [
			Signer::from(account),
			Signer::from(contract),
			Signer::TransactionSigner(raw),
			Signer::TransactionSigner(hidden),
			Signer::from(mismatch),
		] {
			let mut writer = Encoder::new();
			writer.write_bytes(&[9]);
			assert!(signer.try_encode(&mut writer).is_err());
			signer.encode(&mut writer);
			assert_eq!(writer.into_bytes(), [9]);
			assert!(signer.to_array().is_empty());
			assert!(signer.try_to_transaction_signer().is_err());
			assert!(serde_json::to_value(&signer).is_err());
		}
	}

	#[test]
	fn full_signer_constructor_checks_limits_and_scope_consistency() {
		for (scope, count) in [
			(WitnessScope::NONE, 1),
			(WitnessScope::CUSTOM_CONTRACTS, NeoConstants::MAX_SIGNER_SUBITEMS as usize + 1),
		] {
			let result = TransactionSigner::new_full(
				*SCRIPT_HASH,
				scope,
				vec![*SCRIPT_HASH1; count],
				vec![],
				vec![],
			);
			assert!(matches!(result, Err(BuilderError::SignerConfiguration(_))));
		}
	}

	#[test]
	fn legacy_transaction_signer_conversion_preserves_invalid_scope_without_panicking() {
		let mut signer = Signer::from(ContractSigner::global(*SCRIPT_HASH, &[]));
		let scope = WitnessScope::GLOBAL | WitnessScope::CUSTOM_CONTRACTS;
		signer.set_scope(scope);
		for public in
			[Into::<TransactionSigner>::into(&signer), (&mut signer).into(), signer.into()]
		{
			assert_eq!(public.scope, scope);
			assert!(public.try_to_array().is_err());
		}
	}

	#[test]
	fn signer_from_bytes_consumes_the_whole_input_but_stream_decode_does_not() {
		let signer = Signer::from(AccountSigner::none_hash160(*SCRIPT_HASH).unwrap());
		let mut bytes = signer.try_to_array().unwrap();
		assert!(Signer::from_bytes(&bytes).is_ok());
		bytes.push(42);
		assert!(Signer::from_bytes(&bytes).is_err());
		let mut reader = Decoder::new(&bytes);
		Signer::decode(&mut reader).unwrap();
		assert_eq!(reader.remaining_slice(), &[42]);
		let mut scoped = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::CUSTOM_CONTRACTS)
			.unwrap()
			.try_to_array()
			.unwrap();
		assert_eq!(scoped.pop(), Some(0));
		scoped.extend([0xfd, 0, 0]);
		assert!(Signer::from_bytes(&scoped).is_err());
	}

	#[test]
	fn test_account_signer_try_to_array_rejects_too_many_allowed_contracts() {
		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
		signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
		signer
			.get_allowed_contracts_mut()
			.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

		assert!(matches!(
			signer.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("allowed contracts")
		));
	}

	#[test]
	fn test_contract_signer_try_to_array_rejects_too_many_allowed_groups() {
		let mut signer = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
		signer.set_scope(WitnessScope::CUSTOM_GROUPS);
		signer
			.get_allowed_groups_mut()
			.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| GROUP_PUB_KEY1.clone()));

		assert!(matches!(
			signer.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("allowed contract groups")
		));
	}

	#[test]
	fn test_transaction_signer_try_to_array_rejects_rule_with_too_many_expressions() {
		let mut signer = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::WITNESS_RULES).unwrap();
		signer.get_rules_mut().push(WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::And {
				conditions: (0..=NeoConstants::MAX_SIGNER_SUBITEMS)
					.map(|_| WitnessCondition::Boolean { value: true })
					.collect(),
			},
		));

		assert!(matches!(
			signer.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("witness condition")
		));
	}

	#[test]
	fn test_transaction_signer_try_to_array_rejects_too_many_rules() {
		let mut signer = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::WITNESS_RULES).unwrap();
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
		);
		signer
			.get_rules_mut()
			.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| rule.clone()));

		assert!(matches!(
			signer.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("rules")
		));
	}

	#[test]
	fn test_serialize_global_scope() {
		let mut buffer = Encoder::new();

		AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap().encode(&mut buffer);

		let expected = format!(
			"{}{:02x}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			WitnessScope::GLOBAL.to_byte()
		);
		assert_eq!(hex::encode(buffer.to_bytes()), expected);
	}

	#[test]
	fn test_serialize_custom_contracts_scope_produces_correct_byte_array() {
		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
		signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).unwrap();

		let expected = format!(
			"{}{:02x}02{}{}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			WitnessScope::CUSTOM_CONTRACTS.to_byte(),
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array())
		);

		assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
	}

	#[test]
	fn test_serialize_custom_group_scope() {
		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
		signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");

		let expected = format!(
			"{}{:02x}02{}{}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			WitnessScope::CUSTOM_GROUPS.to_byte(),
			GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
		);

		assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
	}

	#[test]
	fn test_serialize_multiple_scopes_contracts_groups_and_rules() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) },
		);
		let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");
		signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
		signer.set_rules(vec![rule]).expect("");

		let expected = format!(
			"{}{}{}{}{}{}{}{}{}{}{}{}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			"71",
			"02",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
			"02",
			GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			"01",
			"01",
			"28",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
		);

		assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
	}

	#[test]
	fn test_fail_deserialize_too_many_contracts() {
		let mut data = uint160_from_script_hash(&SCRIPT_HASH).to_array().to_vec();
		data.push(0x11); // scope: CalledByEntry | CustomContracts
		data.push(0x11); // list length 17 exceeds MAX_SIGNER_SUBITEMS
		for _ in 0..=17 {
			data.extend_from_slice(SCRIPT_HASH1.as_bytes());
		}

		let err = Signer::from_bytes(&data).unwrap_err();

		// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
		// its bounds message differs from the legacy SDK text.
		assert!(err.to_string().contains("Invalid transaction signer"));
	}

	#[test]
	fn test_fail_deserialize_too_many_contract_groups() {
		let mut serialized =
			format!("{}2111", hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()));
		for _ in 0..=17 {
			serialized.push_str(
				&GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			);
		}
		let data = hex::decode(&serialized).unwrap();

		let err = Signer::from_bytes(&data).unwrap_err();

		// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
		// its bounds message differs from the legacy SDK text.
		assert!(err.to_string().contains("Invalid transaction signer"));
	}

	#[test]
	fn test_fail_deserialize_too_many_rules() {
		let mut serialized =
			format!("{}4111", hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()));
		for _ in 0..=17 {
			serialized.push_str("01");
			serialized.push_str("28");
			serialized.push_str(&hex::encode(SCRIPT_HASH1.as_bytes()));
		}
		let data = hex::decode(&serialized).unwrap();

		let err = Signer::from_bytes(&data).unwrap_err();

		// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
		// its bounds message differs from the legacy SDK text.
		assert!(err.to_string().contains("Invalid transaction signer"));
	}

	#[test]
	fn test_get_size() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::And {
				conditions: vec![
					WitnessCondition::Boolean { value: true },
					WitnessCondition::Boolean { value: false },
				],
			},
		);
		let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");
		signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
		signer.set_rules(vec![rule.clone(), rule]).expect("");

		let expected_size = 20 // Account script hash
            + 1 // Scope byte
            + 1 // length byte of allowed contracts list
            + 20 + 20 // Script hashes of two allowed contracts
            + 1 // length byte of allowed groups list
            + 33 + 33 // Public keys of two allowed groups
            + 1 // length byte of rules list
            + 1 // byte for WitnessRuleAction Allow
            + 1 // byte for WitnessCondition type (AndCondition)
            + 1 // length of AND condition list
            + 1 // byte for WitnessCondition type (BooleanCondition)
            + 1 // byte for value of BooleanCondition
            + 1 // byte for WitnessCondition type (BooleanCondition)
            + 1 // byte for value of BooleanCondition
            + 1 // byte for WitnessRuleAction Allow
            + 1 // byte for WitnessCondition type (AndCondition)
            + 1 // length of AND condition list
            + 1 // byte for WitnessCondition type (BooleanCondition)
            + 1 // byte for value of BooleanCondition
            + 1 // byte for WitnessCondition type (BooleanCondition)
            + 1; // byte for value of BooleanCondition

		assert_eq!(signer.size(), expected_size);
	}

	#[test]
	fn test_serialize_deserialize_max_nested_rules() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::And {
				conditions: vec![WitnessCondition::And {
					conditions: vec![WitnessCondition::Boolean { value: true }],
				}],
			},
		);

		let mut buffer = Encoder::new();
		let mut account_signer = AccountSigner::none(&ScriptHash::zero().into()).unwrap();

		account_signer.set_rules(vec![rule]).unwrap();
		account_signer.encode(&mut buffer);

		let expected =
			hex::decode("0000000000000000000000000000000000000000400101020102010001").unwrap();
		assert_eq!(buffer.to_bytes(), expected);
	}

	#[test]
	fn test_fail_adding_rules_to_global_signer() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
		);

		let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

		let err = signer.set_rules(vec![rule]).unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(
				"Trying to set witness rules on a Signer with global scope.".to_string()
			)
		);
	}

	#[test]
	fn test_fail_adding_too_many_rules() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
		);

		let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();

		for _ in 0..NeoConstants::MAX_SIGNER_SUBITEMS {
			signer.set_rules(vec![rule.clone()]).unwrap();
		}

		let err = signer.set_rules(vec![rule]).unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(format!(
				"Trying to set more than {} allowed witness rules on a signer.",
				NeoConstants::MAX_SIGNER_SUBITEMS
			))
		);
	}

	#[test]
	fn test_signer_equals() {
		let signer1 = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
		let signer2 = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

		assert_eq!(signer1, signer2);

		let signer3 = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
		let signer4 = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);

		assert_eq!(signer3, signer4);

		let mut signer5 = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer5
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");
		signer5.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");

		let mut signer6 = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer6
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");
		signer6.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");

		assert_eq!(signer5, signer6);
	}

	#[test]
	fn test_to_account_signer_accepts_account_variant() {
		let account_signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		let signer = Signer::from(account_signer.clone());

		let converted = signer.to_account_signer().unwrap();

		assert_eq!(converted, account_signer);
	}

	#[test]
	fn test_to_account_signer_rejects_other_variants() {
		let contract_signer = Signer::from(ContractSigner::called_by_entry(*SCRIPT_HASH, &[]));

		let err = contract_signer.to_account_signer().unwrap_err();

		assert_eq!(
			err,
			BuilderError::IllegalState(
				"Cannot convert ContractSigner into AccountSigner".to_string()
			)
		);
	}

	#[test]
	fn test_to_contract_signer_accepts_contract_variant() {
		let contract_signer = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
		let signer = Signer::from(contract_signer.clone());

		let converted = signer.to_contract_signer().unwrap();

		assert_eq!(converted, contract_signer);
	}

	#[test]
	fn test_to_contract_signer_rejects_other_variants() {
		let account_signer =
			Signer::from(AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap());

		let err = account_signer.to_contract_signer().unwrap_err();

		assert_eq!(
			err,
			BuilderError::IllegalState(
				"Cannot convert AccountSigner into ContractSigner".to_string()
			)
		);
	}

	#[test]
	fn test_try_to_transaction_signer_preserves_signer_data() {
		let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer.set_allowed_contracts(vec![*SCRIPT_HASH1]).unwrap();
		let expected_hash = signer.get_script_hash();
		let expected_scope = signer.get_scope();
		let expected_contracts = signer.get_allowed_contracts().clone();
		let signer = Signer::from(signer);

		let converted = signer.try_to_transaction_signer().unwrap();

		assert_eq!(converted.account, expected_hash);
		assert_eq!(converted.scope, expected_scope);
		assert_eq!(converted.allowed_contracts, Some(expected_contracts));
		assert_eq!(converted.allowed_groups, Some(Vec::new()));
		assert_eq!(converted.rules, Some(Vec::new()));
	}

	#[test]
	fn test_try_to_transaction_signer_rejects_invalid_scopes() {
		let account =
			Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ").unwrap();
		let mut account_signer = AccountSigner::called_by_entry(&account).unwrap();
		account_signer.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
		let signer = Signer::from(account_signer);

		let err = signer.try_to_transaction_signer().unwrap_err();

		assert_eq!(
			err,
			BuilderError::SignerConfiguration(
				"Global scope cannot be combined with other scopes".to_string()
			)
		);
	}

	#[test]
	fn test_serialize_with_multiple_scopes_contracts_groups_and_rules() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) },
		);
		let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
		signer
			.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
			.expect("");
		signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
		signer.set_rules(vec![rule]).expect("");

		let expected = format!(
			"{}{}{}{}{}{}{}{}{}{}{}{}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			"71",
			"02",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
			"02",
			GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			"01",
			"01",
			"28",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
		);

		assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
	}

	#[test]
	fn test_deserialize() {
		let data_str = format!(
			"{}{}{}{}{}{}{}{}{}{}{}{}",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
			"71",
			"02",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
			"02",
			GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x").to_string(),
			"01",
			"01",
			"28",
			hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
		);
		let serialized = hex::decode(&data_str).unwrap();

		let signer = Signer::from_bytes(&serialized).unwrap();

		assert_eq!(signer.get_signer_hash(), SCRIPT_HASH.deref());

		assert_eq!(
			signer.get_scope(),
			WitnessScope::CALLED_BY_ENTRY
				| WitnessScope::CUSTOM_CONTRACTS
				| WitnessScope::CUSTOM_GROUPS
				| WitnessScope::WITNESS_RULES
		);

		assert_eq!(
			signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
			vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
		);

		assert_eq!(
			signer.get_allowed_groups().iter().cloned().collect::<HashSet<_>>(),
			vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()].into_iter().collect()
		);

		let rule = &signer.get_rules()[0];
		assert_eq!(rule.action, WitnessRuleAction::Allow);
		assert_eq!(
			rule.condition,
			WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) }
		);
	}
}
