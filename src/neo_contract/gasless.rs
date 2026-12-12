//! Fee-sponsored ("gas-less") transactions.
//!
//! Neo N3 has no paymaster contract: the **first signer** of a transaction is
//! its fee payer. A sponsored transaction therefore lists the sponsor first
//! with a [`WitnessScope::NONE`](crate::neo_builder::WitnessScope::NONE) scope (it authorizes nothing but paying) and
//! the user second with the scope the dApp needs. Every signer must have its
//! witness attached before broadcast, so a transaction built here is signed
//! by the sponsor and by the user; the sponsor's key has to be available to
//! this process. A sponsor that signs in a separate relaying service is out of
//! scope: hand that service the unsigned transaction instead.

use crate::neo_builder::{AccountSigner, BuilderError, Signer};
use crate::neo_protocol::Account;
use crate::prelude::H160;
use serde::{Deserialize, Serialize};

/// The sponsor of a transaction's fees and the limits it puts on what it pays.
///
/// The sponsor is the first signer of every transaction built with this
/// configuration, so it pays the system fee and the network fee; the user's
/// account only authorizes the invocation.
#[derive(Debug, Clone)]
pub struct GaslessConfig {
	sponsor: Account,
	policy: SponsorPolicy,
}

impl GaslessConfig {
	/// Sponsors transactions with `sponsor` and no limits.
	#[must_use]
	pub fn new(sponsor: Account) -> Self {
		Self { sponsor, policy: SponsorPolicy::new() }
	}

	/// Limits what the sponsor pays for.
	#[must_use]
	pub fn with_policy(mut self, policy: SponsorPolicy) -> Self {
		self.policy = policy;
		self
	}

	/// The account that pays the fees.
	#[must_use]
	pub fn sponsor(&self) -> &Account {
		&self.sponsor
	}

	/// The script hash of the fee-paying account.
	#[must_use]
	pub fn sponsor_address(&self) -> H160 {
		self.sponsor.get_script_hash()
	}

	/// The limits on what the sponsor pays for.
	#[must_use]
	pub fn policy(&self) -> &SponsorPolicy {
		&self.policy
	}

	/// Checks that the policy lets the sponsor pay for calls to `contract`.
	///
	/// # Errors
	///
	/// Returns [`BuilderError::SignerConfiguration`] when the policy carries an
	/// allow-list that does not contain `contract`.
	pub fn permits_contract(&self, contract: &H160) -> Result<(), BuilderError> {
		self.policy.permits_contract_checked(contract)
	}

	/// Checks the final system and network fees against the policy's fee cap.
	/// SDK transfers run this check before creating either signature.
	///
	/// `system_fee` and `network_fee` are the transaction's fields, in
	/// datoshi; the cap applies to their sum.
	///
	/// # Errors
	///
	/// Returns [`BuilderError::SignerConfiguration`] when a fee is negative or
	/// the total exceeds `max_fee_per_tx`.
	pub fn permits_transaction_fee(
		&self,
		system_fee: i64,
		network_fee: i64,
	) -> Result<(), BuilderError> {
		self.policy.permits_transaction_fee(system_fee, network_fee)
	}
}

/// Limits a fee sponsor puts on the transactions it pays for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SponsorPolicy {
	/// Highest total fee (system fee plus network fee, in datoshi) paid for one
	/// transaction; `None` removes the cap.
	pub max_fee_per_tx: Option<u64>,
	/// Contracts the sponsor pays for; `None` pays for any contract.
	pub allowed_contracts: Option<Vec<H160>>,
}

impl SponsorPolicy {
	/// A policy without limits.
	#[must_use]
	pub fn new() -> Self {
		Self::default()
	}

	/// Caps the total fee paid for one transaction, in datoshi.
	#[must_use]
	pub fn with_max_fee(mut self, fee: u64) -> Self {
		self.max_fee_per_tx = Some(fee);
		self
	}

	/// Restricts sponsorship to calls of `contracts`.
	#[must_use]
	pub fn with_allowed_contracts(mut self, contracts: Vec<H160>) -> Self {
		self.allowed_contracts = Some(contracts);
		self
	}

	/// Returns `true` when no allow-list is set or it contains `contract`.
	#[must_use]
	pub fn permits_contract(&self, contract: &H160) -> bool {
		match &self.allowed_contracts {
			Some(list) => list.contains(contract),
			None => true,
		}
	}

	/// Returns `true` when no cap is set or `total_fee` is at or below it.
	///
	/// `total_fee` is the sum of a transaction's system fee and network fee.
	#[must_use]
	pub fn permits_fee(&self, total_fee: u64) -> bool {
		match self.max_fee_per_tx {
			Some(cap) => total_fee <= cap,
			None => true,
		}
	}

	fn permits_contract_checked(&self, contract: &H160) -> Result<(), BuilderError> {
		if self.permits_contract(contract) {
			Ok(())
		} else {
			Err(BuilderError::SignerConfiguration(
				"sponsor policy does not permit paying for this contract".to_string(),
			))
		}
	}

	fn permits_transaction_fee(
		&self,
		system_fee: i64,
		network_fee: i64,
	) -> Result<(), BuilderError> {
		if system_fee < 0 || network_fee < 0 {
			return Err(BuilderError::SignerConfiguration(format!(
				"transaction fees ({system_fee} system, {network_fee} network) must be non-negative"
			)));
		}
		let total = system_fee
			.checked_add(network_fee)
			.and_then(|total| u64::try_from(total).ok())
			.ok_or_else(|| {
				BuilderError::SignerConfiguration(format!(
					"transaction fees ({system_fee} system, {network_fee} network) overflow valid fee bounds"
				))
			})?;
		let Some(cap) = self.max_fee_per_tx else {
			return Ok(());
		};
		if total <= cap {
			Ok(())
		} else {
			Err(BuilderError::SignerConfiguration(format!(
				"transaction fee ({total}) exceeds the sponsor's max_fee_per_tx cap ({cap})"
			)))
		}
	}
}

/// Builds the signer list of a transaction whose fees are paid by `sponsor`.
///
/// The sponsor comes first with a [`crate::neo_builder::WitnessScope::NONE`] scope so that it only
/// pays; `sender` follows with a `CalledByEntry` scope.
///
/// # Errors
///
/// Returns [`BuilderError::SignerConfiguration`] when `sponsor` and `sender`
/// are the same account: a transaction cannot list one account as two signers,
/// and a sender paying its own fees needs no sponsor.
pub fn build_sponsored_signers(
	sender: &Account,
	sponsor: &Account,
) -> Result<Vec<Signer>, BuilderError> {
	if sponsor.get_script_hash() == sender.get_script_hash() {
		return Err(BuilderError::SignerConfiguration(
			"an account cannot sponsor the fees of its own transaction".to_string(),
		));
	}
	let sponsor_signer = AccountSigner::none(sponsor)?;
	let sender_signer = AccountSigner::called_by_entry(sender)?;
	Ok(vec![sponsor_signer.into(), sender_signer.into()])
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_builder::{SignerTrait, TransactionBuilder, WitnessScope};
	use crate::{
		config::TestConstants,
		neo_clients::{MockClient, node_version_json},
		neo_protocol::AccountTrait,
	};
	use std::sync::Arc;
	use tokio::sync::Mutex;

	const SENDER_WIF: &str = TestConstants::DEFAULT_ACCOUNT_WIF;
	const SPONSOR_WIF: &str = "L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR";

	fn sender() -> Account {
		Account::from_wif(SENDER_WIF).expect("sender WIF")
	}

	fn sponsor() -> Account {
		Account::from_wif(SPONSOR_WIF).expect("sponsor WIF")
	}

	fn signer_hashes_scope(signer: &Signer) -> (H160, WitnessScope) {
		let account_signer = signer.as_account_signer().expect("account signer");
		(*signer.get_signer_hash(), account_signer.get_scope())
	}

	#[test]
	fn sponsor_is_the_first_signer_and_authorizes_nothing() {
		let signers = build_sponsored_signers(&sender(), &sponsor()).expect("sponsored signers");

		assert_eq!(signers.len(), 2);
		assert_eq!(
			signer_hashes_scope(&signers[0]),
			(sponsor().get_script_hash(), WitnessScope::NONE)
		);
		assert_eq!(
			signer_hashes_scope(&signers[1]),
			(sender().get_script_hash(), WitnessScope::CALLED_BY_ENTRY)
		);
	}

	#[test]
	fn an_account_cannot_sponsor_its_own_fees() {
		let error = build_sponsored_signers(&sender(), &sender()).unwrap_err();

		assert!(
			matches!(error, BuilderError::SignerConfiguration(message) if message.contains("own transaction"))
		);
	}

	#[test]
	fn an_empty_policy_pays_for_any_contract_and_fee() {
		let policy = SponsorPolicy::new();

		assert!(policy.permits_contract(&H160::repeat_byte(0x11)));
		assert!(policy.permits_fee(u64::MAX));
		assert!(policy.permits_transaction_fee(0, 0).is_ok());
	}

	#[test]
	fn the_allow_list_and_fee_cap_are_enforced() {
		let token = H160::repeat_byte(0x11);
		let policy = SponsorPolicy::new().with_allowed_contracts(vec![token]).with_max_fee(1_000);

		assert!(policy.permits_contract(&token));
		assert!(!policy.permits_contract(&H160::repeat_byte(0x12)));
		assert!(policy.permits_fee(1_000));
		assert!(!policy.permits_fee(1_001));

		assert!(policy.permits_transaction_fee(600, 400).is_ok());
		let error = policy.permits_transaction_fee(600, 401).unwrap_err();
		assert!(
			matches!(error, BuilderError::SignerConfiguration(message) if message.contains("1001") && message.contains("1000"))
		);
	}

	#[test]
	fn a_capped_policy_rejects_negative_transaction_fees() {
		let policy = SponsorPolicy::new().with_max_fee(1_000);

		assert!(policy.permits_transaction_fee(-1, 0).is_err());
	}

	#[test]
	fn the_config_applies_its_policy() {
		let token = H160::repeat_byte(0x11);
		let config = GaslessConfig::new(sponsor())
			.with_policy(SponsorPolicy::new().with_allowed_contracts(vec![token]));

		assert_eq!(config.sponsor_address(), sponsor().get_script_hash());
		assert!(config.permits_contract(&token).is_ok());
		assert!(config.permits_contract(&H160::repeat_byte(0x12)).is_err());
	}

	async fn signing_client() -> Arc<crate::neo_clients::RpcClient<crate::neo_clients::MockProvider>>
	{
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut guard = mock_provider.lock().await;
			guard
				.mock_invoke_script(crate::neo_types::InvocationResult::default())
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mount_mocks()
				.await;
		}
		let mock_provider = mock_provider.lock().await;
		Arc::new(mock_provider.into_client())
	}

	#[tokio::test]
	async fn sponsor_and_sender_both_sign_the_transaction() {
		let client = signing_client().await;
		let sender = sender();
		let sponsor = sponsor();
		let signers = build_sponsored_signers(&sender, &sponsor).expect("sponsored signers");

		let builder = TransactionBuilder::with_client(&client).set_script(Some(vec![0x11])); // PUSH1
		let builder = builder
			.set_signers(signers)
			.expect("signers")
			.valid_until_block(1000)
			.expect("valid until block");
		let signed = builder.sign().await;
		let tx = signed.expect("both parties hold a key");

		assert_eq!(*tx.signers[0].get_signer_hash(), sponsor.get_script_hash());
		assert_eq!(*tx.signers[1].get_signer_hash(), sender.get_script_hash());
		assert_eq!(tx.witnesses.len(), 2);

		// Each witness carries the real signature of its signer over the
		// transaction (PUSH64 + 64 signature bytes) and that signer's own
		// verification script, in signer order.
		let parties = [sponsor.clone(), sender.clone()];
		for (witness, party) in tx.witnesses.iter().zip(parties) {
			assert_eq!(witness.invocation_script().len(), 66);
			assert_eq!(witness.invocation_script()[0], 0x0C);
			assert_eq!(witness.invocation_script()[1], 0x40);
			let expected = party.verification_script().as_ref().expect("verification script");
			assert_eq!(witness.verification_script(), expected.script().as_slice());
		}
	}

	#[tokio::test]
	async fn a_sponsor_without_a_key_cannot_be_signed_for() {
		let client = signing_client().await;
		let sender = sender();
		let sponsor_address = sponsor().get_address();
		let sponsor_address_only =
			Account::from_address(sponsor_address.as_str()).expect("address");

		let signers =
			build_sponsored_signers(&sender, &sponsor_address_only).expect("sponsored signers");
		let builder = TransactionBuilder::with_client(&client).set_script(Some(vec![0x11]));
		let builder = builder
			.set_signers(signers)
			.expect("signers")
			.valid_until_block(1000)
			.expect("valid until block");

		assert!(matches!(
			builder.sign().await,
			Err(BuilderError::InvalidConfiguration(message)) if message.contains("does not hold a private key")
		));
	}

	#[test]
	fn sponsor_policy_rejects_negative_fees_with_or_without_cap() {
		let uncapped = SponsorPolicy::new();
		assert!(uncapped.permits_transaction_fee(-1, 100).is_err());
		assert!(uncapped.permits_transaction_fee(100, -1).is_err());

		let capped = SponsorPolicy::new().with_max_fee(1000);
		assert!(capped.permits_transaction_fee(-500, 600).is_err());
		assert!(capped.permits_transaction_fee(500, -100).is_err());
		assert!(capped.permits_transaction_fee(500, 500).is_ok());
	}
}
