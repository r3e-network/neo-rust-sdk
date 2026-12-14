//! Transaction preparation, signing, submission, confirmation polling, and metrics for [`Neo`].

use std::time::Duration;

use super::{
	Neo, Network, Token, TxHash,
	config::sanitize_endpoint_label,
	fee::FeePolicy,
	no_default_account_error,
	retry::{self, DEFAULT_RETRY_DELAY, retry_network},
	transfer,
};
use crate::{
	neo_builder::{AccountSigner, BuilderError, TransactionBuilder, TransactionError},
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_contract::{ContractManagement, SmartContractTrait, gasless::GaslessConfig},
	neo_error::unified::{ErrorRecovery, NeoError},
	neo_protocol::{Account, ApplicationLog, RawTransaction},
	neo_types::{ContractParameter, ContractParameterExt, ScriptHash, ScriptHashExtension},
	neo_wallets::{WalletTrait, wallet::Wallet},
};

/// Computes a bounded `valid_until_block` height respecting the node's increment limit.
pub(super) fn compute_valid_until_block(
	block_count: u32,
	desired_increment: u32,
	max_increment: u32,
) -> Result<u32, NeoError> {
	crate::neo_builder::checked_valid_until_block(block_count, desired_increment.min(max_increment))
		.map_err(|error| NeoError::transaction("Invalid transaction validity window", error))
}

// Read the network first so even the first submitted transaction respects
// node limits. Signing reuses the cached version instead of fetching it again.
// Resolve the network and expiry together. Use this same magic when
// signing, even if the global default changes during fee estimation.
pub(super) async fn transaction_window(
	client: &RpcClient<HttpProvider>,
	attempts: u32,
	desired: u32,
	wallet: Option<&Wallet>,
) -> Result<(u32, u32), NeoError> {
	let expected = wallet.map(wallet_network).transpose()?.flatten();
	let (magic, limit) =
		retry_network("query transaction network", attempts, DEFAULT_RETRY_DELAY, || async {
			let magic = client.signing_network(expected).await?;
			let limit = client.node_version_ref().await?.protocol.max_valid_until_block_increment;
			Ok((magic, limit))
		})
		.await?;
	let count = retry_network("fetch current block count", attempts, DEFAULT_RETRY_DELAY, || {
		client.get_block_count()
	})
	.await?;
	let expiry = compute_valid_until_block(count, desired, limit)?;
	Ok((expiry, magic))
}

pub(super) fn wallet_network(wallet: &Wallet) -> Result<Option<u32>, NeoError> {
	wallet
		.expected_network_magic()
		.map_err(|err| NeoError::wallet("Read wallet network", err))
}

/// Send a signed transaction with bounded retry.
///
/// Mirrors [`retry_network`] but handles the borrow-checker constraint that
/// `Transaction::send_tx` takes `&mut self` — repeatedly borrowing the
/// transaction inside an `FnMut` closure is illegal, so we expand the loop
/// inline.
pub(super) async fn send_tx_with_retry<'a>(
	tx: &mut crate::neo_builder::Transaction<'a, HttpProvider>,
	attempts: u32,
	delay: Duration,
	context: &str,
) -> Result<RawTransaction, NeoError> {
	let attempts = attempts.max(1);
	for attempt in 1..=attempts {
		match tx.broadcast(true).await {
			Ok(result) => return Ok(result),
			Err(err @ TransactionError::BroadcastHashMismatch { expected: tx_id, .. }) => {
				return Err(NeoError::Transaction {
					message: err.to_string(),
					tx_hash: Some(format!("{tx_id:#x}")),
					source: Some(Box::new(err)),
					recovery: ErrorRecovery::new().suggest(
						"Check the local transaction hash on another RPC endpoint before resubmitting",
					),
				});
			},
			Err(err) => {
				let retry_delay = match &err {
					TransactionError::ProviderError(error)
						if attempt < attempts && error.is_retryable() =>
					{
						Some(
							error
								.retry_after()
								.unwrap_or_else(|| retry::backoff_delay(delay, attempt)),
						)
					},
					_ => None,
				};
				let Some(retry_delay) = retry_delay else {
					if let Some(hash) = tx.uncertain_submission() {
						return Err(NeoError::Transaction {
							message: format!("{context}: submission outcome unknown ({err})"),
							tx_hash: Some(format!("{hash:#x}")),
							source: Some(Box::new(err)),
							recovery: ErrorRecovery::new().suggest(
								"Check this transaction hash on a node before creating another transaction",
							),
						});
					}
					return Err(match err {
						TransactionError::ProviderError(error)
							if error.is_transaction_rejection() =>
						{
							NeoError::Transaction {
								message: format!("{}: {}", context, error),
								tx_hash: tx.tx_id().ok().map(|hash| format!("{hash:#x}")),
								source: Some(Box::new(error)),
								recovery: ErrorRecovery::new().suggest(
									"Review the transaction fees, policy, script, and signatures",
								),
							}
						},
						TransactionError::ProviderError(error) => {
							NeoError::provider(context, error)
						},
						other => NeoError::transaction(context, other),
					});
				};

				tracing::warn!(
					attempt = attempt,
					max_attempts = attempts,
					context = %context,
					error = %err,
					retry_delay = ?retry_delay,
					"send_tx failed; retrying"
				);
				tokio::time::sleep(retry_delay).await;
			},
		}
	}

	unreachable!("the retry loop executes at least once")
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn sign_and_send_plan<'a, F>(
	client: &RpcClient<HttpProvider>,
	builder: TransactionBuilder<'a, HttpProvider>,
	fee_policy: FeePolicy,
	max_attempts: u32,
	desired_increment: u32,
	wallet: Option<&Wallet>,
	require_transfer_success: bool,
	check_fees: F,
	sign_label: &str,
	send_context: &str,
) -> Result<RawTransaction, NeoError>
where
	F: FnOnce(i64, i64) -> Result<(), BuilderError>,
{
	let plan = builder
		.with_fee_policy(fee_policy)
		.prepare_signing()
		.map_err(|e| NeoError::transaction(&format!("Cannot sign {sign_label}"), e))?;
	let (expiry, magic) =
		transaction_window(client, max_attempts, desired_increment, wallet).await?;
	let mut tx = plan
		.valid_until_block(expiry)
		.map_err(|e| NeoError::transaction("Invalid valid-until-block", e))?
		.sign_with_checks(magic, require_transfer_success, check_fees)
		.await
		.map_err(|e| NeoError::transaction(&format!("Failed to sign {sign_label}"), e))?;
	send_tx_with_retry(&mut tx, max_attempts, DEFAULT_RETRY_DELAY, send_context).await
}

impl Neo {
	/// Transfer tokens from one address to another. Use [Self::transfer_exact] above `u64::MAX`.
	///
	/// Supply an amount in base units. For example, one GAS is 100,000,000
	/// units. The wallet's default account must be unlocked and funded.
	/// A successful return identifies a submitted transaction. Use
	/// [`Self::wait_for_nep17_transfer`] to check the contract's result.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::{Neo, Token};
	///
	/// async fn submit_one_gas(neo: &Neo, wallet: &Wallet, recipient: &str)
	///     -> Result<(), Box<dyn std::error::Error>>
	/// {
	///     let tx_hash = neo.transfer(wallet, recipient, 100_000_000, Token::GAS).await?;
	///     println!("Submitted transaction {tx_hash:#x}");
	///     Ok(())
	/// }
	/// ```
	pub async fn transfer(
		&self,
		from: &Wallet,
		to: &str,
		amount: u64,
		token: Token,
	) -> Result<TxHash, NeoError> {
		self.transfer_exact(from, to, amount.into(), token).await
	}

	/// Submit a NEP-17 transfer of exact base units from the default account.
	/// The amount must be a non-negative VM integer. The fee simulation must
	/// halt with one Boolean true. Confirm with [Self::wait_for_nep17_transfer].
	pub async fn transfer_exact(
		&self,
		from: &Wallet,
		to: &str,
		amount: num_bigint::BigInt,
		token: Token,
	) -> Result<TxHash, NeoError> {
		self.submit_transfer(from, to, amount, token, None, None).await
	}

	pub(super) async fn submit_transfer(
		&self,
		from: &Wallet,
		to: &str,
		amount: num_bigint::BigInt,
		token: Token,
		memo: Option<&str>,
		sponsor: Option<&GaslessConfig>,
	) -> Result<TxHash, NeoError> {
		let started = std::time::Instant::now();
		let result = transfer::submit(
			&self.client,
			transfer::Source::Wallet(from),
			to,
			amount,
			token,
			memo,
			self.config.retries.saturating_add(1),
			self.fee_policy,
			sponsor,
		)
		.await;
		self.record_transaction_metric("transfer", started.elapsed(), result.is_ok());
		self.finish_submission(result).await
	}

	// A lost reply can still mean a transfer took place. Drop cached balances
	// on any submission with a known ID, including ambiguous outcomes.
	pub(super) async fn finish_submission<T>(
		&self,
		result: Result<T, NeoError>,
	) -> Result<T, NeoError> {
		if matches!(&result, Ok(_) | Err(NeoError::Transaction { tx_hash: Some(_), .. })) {
			self.invalidate_balances().await;
		}
		result
	}

	async fn invalidate_balances(&self) {
		if let Some(cache) = &self.cache {
			cache.invalidate_by_prefix("balance:").await;
		}
	}

	/// Deploy a smart contract
	///
	/// Simplifies the contract deployment process.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let wallet = Wallet::new();
	/// let nef_bytes = Vec::new();
	/// // A deployment manifest must carry at least the contract `name` and `abi`.
	/// let manifest = r#"{"name":"MyContract","abi":{"methods":[],"events":[]}}"#.to_string();
	///
	/// let contract_hash = neo.deploy_contract(&wallet, nef_bytes, manifest).await?;
	/// println!("Contract deployed: {}", contract_hash);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn deploy_contract(
		&self,
		deployer: &Wallet,
		nef: Vec<u8>,
		manifest: String,
	) -> Result<ScriptHash, NeoError> {
		let started = std::time::Instant::now();
		let result = self.deploy_contract_inner(deployer, nef, manifest).await;
		self.record_transaction_metric("deploy", started.elapsed(), result.is_ok());
		result
	}

	async fn deploy_contract_inner(
		&self,
		deployer: &Wallet,
		nef: Vec<u8>,
		manifest: String,
	) -> Result<ScriptHash, NeoError> {
		use crate::neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt};
		use crate::neo_types::{ContractManifest, NefFile, NefFileExt};

		let deployer_account = deployer.default_account().ok_or_else(no_default_account_error)?;

		let nef_file = NefFile::from_bytes(&nef).map_err(|e| NeoError::Validation {
			message: format!("Invalid NEF file: {}", e),
			field: "nef".to_string(),
			value: None,
			recovery: ErrorRecovery::new()
				.suggest("Ensure the NEF bytes are valid")
				.suggest("Load the NEF file using std::fs::read"),
		})?;

		let manifest_bytes = manifest.as_bytes().to_vec();
		// Strict parse, exactly as the node validates the deployment: a manifest
		// without `name` or `abi` is rejected here instead of being sent to fail
		// on-chain.
		let manifest_struct: ContractManifest =
			serde_json::from_str(&manifest).map_err(|e| NeoError::Validation {
				message: format!("Invalid manifest JSON: {}", e),
				field: "manifest".to_string(),
				value: None,
				recovery: ErrorRecovery::new()
					.suggest("Ensure the manifest is valid JSON with `name` and `abi` fields")
					.suggest("Provide the full contract manifest"),
			})?;

		let contract_name = manifest_struct.name;
		if contract_name.is_empty() {
			return Err(NeoError::Validation {
				message: "Manifest is missing contract name".to_string(),
				field: "manifest.name".to_string(),
				value: None,
				recovery: ErrorRecovery::new()
					.suggest("Include a `name` field in the manifest")
					.suggest("Check your contract compiler output"),
			});
		}

		let nef_checksum = nef_file.checksum;

		let contract_script = ScriptBuilder::build_contract_script(
			&deployer_account.get_script_hash(),
			nef_checksum,
			&contract_name,
		)
		.map_err(|e| {
			NeoError::contract("Failed to derive contract script", None, Some("deploy".into()), e)
		})?;
		let expected_hash = ScriptHash::from_script(&contract_script);

		let management_hash = ContractManagement::<HttpProvider>::new(None).script_hash();
		let mut sb = ScriptBuilder::new();
		sb.contract_call(
			&management_hash,
			"deploy",
			&[
				ContractParameter::byte_array(nef),
				ContractParameter::byte_array(manifest_bytes),
				ContractParameter::any(),
			],
			Some(CallFlags::ALL),
		)
		.map_err(|e| {
			NeoError::contract(
				"Failed to build deploy script",
				Some(management_hash.to_hex()),
				Some("deploy".into()),
				e,
			)
		})?;

		self.submit_contract_script(deployer, deployer_account, sb.to_bytes(), "deploy")
			.await?;
		Ok(expected_hash)
	}

	/// Invoke a smart contract method (read-only)
	///
	/// For contract methods that don't modify state.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_types::{ContractParameter, ScriptHash};
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let contract_hash = ScriptHash::zero();
	/// let result = neo
	///     .invoke_read(&contract_hash, "balanceOf", Vec::<ContractParameter>::new())
	///     .await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn invoke_read(
		&self,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<serde_json::Value, NeoError> {
		let started = std::time::Instant::now();
		let result = self.invoke_read_inner(contract, method, params).await;
		self.record_operation("invoke_read", started.elapsed(), result.is_ok());
		result
	}

	async fn invoke_read_inner(
		&self,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<serde_json::Value, NeoError> {
		let max_attempts = self.config.retries.saturating_add(1);

		let result =
			retry_network("invoke read-only method", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client
					.invoke_function(contract, method.to_string(), params.clone(), None)
					.await
			})
			.await?;

		if result.has_state_fault() {
			return Err(NeoError::Contract {
				message: result
					.exception
					.clone()
					.unwrap_or_else(|| "Invocation resulted in FAULT state".to_string()),
				contract: Some(contract.to_hex()),
				method: Some(method.to_string()),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check contract parameters")
					.suggest("Ensure the method is safe/read-only"),
			});
		}

		serde_json::to_value(result).map_err(|e| NeoError::Other {
			message: format!("Failed to serialize invocation result: {}", e),
			source: None,
			recovery: ErrorRecovery::new(),
		})
	}

	/// Invoke a smart contract method (with transaction)
	///
	/// For contract methods that modify state.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_types::{ContractParameter, ScriptHash};
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let wallet = Wallet::new();
	/// let contract_hash = ScriptHash::zero();
	/// let tx_hash = neo
	///     .invoke_write(&wallet, &contract_hash, "transfer", Vec::<ContractParameter>::new())
	///     .await?;
	/// println!("Transaction sent: {}", tx_hash);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn invoke_write(
		&self,
		signer: &Wallet,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<TxHash, NeoError> {
		let started = std::time::Instant::now();
		let result = self.invoke_write_inner(signer, contract, method, params).await;
		self.record_transaction_metric("invoke", started.elapsed(), result.is_ok());
		result
	}

	async fn invoke_write_inner(
		&self,
		signer: &Wallet,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<TxHash, NeoError> {
		use crate::neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt};

		let signer_account = signer.default_account().ok_or_else(no_default_account_error)?;

		let mut sb = ScriptBuilder::new();
		sb.contract_call(contract, method, params.as_slice(), Some(CallFlags::ALL))
			.map_err(|e| {
				NeoError::contract(
					"Failed to build invocation script",
					Some(contract.to_hex()),
					Some(method.to_string()),
					e,
				)
			})?;

		self.submit_contract_script(signer, signer_account, sb.to_bytes(), "invocation")
			.await
	}

	async fn submit_contract_script(
		&self,
		wallet: &Wallet,
		account: &Account,
		script: Vec<u8>,
		operation: &str,
	) -> Result<TxHash, NeoError> {
		let signer = AccountSigner::called_by_entry(account)
			.map_err(|e| NeoError::transaction("Failed to create signer", e))?;
		let builder = TransactionBuilder::with_client(self.client.as_ref())
			.set_script(Some(script))
			.set_signers(vec![signer.into()])
			.map_err(|e| NeoError::transaction("Failed to set signer", e))?;
		let max_attempts = self.config.retries.saturating_add(1);
		let sign_label = format!("{operation} transaction");
		let send_context = format!("send {operation} transaction");
		let result = sign_and_send_plan(
			&self.client,
			builder,
			self.fee_policy,
			max_attempts,
			2400,
			Some(wallet),
			false,
			|_, _| Ok(()),
			&sign_label,
			&send_context,
		)
		.await;
		Ok(self.finish_submission(result).await?.hash)
	}

	/// Wait for the node to report a transaction height and verify the ID in that block.
	/// This requires `gettransactionheight` and `getblock` but no ApplicationLogs plugin.
	/// For VM success use [`Self::wait_for_tx`] or [`Self::wait_for_nep17_transfer`].
	///
	/// `timeout` bounds all RPC calls and polling delays. On timeout, query the same
	/// hash again before deciding whether to submit another transaction.
	///
	/// ```no_run
	/// use neo3::sdk::{Neo, TxHash};
	/// use std::time::Duration;
	///
	/// async fn resume(neo: &Neo, hash: TxHash) -> Result<(), Box<dyn std::error::Error>> {
	///     let height = neo.wait_for_inclusion(hash, Duration::from_secs(60)).await?;
	///     println!("{hash:#x} was included in block {height}");
	///     Ok(())
	/// }
	/// ```
	pub async fn wait_for_inclusion(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<u32, NeoError> {
		let result = self.client.wait_for_transaction_inclusion(tx_hash, timeout).await;
		self.finish_confirmation(result, "wait_for_inclusion").await
	}

	/// Convenience wrapper around [`Self::wait_for_confirmation`] taking a typed [`TxHash`].
	pub async fn wait_for_tx(&self, tx_hash: TxHash, timeout: Duration) -> Result<(), NeoError> {
		self.wait_for_successful_log(tx_hash, timeout).await.map(|_| ())
	}

	/// Check the result of a single NEP-17 call submitted by [`Self::transfer`].
	///
	/// The [NEP-17 standard](https://github.com/neo-project/proposals/blob/master/nep-17.mediawiki)
	/// permits a contract to halt normally and return `false` when a transfer is
	/// declined. This method requires one clean execution with exactly one
	/// Boolean `true` result. It does not verify the recipient, amount or token
	/// of an arbitrary transaction. Use [`Self::wait_for_application_log`] to
	/// inspect notifications, batched transfers or scripts that consume the result.
	pub async fn wait_for_nep17_transfer(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<(), NeoError> {
		self.wait_for_transfer(tx_hash, timeout).await
	}

	/// Confirm one NEP-11 or NEP-17 transfer with a Boolean return value.
	/// This requires a transaction application log. Use [Self::wait_for_inclusion]
	/// when only block inclusion is available. An expired timeout leaves the
	/// outcome unknown.
	pub async fn wait_for_transfer(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<(), NeoError> {
		let log = self.wait_for_application_log(tx_hash, timeout).await?;
		log.require_transfer_success().map_err(|error| NeoError::Transaction {
			message: error.to_string(),
			tx_hash: Some(format!("{tx_hash:#x}")),
			source: None,
			recovery: ErrorRecovery::new()
				.suggest("Inspect the transfer result and notifications before retrying"),
		})
	}

	async fn wait_for_successful_log(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<ApplicationLog, NeoError> {
		let log = self.wait_for_application_log(tx_hash, timeout).await?;
		if let Some(execution) = log.first_failed_execution() {
			return Err(NeoError::Transaction {
				message: format!(
					"Transaction failed with VM state {:?}{}",
					execution.vm_state,
					execution
						.exception_message
						.as_deref()
						.map(|e| format!(": {e}"))
						.unwrap_or_default()
				),
				tx_hash: Some(format!("{tx_hash:#x}")),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Inspect the application log for the failure reason")
					.suggest("Simulate the transaction before sending"),
			});
		}
		Ok(log)
	}

	/// Wait for all transaction executions to halt without exceptions.
	///
	/// A fault is returned as [`NeoError::Transaction`]. To inspect the stack,
	/// notifications or a faulted execution, use [`Self::wait_for_application_log`].
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	/// use std::time::Duration;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let tx_hash = "0x0000000000000000000000000000000000000000000000000000000000000000";
	/// neo.wait_for_confirmation(tx_hash, Duration::from_secs(60)).await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn wait_for_confirmation(
		&self,
		tx_hash: &str,
		timeout: Duration,
	) -> Result<(), NeoError> {
		let tx_h256 = tx_hash.parse::<TxHash>().map_err(|e| NeoError::Validation {
			message: format!("Invalid transaction hash: {}", e),
			field: "tx_hash".to_string(),
			value: Some(tx_hash.to_string()),
			recovery: ErrorRecovery::new().suggest("Provide a valid 0x-prefixed transaction hash"),
		})?;

		self.wait_for_tx(tx_h256, timeout).await
	}

	/// Wait for a matching transaction log with at least one application execution.
	///
	/// Returns the log for both `HALT` and `FAULT` without a second RPC lookup.
	/// Use [`ApplicationLog::is_successful`](crate::neo_protocol::ApplicationLog::is_successful)
	/// to check VM success and inspect the stack for contract-specific return values.
	/// For an error on `FAULT`, use [`Self::wait_for_tx`].
	///
	/// The timeout covers all RPC attempts and polling delays. A timeout does
	/// not imply the transaction failed. The node must support `getapplicationlog`.
	pub async fn wait_for_application_log(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<ApplicationLog, NeoError> {
		let result = self.client.wait_for_transaction_log(tx_hash, timeout).await;
		self.finish_confirmation(result, "wait_for_confirmation").await
	}

	async fn finish_confirmation<T>(
		&self,
		result: Result<T, TransactionError>,
		operation: &str,
	) -> Result<T, NeoError> {
		match result {
			Ok(value) => {
				// Balances may have been read while the transaction was pending.
				// Even a faulted transaction can charge fees.
				self.invalidate_balances().await;
				Ok(value)
			},
			Err(TransactionError::TrackingTimeout { timeout, .. }) => Err(NeoError::Timeout {
				duration: timeout,
				operation: operation.into(),
				recovery: ErrorRecovery::new()
					.suggest("Increase the timeout duration")
					.suggest("Check the transaction hash")
					.retryable(true),
			}),
			Err(TransactionError::ProviderError(error)) => {
				Err(NeoError::provider("poll transaction confirmation", error))
			},
			Err(other) => Err(other.into()),
		}
	}

	/// Return the number of blocks reported by the node, including the genesis block.
	pub async fn get_block_count(&self) -> Result<u32, NeoError> {
		let started = std::time::Instant::now();
		let result = self.fetch_block_count().await;
		self.record_operation("get_block_count", started.elapsed(), result.is_ok());
		result
	}

	/// Return the zero-based index of the latest block. Genesis has height zero.
	///
	/// Use [Self::get_block_count] for the raw count. A node reporting an empty
	/// chain has no latest block and produces a network error here.
	pub async fn get_block_height(&self) -> Result<u32, NeoError> {
		let started = std::time::Instant::now();
		let result = self.fetch_block_count().await.and_then(|count| {
			count.checked_sub(1).ok_or_else(|| NeoError::Network {
				message: "Cannot determine block height from a zero block count".into(),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check that the node has initialized its genesis block"),
			})
		});
		self.record_operation("get_block_height", started.elapsed(), result.is_ok());
		result
	}

	async fn fetch_block_count(&self) -> Result<u32, NeoError> {
		let max_attempts = self.config.retries.saturating_add(1);
		retry_network("fetch block count", max_attempts, DEFAULT_RETRY_DELAY, || async {
			self.client.get_block_count().await
		})
		.await
	}

	/// Human-readable network label for metrics and diagnostics.
	pub(super) fn network_label(&self) -> String {
		match &self.network {
			Network::MainNet => "mainnet".to_string(),
			Network::TestNet => "testnet".to_string(),
			Network::Custom(endpoint) => sanitize_endpoint_label(endpoint),
		}
	}

	/// Record an SDK read operation when metrics are enabled.
	///
	/// No-op unless [`SdkConfig::metrics_enabled`] was set and the process
	/// initialized the monitoring registry (`crate::monitoring::metrics::init`).
	pub(super) fn record_operation(&self, operation: &str, duration: Duration, success: bool) {
		if !self.config.metrics_enabled {
			return;
		}
		let endpoint_label = sanitize_endpoint_label(self.endpoint());
		crate::monitoring::metrics::record_rpc_request(
			operation,
			&endpoint_label,
			duration.as_secs_f64(),
			success,
		);
	}

	/// Record an SDK transaction when metrics are enabled.
	fn record_transaction_metric(&self, tx_type: &str, duration: Duration, success: bool) {
		if !self.config.metrics_enabled {
			return;
		}
		crate::monitoring::metrics::record_transaction(
			tx_type,
			&self.network_label(),
			duration.as_secs_f64(),
			success,
		);
	}
}
