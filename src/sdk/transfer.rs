//! Single-call NEP-17 transfer preparation, simulation and submission.

use super::{
	DEFAULT_RETRY_DELAY, FeePolicy, Neo, Token, TxHash, invalid_address_error,
	no_default_account_error, send_tx_with_retry, transaction_window,
};
use crate::{
	neo_builder::{AccountSigner, TransactionBuilder, TransactionError},
	neo_clients::{HttpProvider, RpcClient},
	neo_contract::{
		FungibleTokenContract, FungibleTokenTrait,
		gasless::{GaslessConfig, build_sponsored_signers},
	},
	neo_error::unified::NeoError,
	neo_protocol::Account,
	neo_types::{ContractParameter, InvocationResult, ScriptHash, ScriptHashExtension},
	neo_wallets::{WalletTrait, wallet::Wallet},
};
use num_bigint::BigInt;

fn validate_amount(amount: &BigInt) -> Result<(), NeoError> {
	if !crate::neo_contract::is_valid_transfer_amount(amount) {
		return Err(NeoError::validation(
			"amount",
			None::<String>,
			"Transfer amount must be between 0 and 2^255 - 1 base units",
		));
	}
	Ok(())
}

/// Build, sign, and send a NEP-17 transfer with retry-aware broadcast.
///
/// Shared by [`Neo::transfer`] and [`Transfer::execute`] so both paths get
/// identical script construction, validity window, and send semantics. The
/// 4th transfer argument carries `memo` when supplied (the receiving contract
/// sees it); otherwise `any` is passed.
pub async fn build_and_send_transfer(
	client: &RpcClient<HttpProvider>,
	from_account: &Account,
	to: &str,
	amount: u64,
	token: Token,
	memo: Option<&str>,
	max_attempts: u32,
	fee_policy: FeePolicy,
	sponsor: Option<&GaslessConfig>,
) -> Result<TxHash, NeoError> {
	build_and_send_transfer_exact(
		client,
		from_account,
		to,
		amount.into(),
		token,
		memo,
		max_attempts,
		fee_policy,
		sponsor,
	)
	.await
}

/// Submit a single NEP-17 transfer in full-precision integer base units.
/// The network fee is quoted only after the VM has returned Boolean true.
/// A configured sponsor's fee cap is applied before either signature is made.
/// A hash identifies the submission. Check [Neo::wait_for_nep17_transfer]
/// for the persisted result.
pub async fn build_and_send_transfer_exact(
	client: &RpcClient<HttpProvider>,
	from_account: &Account,
	to: &str,
	amount: BigInt,
	token: Token,
	memo: Option<&str>,
	max_attempts: u32,
	fee_policy: FeePolicy,
	sponsor: Option<&GaslessConfig>,
) -> Result<TxHash, NeoError> {
	submit(
		client,
		Source::Account(from_account),
		to,
		amount,
		token,
		memo,
		max_attempts,
		fee_policy,
		sponsor,
	)
	.await
}

pub(super) enum Source<'a> {
	Account(&'a Account),
	Wallet(&'a Wallet),
}

pub(super) async fn submit(
	client: &RpcClient<HttpProvider>,
	source: Source<'_>,
	to: &str,
	amount: BigInt,
	token: Token,
	memo: Option<&str>,
	max_attempts: u32,
	fee_policy: FeePolicy,
	sponsor: Option<&GaslessConfig>,
) -> Result<TxHash, NeoError> {
	let (sender, wallet) = match source {
		Source::Account(account) => (account, None),
		Source::Wallet(wallet) => {
			(wallet.default_account().ok_or_else(no_default_account_error)?, Some(wallet))
		},
	};
	let builder = prepare(client, sender, to, amount, &token, memo, sponsor).await?;
	// Sponsored fees are controlled by the sponsor's own policy.
	let policy = if sponsor.is_some() { FeePolicy::default() } else { fee_policy };
	let plan = builder
		.with_fee_policy(policy)
		.prepare_signing()
		.map_err(|e| NeoError::transaction("Cannot sign transfer", e))?;
	let (expiry, magic) = transaction_window(client, max_attempts, 5760, wallet).await?;
	let mut tx = plan
		.valid_until_block(expiry)
		.map_err(|e| NeoError::transaction("Invalid valid-until-block", e))?
		.sign_with_checks(magic, true, |system, network| {
			if let Some(config) = sponsor {
				config.permits_transaction_fee(system, network)?;
			}
			Ok(())
		})
		.await
		.map_err(|e| NeoError::transaction("Failed to sign transfer", e))?;
	let result =
		send_tx_with_retry(&mut tx, max_attempts, DEFAULT_RETRY_DELAY, "send transfer transaction")
			.await?;
	Ok(result.hash)
}

// No RPCs or signing. The caller decides whether to inspect or submit it.
async fn prepare<'a>(
	client: &'a RpcClient<HttpProvider>,
	from: &Account,
	to: &str,
	amount: BigInt,
	token: &Token,
	memo: Option<&str>,
	sponsor: Option<&GaslessConfig>,
) -> Result<TransactionBuilder<'a, HttpProvider>, NeoError> {
	validate_amount(&amount)?;
	let recipient = ScriptHash::from_address(to).map_err(|e| invalid_address_error("to", to, e))?;
	let hash = token.contract_hash();
	let signers = match sponsor {
		Some(config) => {
			config
				.permits_contract(&hash)
				.map_err(|e| NeoError::transaction("Sponsor policy rejected the transfer", e))?;
			build_sponsored_signers(from, config.sponsor())
				.map_err(|e| NeoError::transaction("Failed to build sponsored signers", e))?
		},
		None => vec![
			AccountSigner::called_by_entry(from)
				.map_err(|e| NeoError::transaction("Failed to create signer", e))?
				.into(),
		],
	};
	let contract = FungibleTokenContract::new(&hash, Some(client));
	let script = contract
		.build_transfer_script_exact(
			&from.get_script_hash(),
			&recipient,
			amount,
			memo.map(|text| ContractParameter::string(text.to_owned())),
		)
		.await
		.map_err(|e| {
			NeoError::contract(
				"Failed to build transfer script",
				Some(hash.to_hex()),
				Some("transfer".into()),
				e,
			)
		})?;
	TransactionBuilder::with_client(client)
		.set_script(Some(script))
		.set_signers(signers)
		.map_err(|e| NeoError::transaction("Failed to set signers", e))
}

/// Quick transfer builder for simplified token transfers
#[derive(Debug)]
pub struct Transfer {
	from: Wallet,
	to: String,
	amount: BigInt,
	token: Token,
	memo: Option<String>,
	/// The fee sponsor and its spending policy, if the transfer is sponsored.
	sponsor: Option<GaslessConfig>,
}

impl Transfer {
	/// Create a transfer in integer base units. See [Self::new_exact] for larger amounts.
	pub fn new(from: Wallet, to: impl Into<String>, amount: u64, token: Token) -> Self {
		Self { from, to: to.into(), amount: amount.into(), token, memo: None, sponsor: None }
	}

	/// Create a transfer in integer base units, checking the signed VM range.
	/// Use [super::DecimalAmount::raw_vm_integer] to convert decimal input.
	pub fn new_exact(
		from: Wallet,
		to: impl Into<String>,
		amount: BigInt,
		token: Token,
	) -> Result<Self, NeoError> {
		validate_amount(&amount)?;
		Ok(Self { from, to: to.into(), amount, token, memo: None, sponsor: None })
	}

	/// Add an optional memo to the transfer
	#[must_use]
	pub fn with_memo(mut self, memo: impl Into<String>) -> Self {
		self.memo = Some(memo.into());
		self
	}

	/// Sponsor the transfer's fees: `sponsor` pays instead of the sender.
	///
	/// The sponsor signs first and must have its private key available
	/// for submission. Previewing only needs its public account. Use [`Transfer::with_gasless_config`] to also
	/// limit what it pays for.
	#[must_use]
	pub fn with_sponsor(mut self, sponsor: &Account) -> Self {
		self.sponsor = Some(GaslessConfig::new(sponsor.clone()));
		self
	}

	/// Sponsor the transfer's fees under a spending policy
	/// (contract allow-list, fee cap).
	#[must_use]
	pub fn with_gasless_config(mut self, config: GaslessConfig) -> Self {
		self.sponsor = Some(config);
		self
	}

	/// Simulate the same script, sender and optional sponsor without signing.
	/// A watch-only wallet is sufficient. Inspect the stack with
	/// [InvocationResult::require_transfer_success]. The RPC node receives
	/// the script, including any memo. This does not quote the network fee.
	pub async fn simulate(
		&self,
		client: &RpcClient<HttpProvider>,
	) -> Result<InvocationResult, NeoError> {
		let sender = self.from.default_account().ok_or_else(no_default_account_error)?;
		let builder = prepare(
			client,
			sender,
			&self.to,
			self.amount.clone(),
			&self.token,
			self.memo.as_deref(),
			self.sponsor.as_ref(),
		)
		.await?;
		client
			.verify_expected_network()
			.await
			.map_err(|e| NeoError::provider("Transfer simulation network", e))?;
		builder.call_invoke_script().await.map_err(|e| match e {
			TransactionError::ProviderError(err) => NeoError::provider("Transfer simulation", err),
			other => NeoError::transaction("Failed to simulate transfer", other),
		})
	}

	/// Submit with the retry budget, fee policy and balance cache of a [Neo] client.
	pub async fn execute_with(self, neo: &Neo) -> Result<TxHash, NeoError> {
		neo.submit_transfer(
			&self.from,
			&self.to,
			self.amount,
			self.token,
			self.memo.as_deref(),
			self.sponsor.as_ref(),
		)
		.await
	}

	/// Submit with a standalone RPC client, using one attempt and default fees.
	pub async fn execute(self, client: &RpcClient<HttpProvider>) -> Result<TxHash, NeoError> {
		submit(
			client,
			Source::Wallet(&self.from),
			&self.to,
			self.amount,
			self.token,
			self.memo.as_deref(),
			1,
			FeePolicy::default(),
			self.sponsor.as_ref(),
		)
		.await
	}
}
