#![allow(clippy::from_over_into)]

use crate::{
	builder::{
		AccountSigner, BuilderError, ContractSigner, TransactionError, TransactionSigner,
		WitnessCondition, WitnessRule, WitnessScope, uint160_from_script_hash,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::Secp256r1PublicKey,
};
use neo3_codec::{MemoryReader, Serializable};
use neo3_protocol::payloads::Signer as CanonicalSigner;
use primitive_types::H160;
use serde::{Deserialize, Serialize, Serializer};
use std::hash::{Hash, Hasher};

macro_rules! delegate_signer {
	($signer:expr, |$inner:ident| $body:expr) => {
		match $signer {
			Signer::AccountSigner($inner) => $body,
			Signer::ContractSigner($inner) => $body,
			Signer::TransactionSigner($inner) => $body,
		}
	};
}

/// Represents the type of signer in the NEO blockchain.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SignerType {
	AccountSigner,
	ContractSigner,
	TransactionSigner,
}

fn validate_subitem_addition(
	scope: WitnessScope,
	existing_len: usize,
	adding_len: usize,
	scope_label: &str,
	limit_label: &str,
) -> Result<(), BuilderError> {
	if scope.has_flag(WitnessScope::GLOBAL) {
		return Err(BuilderError::SignerConfiguration(format!(
			"Trying to set {scope_label} on a Signer with global scope."
		)));
	}
	if existing_len + adding_len > NeoConstants::MAX_SIGNER_SUBITEMS as usize {
		return Err(BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} {limit_label} on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		)));
	}
	Ok(())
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

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey>;
	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey>;

	fn get_rules(&self) -> &Vec<WitnessRule>;
	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule>;

	// Set allowed contracts
	fn set_allowed_contracts(&mut self, contracts: Vec<H160>) -> Result<(), BuilderError> {
		validate_subitem_addition(
			self.get_scope(),
			self.get_allowed_contracts().len(),
			contracts.len(),
			"allowed contracts",
			"allowed contracts",
		)?;

		// Update state. NONE carries no bits, so combining the flag simply
		// drops it and marks the signer as scoped to the allowed contracts.
		*self.get_scope_mut() |= WitnessScope::CUSTOM_CONTRACTS;
		self.get_allowed_contracts_mut().extend(contracts);
		Ok(())
	}

	// Set allowed groups
	fn set_allowed_groups(&mut self, groups: Vec<Secp256r1PublicKey>) -> Result<(), BuilderError> {
		validate_subitem_addition(
			self.get_scope(),
			self.get_allowed_groups().len(),
			groups.len(),
			"allowed contract groups",
			"allowed contract groups",
		)?;

		*self.get_scope_mut() |= WitnessScope::CUSTOM_GROUPS;
		self.get_allowed_groups_mut().extend(groups);
		Ok(())
	}

	fn set_rules(&mut self, mut rules: Vec<WitnessRule>) -> Result<&mut Self, BuilderError> {
		if !rules.is_empty() {
			validate_subitem_addition(
				self.get_scope(),
				self.get_rules().len(),
				rules.len(),
				"witness rules",
				"allowed witness rules",
			)?;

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
		delegate_signer!(self, |s| s.get_type())
	}

	fn get_signer_hash(&self) -> &H160 {
		delegate_signer!(self, |s| s.get_signer_hash())
	}

	fn set_signer_hash(&mut self, signer_hash: H160) {
		delegate_signer!(self, |s| s.set_signer_hash(signer_hash))
	}

	fn get_scope(&self) -> WitnessScope {
		delegate_signer!(self, |s| s.get_scope())
	}

	fn get_scope_mut(&mut self) -> &mut WitnessScope {
		delegate_signer!(self, |s| s.get_scope_mut())
	}

	fn set_scope(&mut self, scope: WitnessScope) {
		delegate_signer!(self, |s| s.set_scope(scope))
	}

	fn get_allowed_contracts(&self) -> &Vec<H160> {
		delegate_signer!(self, |s| s.get_allowed_contracts())
	}

	fn get_allowed_contracts_mut(&mut self) -> &mut Vec<H160> {
		delegate_signer!(self, |s| s.get_allowed_contracts_mut())
	}

	fn get_allowed_groups(&self) -> &Vec<Secp256r1PublicKey> {
		delegate_signer!(self, |s| s.get_allowed_groups())
	}

	fn get_allowed_groups_mut(&mut self) -> &mut Vec<Secp256r1PublicKey> {
		delegate_signer!(self, |s| s.get_allowed_groups_mut())
	}

	fn get_rules(&self) -> &Vec<WitnessRule> {
		delegate_signer!(self, |s| s.get_rules())
	}

	fn get_rules_mut(&mut self) -> &mut Vec<WitnessRule> {
		delegate_signer!(self, |s| s.get_rules_mut())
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

pub(super) fn to_canonical_signer(signer: &impl SignerTrait) -> CanonicalSigner {
	CanonicalSigner {
		account: uint160_from_script_hash(signer.get_signer_hash()),
		scopes: signer.get_scope(),
		allowed_contracts: signer
			.get_allowed_contracts()
			.iter()
			.map(uint160_from_script_hash)
			.collect(),
		allowed_groups: signer.get_allowed_groups().clone(),
		rules: signer.get_rules().clone(),
	}
}

fn var_int_size(len: usize) -> usize {
	if len < 0xFD {
		1
	} else if len <= 0xFFFF {
		3
	} else if len <= 0xFFFF_FFFF {
		5
	} else {
		9
	}
}

pub(super) fn canonical_signer_size(signer: &impl SignerTrait) -> usize {
	let scope = signer.get_scope();
	let mut size = 20 + 1;
	if scope.contains(WitnessScope::CUSTOM_CONTRACTS) {
		let contracts = signer.get_allowed_contracts();
		size += var_int_size(contracts.len()) + contracts.len() * 20;
	}
	if scope.contains(WitnessScope::CUSTOM_GROUPS) {
		let groups = signer.get_allowed_groups();
		size += var_int_size(groups.len()) + groups.len() * 33;
	}
	if scope.contains(WitnessScope::WITNESS_RULES) {
		let rules = signer.get_rules();
		size += var_int_size(rules.len()) + rules.iter().map(Serializable::size).sum::<usize>();
	}
	size
}

pub(super) fn decode_canonical_signer(
	reader: &mut Decoder,
	kind: &str,
) -> Result<CanonicalSigner, TransactionError> {
	// Parse with the canonical codec directly from the unread slice, then
	// advance the real decoder by exactly the bytes the signer used.
	let bytes = reader.remaining_slice();
	let mut memory_reader = MemoryReader::new(bytes);
	let canonical =
		<CanonicalSigner as Serializable>::deserialize(&mut memory_reader).map_err(|err| {
			TransactionError::TransactionConfiguration(format!("Invalid {kind}: {err}"))
		})?;
	let consumed = bytes.len() - memory_reader.remaining();
	reader.advance(consumed).map_err(|err| {
		TransactionError::TransactionConfiguration(format!("Failed to consume {kind}: {err}"))
	})?;
	Ok(canonical)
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
		delegate_signer!(self, |s| s.to_canonical())
	}

	/// Restores the wire data of a canonical node payload as a
	/// `TransactionSigner` variant (wire data carries no SDK-side extras).
	#[must_use]
	pub fn from_canonical(signer: CanonicalSigner) -> Signer {
		Signer::TransactionSigner(TransactionSigner::from_canonical(signer))
	}

	/// Returns the type of the signer.
	pub fn get_type(&self) -> SignerType {
		delegate_signer!(self, |s| s.get_type())
	}

	/// Returns a reference to the signer's script hash.
	pub fn get_signer_hash(&self) -> &H160 {
		delegate_signer!(self, |s| s.get_signer_hash())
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
		delegate_signer!(self, |s| s.hash(state))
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
		delegate_signer!(self, |s| s.size())
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		delegate_signer!(self, |s| s.encode(writer))
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		Ok(Signer::TransactionSigner(TransactionSigner::decode(reader)?))
	}

	fn to_array(&self) -> Vec<u8> {
		delegate_signer!(self, |s| s.to_array())
	}
}

#[cfg(test)]
#[path = "signer_tests.rs"]
mod tests;
