//! Transaction simulation: the execution result, the fees, the state effects and
//! the diagnostic trace of a script, as measured by the node before anything is
//! signed or sent.
//!
//! Every number in a [`SimulationResult`] is an answer from the node:
//!
//! - **Execution and system fee.** One `invokescript` call with diagnostics
//!   enabled runs the script against the current state. The VM state, the
//!   exception, the notifications and the gas it consumed are the node's answers,
//!   and the system fee the transaction must carry is that exact gas amount.
//! - **Network fee.** The unsigned transaction for the script, carrying one
//!   witness per signer, is priced by the node's `calculatenetworkfee`. This is
//!   the same call [`TransactionBuilder`](crate::neo_builder::TransactionBuilder)
//!   makes before signing, so the figure is the one the real transaction pays.
//!   A script that faults produces a transaction that cannot be sent, so its
//!   network fee and total fee are `None`.
//! - **State changes.** Storage entries come from the invocation diagnostics,
//!   balance deltas from NEP-17 `Transfer` notifications and contract
//!   deployments and updates from `ContractManagement` notifications.
//! - **Fee coverage.** The GAS balance of every signer is read from the node. A
//!   transaction is payable when at least one signer's balance covers the fee,
//!   which is the rule the chain applies when it verifies a transaction.
//!
//! Nothing is derived from constants. When a fact cannot be measured (the node
//! omits diagnostics, a balance lookup fails) the result says so in a warning
//! instead of filling in a value.
//!
//! ## Example
//!
//! ```rust,no_run
//! use std::sync::Arc;
//!
//! use neo3::neo_builder::{AccountSigner, ScriptBuilder, ScriptBuilderExt, Signer};
//! use neo3::neo_clients::{HttpProvider, RpcClient};
//! use neo3::neo_protocol::{Account, AccountTrait};
//! use neo3::sdk::transaction_simulator::TransactionSimulator;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = Arc::new(RpcClient::new(HttpProvider::new("http://localhost:10332")?));
//! let mut simulator = TransactionSimulator::new(client);
//!
//! let account = Account::create().map_err(|_| "account creation failed")?;
//! let signer: Signer = AccountSigner::called_by_entry(&account)
//!     .map_err(|_| "signer creation failed")?
//!     .into();
//! let script = ScriptBuilder::new().push_data(vec![0x01, 0x02]).to_bytes();
//!
//! let result = simulator.simulate_script(&script, vec![signer]).await?;
//!
//! println!("VM state: {:?}", result.vm_state);
//! if let Some(total_fee) = result.total_fee {
//!     println!("Fee: {} GAS", total_fee as f64 / 100_000_000.0);
//! }
//! for warning in &result.warnings {
//!     println!("{:?}: {}", warning.level, warning.message);
//! }
//! # Ok(())
//! # }
//! ```

use std::{
	collections::HashMap,
	fmt,
	sync::Arc,
	time::{Duration, SystemTime},
};

use base64::Engine as _;
use neo3_vm::VmState;
use num_bigint::BigInt;
use num_traits::{Signed, Zero};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::constants::native_contracts::CONTRACT_MANAGEMENT;
use crate::neo_builder::{
	GAS_TOKEN_HASH, ScriptBuilder, ScriptBuilderExt, Signer, Transaction, fee_estimate_witness,
	script_hash_from_uint160,
};
use crate::neo_clients::{APITrait, JsonRpcProvider, ProviderError, RpcClient};
use crate::neo_crypto::utils::ToHexString;
use crate::neo_error::unified::{ErrorRecovery, NeoError};
use crate::neo_types::{
	ContractParameter, ContractParameterExt, Diagnostics, InvocationResult, NeoVMStateType,
	Notification, ScriptHash, ScriptHashExtension, StackItem, StackValueExt,
};
use crate::sdk::DecimalAmount;

/// Decimal places of the GAS token; `gasconsumed` strings are quoted in GAS.
const GAS_DECIMALS: u8 = 8;
/// Name of the NEP-17 balance method.
const BALANCE_OF_METHOD: &str = "balanceOf";
/// Maximum number of simulation results kept in the in-memory cache.
const SIMULATION_CACHE_MAX_ENTRIES: usize = 256;
/// Lifetime of a cached simulation result.
const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);
/// Safety margin a [`GasEstimate`] reports on top of the exact system fee.
const DEFAULT_SAFETY_MARGIN_PERCENT: u8 = 10;
/// Execution cost above which a simulation carries the high-gas warning (0.1 GAS).
const HIGH_GAS_THRESHOLD: u64 = 10_000_000;
/// Number of NEP-17 transfers above which [`OptimizationRule::BatchTransfers`] reports.
const BATCH_TRANSFER_THRESHOLD: usize = 3;
/// Number of storage operations above which
/// [`OptimizationRule::MinimizeStorageOps`] reports.
const STORAGE_OPERATION_THRESHOLD: usize = 10;

/// Script hash of the `ContractManagement` native contract, the emitter of the
/// `Deploy` and `Update` notifications. The constant is the chain's `0x…` form,
/// whose digit order is the byte order the SDK stores script hashes in.
static CONTRACT_MANAGEMENT_HASH: Lazy<ScriptHash> = Lazy::new(|| {
	let bytes = hex::decode(CONTRACT_MANAGEMENT.trim_start_matches("0x"))
		.expect("CONTRACT_MANAGEMENT is valid hex");
	ScriptHash::from_slice(&bytes)
});
/// Address of the zero script hash, the source of mints and the sink of burns.
static ZERO_ADDRESS: Lazy<String> = Lazy::new(|| ScriptHash::zero().to_address());

/// Transaction simulation result
///
/// The outcome of running a script through the node, with the fees the real
/// transaction would pay and the state it would change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationResult {
	/// Whether the script executed to `HALT`
	pub success: bool,
	/// VM state after execution
	pub vm_state: NeoVMStateType,
	/// The exception the node reported for a faulted execution
	pub exception: Option<String>,
	/// Gas the script consumed, in GAS base units (`1e-8` GAS)
	pub gas_consumed: u64,
	/// System fee the transaction must carry: exactly the gas consumed
	pub system_fee: u64,
	/// Network fee quoted by the node for the unsigned transaction; `None` when
	/// the script faulted, because such a transaction cannot be sent
	pub network_fee: Option<u64>,
	/// `system_fee + network_fee`; `None` when the script faulted
	pub total_fee: Option<u64>,
	/// State changes the execution would cause
	pub state_changes: StateChanges,
	/// Notifications the execution raised
	pub notifications: Vec<Notification>,
	/// Values the script left on the evaluation stack
	pub return_values: Vec<StackItem>,
	/// Warnings about the transaction
	pub warnings: Vec<SimulationWarning>,
	/// Optimization suggestions
	pub suggestions: Vec<OptimizationSuggestion>,
}

/// State changes preview
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateChanges {
	/// Storage entries the execution read or wrote, as reported by the node's
	/// invocation diagnostics (empty when the node returned no diagnostics)
	pub storage: Vec<StorageChange>,
	/// Number of times each contract was entered during the execution, from the
	/// node's diagnostic call tree (empty when the node returned no diagnostics)
	pub invoked_contracts: HashMap<ScriptHash, usize>,
	/// Net token balance change per account address, derived from the NEP-17
	/// `Transfer` notifications; each value is a signed amount in the token's
	/// base units
	pub balances: HashMap<String, HashMap<ScriptHash, String>>,
	/// NEP-17 token transfers
	pub transfers: Vec<TokenTransfer>,
	/// Contracts deployed by the execution
	pub deployments: Vec<ContractDeployment>,
	/// Contracts updated by the execution
	pub updates: Vec<ContractUpdate>,
}

/// Storage entry touched by the execution
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageChange {
	/// Change state as reported by the node (for example `"Added"` or `"Changed"`)
	pub state: String,
	/// Storage key
	pub key: Vec<u8>,
	/// Value of the entry after the execution
	pub value: Vec<u8>,
}

/// Token transfer record
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenTransfer {
	/// Token contract hash
	pub token: ScriptHash,
	/// Token symbol, or the contract hash in hex when the node could not serve
	/// the token's `symbol` method
	pub symbol: String,
	/// Sender address
	pub from: String,
	/// Recipient address
	pub to: String,
	/// Transfer amount in the token's base units
	pub amount: String,
}

/// Contract deployed by the execution
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractDeployment {
	/// Hash of the deployed contract
	pub hash: ScriptHash,
}

/// Contract updated by the execution
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractUpdate {
	/// Hash of the updated contract
	pub hash: ScriptHash,
}

/// Warning about potential issues
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationWarning {
	/// Warning level (info, warning, error)
	pub level: WarningLevel,
	/// Warning message
	pub message: String,
	/// Suggested action
	pub suggestion: Option<String>,
}

/// Warning severity level
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum WarningLevel {
	/// The simulation is complete but some information was not available
	Info,
	/// The transaction can be sent but may not achieve what is intended
	Warning,
	/// The transaction cannot be sent
	Error,
}

/// Optimization suggestion
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizationSuggestion {
	/// Optimization type
	pub optimization_type: OptimizationType,
	/// Description of the optimization
	pub description: String,
	/// How to apply the optimization
	pub implementation: String,
}

/// Type of optimization
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum OptimizationType {
	/// Combine several transfers of the same token into one invocation.
	BatchOperations,
	/// Store a value that the script recomputes on every run.
	CacheResults,
	/// Read or write fewer storage entries per invocation.
	ReduceStorageOperations,
}

/// Transaction simulator
///
/// Runs scripts through the node and reports what the real transaction would
/// cost and change. Recent results are kept for the configured cache lifetime
/// so a repeated simulation of the same script and signers costs no RPC calls.
pub struct TransactionSimulator<P: JsonRpcProvider + 'static> {
	client: Arc<RpcClient<P>>,
	cache: HashMap<String, CachedSimulation>,
	cache_ttl: Duration,
	symbol_cache: HashMap<ScriptHash, String>,
	optimization_rules: Vec<OptimizationRule>,
	/// Safety margin a [`GasEstimate`] reports on top of the exact system fee.
	safety_margin_percent: u8,
}

impl<P: JsonRpcProvider + 'static> fmt::Debug for TransactionSimulator<P> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("TransactionSimulator")
			.field("cached_results", &self.cache.len())
			.field("cache_ttl", &self.cache_ttl)
			.field("optimization_rules", &self.optimization_rules)
			.field("safety_margin_percent", &self.safety_margin_percent)
			.finish()
	}
}

impl<P: JsonRpcProvider + 'static> TransactionSimulator<P> {
	/// Create a new transaction simulator
	pub fn new(client: Arc<RpcClient<P>>) -> Self {
		Self {
			client,
			cache: HashMap::new(),
			cache_ttl: DEFAULT_CACHE_TTL,
			symbol_cache: HashMap::new(),
			optimization_rules: Self::default_optimization_rules(),
			safety_margin_percent: DEFAULT_SAFETY_MARGIN_PERCENT,
		}
	}

	/// Simulate a transaction before submission
	///
	/// # Arguments
	///
	/// * `script` - The transaction script to simulate
	/// * `signers` - Transaction signers with their scopes; at least one is
	///   required, as for a real transaction
	///
	/// # Returns
	///
	/// A [`SimulationResult`] with the gas the script consumed, the fees the node
	/// quotes for the transaction, the state changes and any warnings.
	///
	/// # Errors
	///
	/// Returns a [`NeoError::Transaction`] when the script is empty or there is
	/// no signer, and a [`NeoError::Network`] when an RPC call fails.
	pub async fn simulate_transaction(
		&mut self,
		script: &[u8],
		signers: Vec<Signer>,
	) -> Result<SimulationResult, NeoError> {
		if script.is_empty() {
			return Err(invalid_simulation("The simulation script is empty"));
		}
		if signers.is_empty() {
			return Err(invalid_simulation(
				"A transaction needs at least one signer: its witness scopes decide what the script may do and what the fee is",
			));
		}

		// Check cache first; the key must cover signers because fees and
		// verification costs depend on their scopes and count.
		let cache_key = Self::calculate_cache_key(script, &signers);
		if let Some(cached) = self.cache.get(&cache_key)
			&& cached.is_valid()
		{
			return Ok(cached.result.clone());
		}

		// Perform simulation
		let result = self.perform_simulation(script, &signers).await?;

		// Drop expired entries before growing the cache further.
		self.cache.retain(|_, cached| cached.is_valid());
		if self.cache.len() >= SIMULATION_CACHE_MAX_ENTRIES
			&& let Some(oldest) = self
				.cache
				.iter()
				.min_by_key(|(_, cached)| cached.timestamp)
				.map(|(key, _)| key.clone())
		{
			self.cache.remove(&oldest);
		}
		self.cache.insert(
			cache_key,
			CachedSimulation {
				result: result.clone(),
				timestamp: SystemTime::now(),
				ttl: self.cache_ttl,
			},
		);

		Ok(result)
	}

	/// Simulate a script execution
	///
	/// Same evaluation path as [`Self::simulate_transaction`] (cached,
	/// with warnings and optimization suggestions). Kept as a separate
	/// entry point for API compatibility.
	pub async fn simulate_script(
		&mut self,
		script: &[u8],
		signers: Vec<Signer>,
	) -> Result<SimulationResult, NeoError> {
		self.simulate_transaction(script, signers).await
	}

	/// Estimate gas for a contract call
	///
	/// Builds the call script, simulates it and reports the exact fees next to a
	/// safety margin of [`TransactionSimulatorBuilder::safety_margin_percent`]
	/// over the system fee. The margin is a policy for callers who want headroom
	/// in the fee they attach; the fee itself is the node's figure.
	///
	/// # Arguments
	///
	/// * `contract` - The contract script hash
	/// * `method` - The contract method to invoke
	/// * `params` - Method parameters
	/// * `signers` - Transaction signers
	///
	/// # Returns
	///
	/// A [`GasEstimate`] with system fee, network fee, and total costs
	pub async fn estimate_gas(
		&mut self,
		contract: &ScriptHash,
		method: &str,
		params: &[ContractParameter],
		signers: Vec<Signer>,
	) -> Result<GasEstimate, NeoError> {
		// Build the script
		let script = ScriptBuilder::new()
			.contract_call(contract, method, params, None)
			.map_err(|err| NeoError::Contract {
				message: format!("Failed to build script: {}", err),
				contract: Some(contract.to_hex_big_endian()),
				method: Some(method.to_string()),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check the contract method and parameter types"),
			})?
			.to_bytes();

		// Simulate the script
		let simulation = self.simulate_script(&script, signers).await?;

		Ok(GasEstimate {
			system_fee: simulation.system_fee,
			network_fee: simulation.network_fee,
			total_fee: simulation.total_fee,
			gas_consumed: simulation.gas_consumed,
			safety_margin: Self::margin(simulation.system_fee, self.safety_margin_percent),
			warnings: simulation.warnings,
		})
	}

	/// Preview state changes for a transaction
	pub async fn preview_state_changes(
		&mut self,
		script: &[u8],
		signers: Vec<Signer>,
	) -> Result<StateChanges, NeoError> {
		let simulation = self.simulate_transaction(script, signers).await?;
		Ok(simulation.state_changes)
	}

	/// Perform the actual simulation
	async fn perform_simulation(
		&mut self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<SimulationResult, NeoError> {
		// Run the script with diagnostics enabled: one round trip returns the
		// VM result, the notifications and the storage trace.
		let invocation = self
			.client
			.invoke_script_diagnostics(hex::encode(script), signers.to_vec())
			.await
			.map_err(|err| network_error("invoke the script for simulation", err))?;

		let success = invocation.state == VmState::Halt;
		let gas_consumed = parse_gas_consumed(&invocation.gas_consumed)?;

		let transfers = self.parse_transfers(&invocation).await;
		let mut warnings = Vec::new();
		let state_changes = state_changes_from(&invocation, transfers, &mut warnings)?;

		let mut result = SimulationResult {
			success,
			vm_state: invocation.vm_state(),
			exception: invocation.exception.clone(),
			gas_consumed,
			system_fee: gas_consumed,
			network_fee: None,
			total_fee: None,
			state_changes,
			notifications: invocation.notifications.clone(),
			return_values: invocation.stack.clone(),
			warnings,
			suggestions: Vec::new(),
		};

		if success {
			let (network_fee, standard_size_signers) = self.network_fee(script, signers).await?;
			if !standard_size_signers.is_empty() {
				let listed = standard_size_signers
					.iter()
					.map(|hash| hash.to_hex_big_endian())
					.collect::<Vec<_>>()
					.join(", ");
				result.warnings.push(SimulationWarning {
					level: WarningLevel::Info,
					message: format!(
						"The network fee is quoted for a standard single-signature or multi-sig \
							 witness of these signers, whose verification script is not held locally: {listed}"
					),
					suggestion: Some(
						"A signer verified by any other script pays a different network fee"
							.to_string(),
					),
				});
			}
			let total_fee = gas_consumed.checked_add(network_fee).ok_or_else(|| {
				invalid_simulation("The transaction fee overflows a 64-bit integer")
			})?;
			result.network_fee = Some(network_fee);
			result.total_fee = Some(total_fee);
			self.check_fee_coverage(signers, total_fee, &mut result.warnings).await;
		} else {
			// The failure leads: a caller reading the first warning sees why the
			// transaction cannot be sent, before notes on what else was reported.
			let failure = SimulationWarning {
				level: WarningLevel::Error,
				message: format!(
					"Transaction simulation failed: {}",
					invocation
						.exception
						.as_deref()
						.unwrap_or("the node reported a fault without an exception")
				),
				suggestion: Some(
					"Review script logic and ensure all preconditions are met".to_string(),
				),
			};
			result.warnings.insert(0, failure);
		}

		// Check high gas consumption
		if result.gas_consumed > HIGH_GAS_THRESHOLD {
			result.warnings.push(SimulationWarning {
				level: WarningLevel::Warning,
				message: format!("High gas consumption: {} GAS", gas_string(result.gas_consumed)),
				suggestion: Some(
					"Consider optimizing the script or breaking into smaller transactions"
						.to_string(),
				),
			});
		}

		// Apply optimization rules
		result.suggestions = self.apply_optimization_rules(&result);

		Ok(result)
	}

	/// The network fee the node quotes for the unsigned transaction carrying
	/// `script` and `signers`, and the signers that were priced with a
	/// [`crate::neo_builder::PricedWitness::StandardSize`] witness because no verification script of
	/// theirs is held locally.
	///
	/// The transaction is assembled exactly as it would be for signing: one
	/// witness per signer so that the node can price every verification. The fee
	/// is the one the signed transaction pays unless a listed signer is verified
	/// by a script other than a standard single-signature or multi-sig one.
	async fn network_fee(
		&self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<(u64, Vec<ScriptHash>), NeoError> {
		let block_count = self
			.client
			.get_block_count()
			.await
			.map_err(|err| network_error("read the block count for the fee estimate", err))?;
		let valid_until_block = block_count
			.saturating_add(self.client.max_valid_until_block_increment())
			.saturating_sub(1);

		let mut transaction = Transaction {
			network: Some(self.client.as_ref()),
			version: 0,
			nonce: rand::random::<u32>(),
			valid_until_block,
			size: 0,
			sys_fee: 0,
			net_fee: 0,
			signers: signers.to_vec(),
			attributes: Vec::new(),
			script: script.to_vec(),
			witnesses: Vec::new(),
			block_count_when_sent: None,
		};
		let mut standard_size_signers = Vec::new();
		for signer in signers {
			let witness = fee_estimate_witness(signer)?;
			if !witness.is_actual() {
				standard_size_signers.push(*signer.get_signer_hash());
			}
			transaction.add_witness(witness.into_witness());
		}

		let transaction_hex = transaction.try_to_array().map_err(NeoError::from)?.to_hex_string();
		let fee = self
			.client
			.calculate_network_fee(transaction_hex)
			.await
			.map_err(|err| network_error("get the network fee for the fee estimate", err))?;

		let network_fee = u64::try_from(fee.network_fee).map_err(|_| {
			invalid_simulation(&format!(
				"The node reported a negative network fee: {}",
				fee.network_fee
			))
		})?;
		Ok((network_fee, standard_size_signers))
	}

	/// Warn when no signer can pay `total_fee`, following the chain's rule that
	/// the first signer whose GAS balance covers the fee pays it.
	async fn check_fee_coverage(
		&self,
		signers: &[Signer],
		total_fee: u64,
		warnings: &mut Vec<SimulationWarning>,
	) {
		let required = BigInt::from(total_fee);
		let mut largest_balance = BigInt::zero();
		let mut lookup_failures = Vec::new();

		for signer in signers {
			match self.gas_balance(signer.get_signer_hash()).await {
				Ok(balance) if balance >= required => return,
				Ok(balance) => largest_balance = largest_balance.max(balance),
				Err(err) => lookup_failures.push(format!("{}: {}", signer.get_signer_hash(), err)),
			}
		}

		if lookup_failures.is_empty() {
			warnings.push(SimulationWarning {
				level: WarningLevel::Warning,
				message: format!(
					"No signer can pay the fee of {} GAS; the largest signer balance is {} GAS",
					gas_string(total_fee),
					balance_string(&largest_balance)
				),
				suggestion: Some("Fund one of the signers with GAS before sending".to_string()),
			});
		} else {
			warnings.push(SimulationWarning {
				level: WarningLevel::Warning,
				message: format!(
					"The node did not report the GAS balance of every signer, so the fee of {} GAS could not be verified to be covered ({})",
					gas_string(total_fee),
					lookup_failures.join("; ")
				),
				suggestion: Some("Retry the simulation once the node answers balanceOf again".to_string()),
			});
		}
	}

	/// GAS balance of `account`, in base units, read from the token contract.
	async fn gas_balance(&self, account: &ScriptHash) -> Result<BigInt, ProviderError> {
		let result = self
			.client
			.invoke_function(
				&GAS_TOKEN_HASH,
				BALANCE_OF_METHOD.to_string(),
				vec![ContractParameter::h160(account)],
				None,
			)
			.await?;
		result.stack.first().and_then(|item| item.to_bigint()).ok_or_else(|| {
			ProviderError::ParseError(
				"The GAS balanceOf response does not carry an integer".to_string(),
			)
		})
	}

	/// NEP-17 `Transfer` notifications of the invocation as transfer records.
	///
	/// The notification state is a three-element array
	/// `[from: ByteString(20), to: ByteString(20), amount: Integer]`. States of
	/// another shape (for example NEP-11 transfers) are not NEP-17 transfers and
	/// are skipped.
	async fn parse_transfers(&mut self, result: &InvocationResult) -> Vec<TokenTransfer> {
		let mut transfers = Vec::new();
		for notification in &result.notifications {
			if notification.event_name != "Transfer" {
				continue;
			}
			if let Some(transfer) = self.parse_transfer_notification(notification).await {
				transfers.push(transfer);
			}
		}
		transfers
	}

	/// Parse one NEP-17 `Transfer` notification.
	async fn parse_transfer_notification(
		&mut self,
		notification: &Notification,
	) -> Option<TokenTransfer> {
		let state = notification.state.as_array_ref()?;
		let [from_item, to_item, amount_item] = state else {
			return None;
		};

		// From/to are script hashes; resolve the token symbol via the cache
		// so a multi-transfer script costs at most one `symbol()` RPC per token.
		let from = from_item.as_address()?.to_string();
		let to = to_item.as_address()?.to_string();
		let amount = amount_item.to_bigint()?.to_string();

		// The node models the emitting contract as its canonical `UInt160`.
		let contract = script_hash_from_uint160(&notification.contract);

		let token_symbol = if let Some(symbol) = self.symbol_cache.get(&contract) {
			symbol.clone()
		} else {
			match self.get_token_symbol(&contract).await {
				Ok(symbol) => {
					self.symbol_cache.insert(contract, symbol.clone());
					symbol
				},
				// Do not cache the fallback: a transient RPC failure should not
				// pin a hex string as the token's symbol for the simulator's lifetime.
				Err(_) => contract.to_hex(),
			}
		};

		Some(TokenTransfer { token: contract, symbol: token_symbol, from, to, amount })
	}

	/// Call the token's `symbol` method.
	async fn get_token_symbol(&self, contract: &ScriptHash) -> Result<String, NeoError> {
		let result = self
			.client
			.invoke_function(contract, "symbol".to_string(), vec![], None)
			.await
			.map_err(|err| network_error("read the token symbol", err))?;

		Self::extract_token_symbol(&result, contract)
	}

	/// The text of the single value a `symbol` call returned.
	fn extract_token_symbol(
		result: &InvocationResult,
		contract: &ScriptHash,
	) -> Result<String, NeoError> {
		let contract_hash = Some(contract.to_hex_big_endian());
		let item = result.stack.first().ok_or_else(|| NeoError::Contract {
			message: "Token symbol response stack is empty".to_string(),
			contract: contract_hash.clone(),
			method: Some("symbol".to_string()),
			source: None,
			recovery: ErrorRecovery::new().suggest("Inspect the raw contract response"),
		})?;

		item.as_string().ok_or_else(|| NeoError::Contract {
			message: "Token symbol response is not a string-compatible stack item".to_string(),
			contract: contract_hash,
			method: Some("symbol".to_string()),
			source: None,
			recovery: ErrorRecovery::new().suggest("Inspect the raw contract response"),
		})
	}

	/// The safety margin over a base fee: `percent` of `base_fee`, rounded up so
	/// the margin never undercuts the configured percentage.
	fn margin(base_fee: u64, percent: u8) -> u64 {
		base_fee.saturating_mul(u64::from(percent)).div_ceil(100)
	}

	/// Apply optimization rules
	fn apply_optimization_rules(&self, result: &SimulationResult) -> Vec<OptimizationSuggestion> {
		self.optimization_rules.iter().filter_map(|rule| rule.check(result)).collect()
	}

	/// Calculate the simulation cache key
	///
	/// Covers both the script and the signers: fees depend on signer count and
	/// scopes, so cached results must never be shared across signer sets.
	fn calculate_cache_key(script: &[u8], signers: &[Signer]) -> String {
		use sha2::{Digest, Sha256};
		let mut hasher = Sha256::new();
		hasher.update(script);
		hasher.update(format!("{signers:?}").as_bytes());
		hex::encode(hasher.finalize())
	}

	/// Default optimization rules
	fn default_optimization_rules() -> Vec<OptimizationRule> {
		vec![
			OptimizationRule::BatchTransfers,
			OptimizationRule::MinimizeStorageOps,
			OptimizationRule::CacheRepeatedCalls,
		]
	}
}

/// Assemble the state changes of an invocation from the node's diagnostics and
/// notifications. Warnings about information the node did not provide are
/// appended to `warnings`.
fn state_changes_from(
	invocation: &InvocationResult,
	transfers: Vec<TokenTransfer>,
	warnings: &mut Vec<SimulationWarning>,
) -> Result<StateChanges, NeoError> {
	let (storage, invoked_contracts) = match &invocation.diagnostics {
		Some(diagnostics) => (
			decode_storage_changes(&diagnostics.storage_changes)?,
			count_contract_calls(diagnostics),
		),
		None => {
			warnings.push(SimulationWarning {
				level: WarningLevel::Info,
				message: "The node returned no invocation diagnostics; storage changes and the contract call tree are not available".to_string(),
				suggestion: Some("Connect to a node that supports the diagnostics flag of invokescript".to_string()),
			});
			(Vec::new(), HashMap::new())
		},
	};

	let balances = balance_deltas(&transfers);
	let (deployments, updates) = contract_lifecycle(&invocation.notifications);

	Ok(StateChanges { storage, invoked_contracts, balances, transfers, deployments, updates })
}

/// Decode the base64 key and value of every storage change in the diagnostics.
fn decode_storage_changes(
	changes: &[crate::neo_types::StorageChange],
) -> Result<Vec<StorageChange>, NeoError> {
	let decode = |field: &str, text: &str| {
		base64::engine::general_purpose::STANDARD.decode(text).map_err(|err| {
			invalid_simulation(&format!(
				"The node reported a storage change whose {field} is not valid base64: {err}"
			))
		})
	};

	changes
		.iter()
		.map(|change| {
			Ok(StorageChange {
				state: change.state.clone(),
				key: decode("key", &change.key)?,
				value: decode("value", &change.value)?,
			})
		})
		.collect()
}

/// Count how many times each contract was entered, by walking the diagnostic
/// call tree. The tree is walked iteratively so that a deep call chain cannot
/// overflow the stack.
fn count_contract_calls(diagnostics: &Diagnostics) -> HashMap<ScriptHash, usize> {
	let mut counts = HashMap::new();
	let Some(root) = diagnostics.invoked_contracts.as_ref() else {
		return counts;
	};
	// The tree is walked iteratively so that a deep call chain cannot
	// overflow the stack.
	let mut pending = vec![root];
	while let Some(node) = pending.pop() {
		*counts.entry(script_hash_from_uint160(&node.hash)).or_insert(0usize) += 1;
		pending.extend(node.call.iter());
	}
	counts
}

/// Net balance change per account over `transfers`. The zero address is skipped:
/// it is the source of mints and the sink of burns, not an account.
fn balance_deltas(transfers: &[TokenTransfer]) -> HashMap<String, HashMap<ScriptHash, String>> {
	let mut balances: HashMap<String, HashMap<ScriptHash, BigInt>> = HashMap::new();
	for transfer in transfers {
		let Ok(amount) = transfer.amount.parse::<BigInt>() else {
			continue;
		};
		if transfer.from != *ZERO_ADDRESS {
			*balances
				.entry(transfer.from.clone())
				.or_default()
				.entry(transfer.token)
				.or_default() -= &amount;
		}
		if transfer.to != *ZERO_ADDRESS {
			*balances
				.entry(transfer.to.clone())
				.or_default()
				.entry(transfer.token)
				.or_default() += &amount;
		}
	}

	balances
		.into_iter()
		.map(|(address, changes)| {
			let changes =
				changes.into_iter().map(|(token, delta)| (token, delta.to_string())).collect();
			(address, changes)
		})
		.collect()
}

/// The contracts deployed and updated by the invocation, from the
/// `ContractManagement` `Deploy` and `Update` notifications.
fn contract_lifecycle(
	notifications: &[Notification],
) -> (Vec<ContractDeployment>, Vec<ContractUpdate>) {
	let mut deployments = Vec::new();
	let mut updates = Vec::new();
	for notification in notifications {
		if script_hash_from_uint160(&notification.contract) != *CONTRACT_MANAGEMENT_HASH {
			continue;
		}
		let Some(hash) = notification.state.get(0).and_then(|item| {
			let bytes = item.as_bytes()?;
			(bytes.len() == 20).then(|| script_hash_from_wire(bytes))
		}) else {
			continue;
		};
		match notification.event_name.as_str() {
			"Deploy" => deployments.push(ContractDeployment { hash }),
			"Update" => updates.push(ContractUpdate { hash }),
			_ => {},
		}
	}
	(deployments, updates)
}

/// Convert the 20 little-endian bytes a notification carries for a script hash
/// into the SDK's `ScriptHash`.
fn script_hash_from_wire(bytes: &[u8]) -> ScriptHash {
	let mut big_endian = bytes.to_vec();
	big_endian.reverse();
	// The caller checked the length.
	ScriptHash::from_slice(&big_endian)
}

/// Format a GAS amount in base units as a decimal GAS string.
fn gas_string(base_units: u64) -> String {
	DecimalAmount::try_from_raw(base_units.to_string(), GAS_DECIMALS)
		.map(|amount| amount.to_fixed_string())
		.unwrap_or_else(|_| base_units.to_string())
}

/// Format a token amount in base units as a decimal string.
fn balance_string(base_units: &BigInt) -> String {
	DecimalAmount::try_from_raw(base_units.abs().to_string(), GAS_DECIMALS)
		.map(|amount| {
			if base_units.is_negative() {
				format!("-{}", amount.to_fixed_string())
			} else {
				amount.to_fixed_string()
			}
		})
		.unwrap_or_else(|_| base_units.to_string())
}

/// A transaction-level failure of the simulation request itself.
fn invalid_simulation(message: &str) -> NeoError {
	NeoError::Transaction {
		message: message.to_string(),
		tx_hash: None,
		source: None,
		recovery: ErrorRecovery::new(),
	}
}

/// Convert the node's `gasconsumed` text into GAS base units, in either form
/// nodes quote it (integer base units or decimal GAS text).
fn parse_gas_consumed(gas_consumed: &str) -> Result<u64, NeoError> {
	let base_units = crate::neo_builder::parse_gas_consumed(gas_consumed)
		.map_err(|err| invalid_simulation(&err.to_string()))?;
	u64::try_from(base_units).map_err(|_| {
		invalid_simulation(&format!("The node reported a negative gas consumption: {base_units}"))
	})
}

/// An RPC failure while simulating.
fn network_error(action: &str, err: impl fmt::Display) -> NeoError {
	NeoError::Network {
		message: format!("Failed to {action}: {err}"),
		source: None,
		recovery: ErrorRecovery::new()
			.suggest("Check that the RPC node is reachable and synchronized")
			.suggest("Retry the simulation"),
	}
}

/// Optimization rule
///
/// A rule inspects a [`SimulationResult`] and reports an
/// [`OptimizationSuggestion`] when the execution shows the pattern it looks for.
/// A suggestion describes what the execution did; how much gas a change would
/// save can only be known by simulating the changed script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptimizationRule {
	/// Many NEP-17 transfers in one execution
	BatchTransfers,
	/// Many storage operations in one execution
	MinimizeStorageOps,
	/// The same contract entered more than once (needs the node's diagnostics)
	CacheRepeatedCalls,
}

impl OptimizationRule {
	fn check(&self, result: &SimulationResult) -> Option<OptimizationSuggestion> {
		match self {
			Self::BatchTransfers => {
				let count = result.state_changes.transfers.len();
				if count <= BATCH_TRANSFER_THRESHOLD {
					return None;
				}
				Some(OptimizationSuggestion {
					optimization_type: OptimizationType::BatchOperations,
					description: format!("The script makes {count} NEP-17 transfers"),
					implementation: "Expose a batch transfer method on the contract so one call moves every amount".to_string(),
				})
			},
			Self::MinimizeStorageOps => {
				let count = result.state_changes.storage.len();
				if count <= STORAGE_OPERATION_THRESHOLD {
					return None;
				}
				Some(OptimizationSuggestion {
					optimization_type: OptimizationType::ReduceStorageOperations,
					description: format!("The execution performs {count} storage operations"),
					implementation: "Keep values that are read repeatedly in locals and write each storage entry once".to_string(),
				})
			},
			Self::CacheRepeatedCalls => {
				let (contract, count) = result
					.state_changes
					.invoked_contracts
					.iter()
					.filter(|(_, count)| **count > 1)
					.max_by_key(|(_, count)| **count)?;
				Some(OptimizationSuggestion {
					optimization_type: OptimizationType::CacheResults,
					description: format!(
						"The contract {} is entered {count} times by this execution",
						contract.to_hex_big_endian()
					),
					implementation: "Read the contract's values once per call and pass them on instead of calling back into it".to_string(),
				})
			},
		}
	}
}

/// Cached simulation result
struct CachedSimulation {
	result: SimulationResult,
	timestamp: SystemTime,
	ttl: Duration,
}

impl CachedSimulation {
	fn is_valid(&self) -> bool {
		self.timestamp.elapsed().map(|d| d < self.ttl).unwrap_or(false)
	}
}

/// Gas estimation result
///
/// The fees the node quotes for the transaction that would carry the call,
/// and the safety margin the simulator is configured to report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GasEstimate {
	/// System fee in GAS base units: exactly the gas the script consumed
	pub system_fee: u64,
	/// Network fee in GAS base units; `None` when the script faulted
	pub network_fee: Option<u64>,
	/// Total fee in GAS base units (system + network); `None` when the script faulted
	pub total_fee: Option<u64>,
	/// Gas consumed by script execution, in GAS base units
	pub gas_consumed: u64,
	/// The configured safety margin over the system fee, in GAS base units
	pub safety_margin: u64,
	/// Any warnings about the estimation
	pub warnings: Vec<SimulationWarning>,
}

/// Transaction simulator builder
///
/// Fluent interface for creating a configured transaction simulator
/// with custom settings for caching and optimization rules.
pub struct TransactionSimulatorBuilder<P: JsonRpcProvider + 'static> {
	client: Option<Arc<RpcClient<P>>>,
	cache_duration: Duration,
	optimization_rules: Vec<OptimizationRule>,
	safety_margin_percent: u8,
}

impl<P: JsonRpcProvider + 'static> Default for TransactionSimulatorBuilder<P> {
	fn default() -> Self {
		Self::new()
	}
}

impl<P: JsonRpcProvider + 'static> TransactionSimulatorBuilder<P> {
	/// Create a new builder
	pub fn new() -> Self {
		Self {
			client: None,
			cache_duration: DEFAULT_CACHE_TTL,
			optimization_rules: Vec::new(),
			safety_margin_percent: DEFAULT_SAFETY_MARGIN_PERCENT,
		}
	}

	/// Set the RPC client
	#[must_use]
	pub fn client(mut self, client: Arc<RpcClient<P>>) -> Self {
		self.client = Some(client);
		self
	}

	/// Set cache duration
	#[must_use]
	pub fn cache_duration(mut self, duration: Duration) -> Self {
		self.cache_duration = duration;
		self
	}

	/// Add optimization rule
	#[must_use]
	pub fn add_optimization_rule(mut self, rule: OptimizationRule) -> Self {
		self.optimization_rules.push(rule);
		self
	}

	/// Set the safety margin a [`GasEstimate`] reports over the system fee,
	/// as a whole percentage (at most 100).
	///
	/// # Errors
	///
	/// The value is checked when the simulator is built.
	#[must_use]
	pub fn safety_margin_percent(mut self, percent: u8) -> Self {
		self.safety_margin_percent = percent;
		self
	}

	/// Build the simulator
	pub fn build(self) -> Result<TransactionSimulator<P>, NeoError> {
		let client = self.client.ok_or_else(|| NeoError::Configuration {
			message: "RPC client is required".to_string(),
			field: Some("client".to_string()),
			recovery: ErrorRecovery::new().suggest("Provide an RPC client using .client() method"),
		})?;
		if self.safety_margin_percent > 100 {
			return Err(invalid_simulation(
				"The safety margin must be a percentage between 0 and 100",
			));
		}

		let mut simulator = TransactionSimulator::new(client);
		simulator.cache_ttl = self.cache_duration;
		simulator.safety_margin_percent = self.safety_margin_percent;
		if !self.optimization_rules.is_empty() {
			simulator.optimization_rules = self.optimization_rules;
		}

		Ok(simulator)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_builder::{AccountSigner, TransactionSigner, WitnessScope};
	use crate::neo_clients::{HttpProvider, MockClient, MockProvider, RpcClient};
	use crate::neo_protocol::{Account, AccountTrait};
	use crate::neo_types::InvokedContract;
	use neo3_primitives::UInt160;
	use serde_json::{Value, json};
	use tokio::sync::Mutex;

	const MANAGEMENT_HASH: &str = "0xfffdc93764dbaddd97c48f252a53ea4643faa3fd";
	/// Network fee the `calculatenetworkfee.json` fixture reports.
	const MOCK_NETWORK_FEE: u64 = 1_230_610;

	fn signer() -> Signer {
		let account = Account::create().unwrap();
		AccountSigner::called_by_entry(&account).unwrap().into()
	}

	/// Base64 of a 20-byte script hash, as the node serializes a `ByteString`.
	fn hash_item(bytes: [u8; 20]) -> Value {
		json!({"type": "ByteString", "value": base64::engine::general_purpose::STANDARD.encode(bytes)})
	}

	/// The address a 20-byte little-endian script hash decodes to.
	fn address_of(bytes: [u8; 20]) -> String {
		StackItem::ByteString(bytes.to_vec()).as_address().unwrap().to_string()
	}

	/// A HALT invocation with diagnostics: one GAS transfer of 5 GAS, a contract
	/// deployment, one storage change and the GAS contract entered twice.
	fn halt_invocation(from: [u8; 20], to: [u8; 20], deployed: [u8; 20]) -> Value {
		json!({
			"script": "AQID",
			"state": "HALT",
			"gasconsumed": "0.00003100",
			"exception": null,
			"stack": [{"type": "ByteString", "value": "R0FT"}],
			"notifications": [
				{
					"contract": format!("0x{}", GAS_TOKEN_HASH.to_hex()),
					"eventname": "Transfer",
					// The canonical wire form: `state` is the JSON of one Array stack item.
					"state": {"type": "Array", "value": [hash_item(from), hash_item(to), {"type": "Integer", "value": "500000000"}]}
				},
				{
					"contract": MANAGEMENT_HASH,
					"eventname": "Deploy",
					"state": {"type": "Array", "value": [hash_item(deployed)]}
				}
			],
			"diagnostics": {
				"invokedcontracts": {
					"hash": MANAGEMENT_HASH,
					"call": [{"hash": format!("0x{}", GAS_TOKEN_HASH.to_hex()), "call": []}, {"hash": format!("0x{}", GAS_TOKEN_HASH.to_hex()), "call": []}]
				},
				"storagechanges": [{"state": "Changed", "key": "AQID", "value": "vw=="}]
			}
		})
	}

	/// An `invokefunction` result whose single stack item is the given integer.
	fn integer_result(value: &str) -> Value {
		json!({
			"script": "",
			"state": "HALT",
			"gasconsumed": "0.0100000",
			"exception": null,
			"stack": [{"type": "Integer", "value": value}]
		})
	}

	/// A mock node answering `invokescript` and `getblockcount`/`calculatenetworkfee`.
	/// `invokefunction` is answered only when a result is given.
	async fn mock_node(
		invokescript: Value,
		invokefunction: Option<Value>,
	) -> Arc<Mutex<MockClient>> {
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		let mut node = mock.lock().await;
		node.mock_response_ignore_param("invokescript", invokescript).await;
		node.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
			.await;
		node.mock_response_with_file_ignore_param(
			"calculatenetworkfee",
			"calculatenetworkfee.json",
		)
		.await;
		if let Some(result) = invokefunction {
			node.mock_response_ignore_param("invokefunction", result).await;
		}
		drop(node);
		mock
	}

	/// Answer the GAS `symbol` call with "GAS" (an exact-parameter rule wins
	/// over the any-parameter `invokefunction` rule).
	async fn mock_gas_symbol(mock: &Arc<Mutex<MockClient>>) {
		let mut node = mock.lock().await;
		node.mock_response(
			"invokefunction",
			json!([GAS_TOKEN_HASH.to_hex(), "symbol", [], []]),
			json!({
				"script": "",
				"state": "HALT",
				"gasconsumed": "0.0010000",
				"exception": null,
				"stack": [{"type": "ByteString", "value": "R0FT"}]
			}),
		)
		.await;
	}

	fn simulator(mock: &Arc<Mutex<MockClient>>) -> TransactionSimulator<MockProvider> {
		let client = Arc::new(mock.try_lock().expect("mock is not locked").into_client());
		TransactionSimulator::new(client)
	}

	fn offline_simulator() -> TransactionSimulator<HttpProvider> {
		let client = Arc::new(RpcClient::new(HttpProvider::new("http://localhost:10332").unwrap()));
		TransactionSimulator::new(client)
	}

	// ---- Input validation happens before any RPC call ----------------------

	#[tokio::test]
	async fn simulation_rejects_an_empty_script_and_missing_signers() {
		let mut simulator = offline_simulator();

		let err = simulator.simulate_transaction(&[], vec![signer()]).await.unwrap_err();
		match err {
			NeoError::Transaction { message, .. } => {
				assert!(message.contains("script is empty"), "{message}")
			},
			other => panic!("expected transaction error, got {other:?}"),
		}

		let err = simulator.simulate_transaction(&[1, 2, 3], vec![]).await.unwrap_err();
		match err {
			NeoError::Transaction { message, .. } => {
				assert!(message.contains("at least one signer"))
			},
			other => panic!("expected transaction error, got {other:?}"),
		}
	}

	// ---- A successful simulation reports the node's numbers -----------------

	#[tokio::test]
	async fn simulation_reports_the_node_fees_and_state_changes() {
		let from = [0x11u8; 20];
		let to = [0x22u8; 20];
		let deployed = [0x33u8; 20];
		let mock =
			mock_node(halt_invocation(from, to, deployed), Some(integer_result("1000000000000")))
				.await;
		mock_gas_symbol(&mock).await;
		let mut simulator = simulator(&mock);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();

		assert!(result.success);
		// The system fee is exactly the gas the script consumed (0.000031 GAS).
		assert_eq!(result.gas_consumed, 3_100);
		assert_eq!(result.system_fee, 3_100);
		// The network fee is the node's quote for the unsigned transaction.
		assert_eq!(result.network_fee, Some(MOCK_NETWORK_FEE));
		assert_eq!(result.total_fee, Some(3_100 + MOCK_NETWORK_FEE));
		assert!(result.exception.is_none());
		// The signer holds 10,000 GAS, so the fee is covered.
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);

		// Notifications and return values are the node's models, passed through.
		assert_eq!(result.notifications.len(), 2);
		assert_eq!(result.return_values.len(), 1);

		let changes = &result.state_changes;
		let transfer = &changes.transfers[0];
		assert_eq!(changes.transfers.len(), 1);
		assert_eq!(transfer.token, *GAS_TOKEN_HASH);
		assert_eq!(transfer.symbol, "GAS");
		assert_eq!(transfer.amount, "500000000");
		assert_eq!(transfer.from, address_of(from));
		assert_eq!(transfer.to, address_of(to));

		// Balance deltas are derived from the transfer.
		assert_eq!(changes.balances[&transfer.from][&*GAS_TOKEN_HASH], "-500000000");
		assert_eq!(changes.balances[&transfer.to][&*GAS_TOKEN_HASH], "500000000");

		// Storage changes are decoded from the diagnostics.
		assert_eq!(changes.storage.len(), 1);
		assert_eq!(changes.storage[0].state, "Changed");
		assert_eq!(changes.storage[0].key, vec![1, 2, 3]);
		assert_eq!(changes.storage[0].value, vec![0xbf]);

		// The call tree: ContractManagement once, GAS twice.
		assert_eq!(changes.invoked_contracts[&*CONTRACT_MANAGEMENT_HASH], 1);
		assert_eq!(changes.invoked_contracts[&*GAS_TOKEN_HASH], 2);

		// The deployment is the contract reported by the notification.
		let mut deployed_big_endian = deployed.to_vec();
		deployed_big_endian.reverse();
		assert_eq!(changes.deployments.len(), 1);
		assert_eq!(changes.deployments[0].hash, ScriptHash::from_slice(&deployed_big_endian));
		assert!(changes.updates.is_empty());

		// Only the repeated-call rule finds a pattern in this execution.
		assert_eq!(result.suggestions.len(), 1);
		assert!(matches!(result.suggestions[0].optimization_type, OptimizationType::CacheResults));
		assert!(result.suggestions[0].description.contains("entered 2 times"));
	}

	#[tokio::test]
	async fn simulation_prices_a_transaction_signer_as_a_standard_account() {
		let mock = mock_node(
			halt_invocation([1; 20], [2; 20], [3; 20]),
			Some(integer_result("1000000000000")),
		)
		.await;
		let mut simulator = simulator(&mock);
		let signer = Signer::TransactionSigner(
			TransactionSigner::new(ScriptHash::zero(), WitnessScope::CALLED_BY_ENTRY).unwrap(),
		);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer]).await.unwrap();

		assert_eq!(result.network_fee, Some(MOCK_NETWORK_FEE));
	}

	#[tokio::test]
	async fn a_simulation_is_cached_for_the_same_script_and_signers() {
		let mock = mock_node(
			halt_invocation([1; 20], [2; 20], [3; 20]),
			Some(integer_result("1000000000000")),
		)
		.await;
		let client = Arc::new(mock.lock().await.into_client());
		let mut simulator = TransactionSimulator::new(client.clone());

		// `take_requests` drains the mock, so every count below is the number of
		// RPC calls made since the previous one.
		let first = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();
		assert!(count_requests(&client) > 0, "the first simulation must call the node");

		// The same script and signers is served from the cache: no RPC call.
		let same_signer = signer();
		simulator
			.simulate_transaction(&[1, 2, 3], vec![same_signer.clone()])
			.await
			.unwrap();
		assert!(count_requests(&client) > 0);
		let cached = simulator.simulate_transaction(&[1, 2, 3], vec![same_signer]).await.unwrap();
		assert_eq!(count_requests(&client), 0, "a repeated simulation must not call the node");
		assert_eq!(cached.total_fee, first.total_fee);

		// A different signer set is a different cache key, so it is simulated again.
		simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();
		assert!(count_requests(&client) > 0, "new signers must be sent to the node");
	}

	fn count_requests(client: &RpcClient<MockProvider>) -> usize {
		client.as_ref().take_requests().len()
	}

	// ---- Warnings ----------------------------------------------------------

	#[tokio::test]
	async fn a_fee_no_signer_can_pay_is_reported() {
		let mock =
			mock_node(halt_invocation([1; 20], [2; 20], [3; 20]), Some(integer_result("1"))).await;
		let mut simulator = simulator(&mock);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();

		assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
		assert_eq!(result.warnings[0].level, WarningLevel::Warning);
		assert!(result.warnings[0].message.contains(&format!(
			"No signer can pay the fee of {} GAS; the largest signer balance is 0.00000001 GAS",
			gas_string(3_100 + MOCK_NETWORK_FEE)
		)));
	}

	#[tokio::test]
	async fn a_failed_balance_lookup_is_reported_instead_of_assumed() {
		// No `invokefunction` rule: the node cannot answer `balanceOf`.
		let mock = mock_node(halt_invocation([1; 20], [2; 20], [3; 20]), None).await;
		let mut simulator = simulator(&mock);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();

		let balance_warnings: Vec<_> = result
			.warnings
			.iter()
			.filter(|warning| warning.message.contains("could not be verified to be covered"))
			.collect();
		assert_eq!(balance_warnings.len(), 1, "{:?}", result.warnings);
	}

	#[tokio::test]
	async fn a_faulted_script_has_no_fee_and_an_error_warning() {
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		mock.lock()
			.await
			.mock_response_with_file_ignore_param("invokescript", "invokescript_fault.json")
			.await;
		// No getblockcount / calculatenetworkfee rule: pricing is never attempted.
		let mut simulator = simulator(&mock);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();

		assert!(!result.success);
		assert_eq!(result.gas_consumed, 984_030);
		assert_eq!(result.system_fee, 984_030);
		assert_eq!(result.network_fee, None);
		assert_eq!(result.total_fee, None);
		assert!(result.exception.as_deref().unwrap().starts_with("Method \"balanceOf\""));
		assert_eq!(result.warnings[0].level, WarningLevel::Error);
		assert!(result.warnings[0].message.starts_with("Transaction simulation failed"));
	}

	#[tokio::test]
	async fn missing_diagnostics_are_reported_not_invented() {
		let mut invocation = halt_invocation([1; 20], [2; 20], [3; 20]);
		invocation.as_object_mut().unwrap().remove("diagnostics");
		let mock = mock_node(invocation, Some(integer_result("1000000000000"))).await;
		let mut simulator = simulator(&mock);

		let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();

		assert!(result.state_changes.storage.is_empty());
		assert!(result.state_changes.invoked_contracts.is_empty());
		// What the node did report is still used.
		assert_eq!(result.state_changes.transfers.len(), 1);
		assert_eq!(result.state_changes.balances.len(), 2);
		let info: Vec<_> =
			result.warnings.iter().filter(|w| w.level == WarningLevel::Info).collect();
		assert_eq!(info.len(), 1);
		assert!(info[0].message.contains("no invocation diagnostics"));
	}

	#[tokio::test]
	async fn an_unparseable_gas_value_is_an_error() {
		let mut invocation = halt_invocation([1; 20], [2; 20], [3; 20]);
		invocation["gasconsumed"] = json!("not-a-number");
		let mock = mock_node(invocation, Some(integer_result("1000000000000"))).await;
		let mut simulator = simulator(&mock);

		let err = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap_err();
		match err {
			NeoError::Transaction { message, .. } => {
				assert!(message.contains("Failed to parse gas consumed"))
			},
			other => panic!("expected a transaction error, got {other:?}"),
		}
	}

	// ---- Gas estimates ----------------------------------------------------

	#[tokio::test]
	async fn estimate_gas_reports_exact_fees_and_the_configured_margin() {
		let mock = mock_node(
			halt_invocation([1; 20], [2; 20], [3; 20]),
			Some(integer_result("1000000000000")),
		)
		.await;
		let mut simulator = simulator(&mock);

		let estimate = simulator
			.estimate_gas(&ScriptHash::zero(), "decimals", &[], vec![signer()])
			.await
			.unwrap();

		assert_eq!(estimate.gas_consumed, 3_100);
		assert_eq!(estimate.system_fee, 3_100);
		assert_eq!(estimate.network_fee, Some(MOCK_NETWORK_FEE));
		assert_eq!(estimate.total_fee, Some(3_100 + MOCK_NETWORK_FEE));
		// 10% of 3,100 base units, rounded up.
		assert_eq!(estimate.safety_margin, 310);
		assert!(estimate.warnings.is_empty(), "{:?}", estimate.warnings);
	}

	#[tokio::test]
	async fn builder_validates_its_configuration() {
		let client: Arc<RpcClient<MockProvider>> = {
			let mock = MockClient::new().await;
			Arc::new(mock.into_client())
		};

		let err = TransactionSimulatorBuilder::<MockProvider>::new().build().unwrap_err();
		assert!(matches!(err, NeoError::Configuration { .. }));

		let simulator = TransactionSimulatorBuilder::new()
			.client(client.clone())
			.safety_margin_percent(0)
			.add_optimization_rule(OptimizationRule::BatchTransfers)
			.build()
			.unwrap();
		assert_eq!(simulator.safety_margin_percent, 0);
		assert_eq!(simulator.optimization_rules, vec![OptimizationRule::BatchTransfers]);

		let err = TransactionSimulatorBuilder::new()
			.client(client)
			.safety_margin_percent(101)
			.build()
			.unwrap_err();
		match err {
			NeoError::Transaction { message, .. } => assert!(message.contains("between 0 and 100")),
			other => panic!("expected transaction error, got {other:?}"),
		}
	}

	// ---- Pure helpers ------------------------------------------------------

	#[test]
	fn test_gas_consumed_converts_in_both_node_formats() {
		// A C# node quotes decimal GAS text: "0.0295453" GAS is 2_954_530 base
		// units. A float conversion would round sub-1-GAS values to a single
		// base unit.
		assert_eq!(parse_gas_consumed("0.0295453").unwrap(), 2_954_530);
		// The Rust and Go nodes quote integer base units.
		assert_eq!(parse_gas_consumed("984030").unwrap(), 984_030);
	}

	#[test]
	fn test_gas_consumed_rejects_malformed_values() {
		// 9 fractional digits exceed GAS' 8 decimals and are not silently rounded.
		assert!(parse_gas_consumed("0.123456789").is_err());
		assert!(parse_gas_consumed("-1").is_err());
		assert!(parse_gas_consumed("gas").is_err());
	}

	#[test]
	fn test_extract_token_symbol_reads_first_stack_item() {
		let result =
			InvocationResult::default().with_stack(vec![StackItem::ByteString(b"GAS".to_vec())]);

		let symbol = TransactionSimulator::<HttpProvider>::extract_token_symbol(
			&result,
			&ScriptHash::zero(),
		)
		.unwrap();
		assert_eq!(symbol, "GAS");
	}

	#[test]
	fn test_extract_token_symbol_rejects_non_string_items() {
		let result = InvocationResult::default().with_stack(vec![StackItem::Map(vec![])]);

		let err = TransactionSimulator::<HttpProvider>::extract_token_symbol(
			&result,
			&ScriptHash::zero(),
		)
		.unwrap_err();
		match err {
			NeoError::Contract { message, .. } => {
				assert!(message.contains("not a string-compatible"));
			},
			other => panic!("expected contract error, got {other:?}"),
		}
	}

	#[test]
	fn test_cache_key_covers_signers() {
		let signer_a = Signer::TransactionSigner(
			TransactionSigner::new(ScriptHash::zero(), WitnessScope::CALLED_BY_ENTRY).unwrap(),
		);
		let signer_b = Signer::TransactionSigner(
			TransactionSigner::new(ScriptHash::zero(), WitnessScope::GLOBAL).unwrap(),
		);

		let same_script = b"\x00\x01";
		assert_eq!(
			TransactionSimulator::<HttpProvider>::calculate_cache_key(
				same_script,
				std::slice::from_ref(&signer_a)
			),
			TransactionSimulator::<HttpProvider>::calculate_cache_key(
				same_script,
				std::slice::from_ref(&signer_a)
			)
		);
		assert_ne!(
			TransactionSimulator::<HttpProvider>::calculate_cache_key(
				same_script,
				std::slice::from_ref(&signer_a)
			),
			TransactionSimulator::<HttpProvider>::calculate_cache_key(
				same_script,
				std::slice::from_ref(&signer_b)
			)
		);
	}

	#[tokio::test]
	async fn test_transfer_notification_parses_real_state() {
		// symbol() has no mock answer, so the token falls back to its hash; the
		// parsed fields must still be the notification's real data.
		let mock = mock_node(json!({}), None).await;
		let mut simulator = simulator(&mock);

		// NEP-17 Transfer state: [from(20 bytes), to(20 bytes), amount]
		let from = [7u8; 20];
		let to = [9u8; 20];
		let state = StackItem::Array(vec![
			StackItem::ByteString(from.to_vec()),
			StackItem::ByteString(to.to_vec()),
			StackItem::Integer(1_000_000),
		]);
		let notification =
			Notification { contract: UInt160::zero(), event_name: "Transfer".to_string(), state };

		let transfer = simulator
			.parse_transfer_notification(&notification)
			.await
			.expect("well-formed transfer state should parse");

		assert_eq!(transfer.amount, "1000000");
		assert_eq!(transfer.from, address_of(from));
		assert_eq!(transfer.to, address_of(to));
		assert_eq!(transfer.token, ScriptHash::zero());
		assert_eq!(transfer.symbol, ScriptHash::zero().to_hex());
	}

	#[tokio::test]
	async fn test_transfer_notification_rejects_non_transfer_shapes() {
		let mock = mock_node(json!({}), None).await;
		let mut simulator = simulator(&mock);

		// NEP-11 transfers carry a 4-element state; they must be skipped, not
		// reported with a fabricated from/to/amount.
		let notification = Notification {
			contract: UInt160::zero(),
			event_name: "Transfer".to_string(),
			state: StackItem::Array(vec![
				StackItem::ByteString(vec![0, 0, 0]),
				StackItem::ByteString(vec![0, 0, 0]),
				StackItem::Integer(1),
				StackItem::ByteString(vec![0, 0, 0]),
			]),
		};

		assert!(simulator.parse_transfer_notification(&notification).await.is_none());
	}

	#[test]
	fn balance_deltas_hold_amounts_beyond_64_bits_and_skip_the_zero_address() {
		let mint = TokenTransfer {
			token: ScriptHash::zero(),
			symbol: "T".to_string(),
			from: ScriptHash::zero().to_address(),
			to: "recipient".to_string(),
			amount: "7".to_string(),
		};
		let burn = TokenTransfer {
			from: "recipient".to_string(),
			to: ScriptHash::zero().to_address(),
			amount: "3".to_string(),
			..mint.clone()
		};
		let too_wide = TokenTransfer {
			from: "recipient".to_string(),
			to: "other".to_string(),
			amount: "18446744073709551616".to_string(),
			..mint.clone()
		};

		let balances = balance_deltas(&[mint, burn, too_wide]);

		// The mints and burns skip the zero address; the recipient is debited by
		// the third transfer too: 7 - 3 - 2^64, kept exact instead of truncated.
		assert_eq!(balances.len(), 2);
		assert_eq!(balances["recipient"][&ScriptHash::zero()], "-18446744073709551612");
		assert_eq!(balances["other"][&ScriptHash::zero()], "18446744073709551616");
	}

	#[test]
	fn contract_lifecycle_reads_only_contract_management_notifications() {
		let management = UInt160::parse(MANAGEMENT_HASH).unwrap();
		let deployed = [0x33u8; 20];
		let mut deployed_big_endian = deployed.to_vec();
		deployed_big_endian.reverse();
		let notifications = vec![
			Notification {
				contract: management,
				event_name: "Deploy".to_string(),
				state: StackItem::Array(vec![StackItem::ByteString(deployed.to_vec())]),
			},
			Notification {
				contract: management,
				event_name: "Update".to_string(),
				state: StackItem::Array(vec![StackItem::ByteString([0x44u8; 20].to_vec())]),
			},
			// Not emitted by ContractManagement: not a lifecycle event.
			Notification {
				contract: UInt160::zero(),
				event_name: "Deploy".to_string(),
				state: StackItem::Array(vec![StackItem::ByteString([0x55u8; 20].to_vec())]),
			},
			// A short payload cannot name a contract.
			Notification {
				contract: management,
				event_name: "Deploy".to_string(),
				state: StackItem::Array(vec![StackItem::ByteString(vec![1])]),
			},
		];

		let (deployments, updates) = contract_lifecycle(&notifications);

		assert_eq!(deployments.len(), 1);
		assert_eq!(deployments[0].hash, ScriptHash::from_slice(&deployed_big_endian));
		assert_eq!(updates.len(), 1);
		let mut updated = [0x44u8; 20].to_vec();
		updated.reverse();
		assert_eq!(updates[0].hash, ScriptHash::from_slice(&updated));
	}

	#[test]
	fn contract_call_counts_follow_a_deep_call_tree() {
		// A thousand levels is far beyond what a diagnostic call tree can hold:
		// the VM caps its invocation stack at 64 frames. The walk keeps its own
		// stack, so the depth costs no call stack.
		const DEPTH: usize = 1_000;
		let mut node = InvokedContract { hash: UInt160::zero(), call: Vec::new() };
		for _ in 0..DEPTH {
			node = InvokedContract { hash: UInt160::zero(), call: vec![node] };
		}
		let diagnostics =
			Diagnostics { invoked_contracts: Some(node), storage_changes: Vec::new() };

		let counts = count_contract_calls(&diagnostics);

		assert_eq!(counts[&ScriptHash::zero()], DEPTH + 1);
	}

	#[test]
	fn simulation_result_survives_a_serde_roundtrip() {
		let result = SimulationResult {
			success: true,
			vm_state: NeoVMStateType::Halt,
			exception: None,
			gas_consumed: 1_000_000,
			system_fee: 1_000_000,
			network_fee: Some(500_000),
			total_fee: Some(1_500_000),
			state_changes: StateChanges {
				storage: vec![StorageChange {
					state: "Changed".to_string(),
					key: vec![1],
					value: vec![2],
				}],
				invoked_contracts: HashMap::from([(ScriptHash::zero(), 1usize)]),
				balances: HashMap::from([(
					"address".to_string(),
					HashMap::from([(ScriptHash::zero(), "-5".to_string())]),
				)]),
				transfers: vec![],
				deployments: vec![],
				updates: vec![],
			},
			notifications: vec![],
			return_values: vec![],
			warnings: vec![],
			suggestions: vec![],
		};

		let parsed: SimulationResult =
			serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();

		assert_eq!(parsed.total_fee, Some(1_500_000));
		assert_eq!(parsed.state_changes.invoked_contracts[&ScriptHash::zero()], 1);
		assert_eq!(parsed.state_changes.balances["address"][&ScriptHash::zero()], "-5");
	}

	#[test]
	fn warning_levels_and_gas_formatting() {
		assert_eq!(WarningLevel::Info, WarningLevel::Info);
		assert_ne!(WarningLevel::Warning, WarningLevel::Error);
		// A fee that overflows i64 still formats as a decimal.
		assert_eq!(gas_string(u64::MAX), "184467440737.09551615");
		assert_eq!(balance_string(&BigInt::from(-123_i64)), "-0.00000123");
		assert_eq!(balance_string(&BigInt::zero()), "0.00000000");
	}
}
