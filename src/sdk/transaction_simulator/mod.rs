//! Simulate a script before signing or sending a transaction.
//!
//! - **Execution.** `invokescript` returns the VM state, exception, stack,
//!   notifications and consumed GAS. The system fee equals the consumed GAS.
//! - **Network fee.** On `HALT` without an exception, the simulator calls
//!   `calculatenetworkfee` with one witness per signer. A warning names
//!   signers priced using a standard witness size. A different verification
//!   script can change the quoted fee.
//! - **State changes.** The preview combines storage diagnostics, NEP-17
//!   `Transfer` events and `ContractManagement` notifications. Missing
//!   diagnostics produce a warning.
//! - **Fee coverage.** The simulator checks the first signer's GAS balance
//!   against the total fee. A low balance and an unavailable balance produce
//!   distinct warnings. A successful VM result alone does not verify coverage.
//!
//! Results are cached for 60 seconds by default. Use
//! [`TransactionSimulatorBuilder::cache_duration`] with [`Duration::ZERO`]
//! to fetch fresh results for each simulation.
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
//!     println!("Total fee in GAS base units: {total_fee}");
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
	time::{Duration, Instant},
};

#[cfg(test)]
use base64::Engine as _;
use num_bigint::BigInt;
#[cfg(test)]
use num_traits::Zero;

use crate::neo_builder::{
	PricedWitness, ScriptBuilder, ScriptBuilderExt, Signer, Transaction, TransactionBuilder,
	fee_estimate_witness, script_hash_from_uint160,
};
use crate::neo_clients::{APITrait, JsonRpcProvider, RpcClient};
use crate::neo_contract::{decode_token_integer, decode_token_symbol};
use crate::neo_error::unified::{ErrorRecovery, NeoError};
#[cfg(test)]
use crate::neo_types::Diagnostics;
use crate::neo_types::{
	ContractParameter, InvocationResult, Notification, ScriptHash, ScriptHashExtension, StackItem,
	StackValueExt,
};

/// Maximum number of simulation results kept in the in-memory cache.
const SIMULATION_CACHE_MAX_ENTRIES: usize = 256;
/// Lifetime of a cached simulation result.
const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);
/// Safety margin a [`GasEstimate`] reports on top of the exact system fee.
const DEFAULT_SAFETY_MARGIN_PERCENT: u8 = 10;

mod analysis;
#[cfg(test)]
mod tests;
mod types;

pub use analysis::OptimizationRule;
#[cfg(test)]
use analysis::{
	CONTRACT_MANAGEMENT_HASH, balance_deltas, contract_lifecycle, count_contract_calls,
};
use analysis::{
	CachedSimulation, HIGH_GAS_THRESHOLD, balance_string, gas_string, invalid_simulation,
	network_error, parse_gas_consumed, state_changes_from,
};
pub use types::{
	ContractDeployment, ContractUpdate, GasEstimate, OptimizationSuggestion, OptimizationType,
	SimulationResult, SimulationWarning, StateChanges, StorageChange, TokenTransfer, WarningLevel,
};

/// Transaction simulator
///
/// Runs scripts through the node and reports what the real transaction would
/// cost and change. Recent results are kept for the configured cache lifetime
/// so a repeated simulation of the same script and signers costs no RPC calls.
pub struct TransactionSimulator<P: JsonRpcProvider + 'static> {
	client: Arc<RpcClient<P>>,
	cache: HashMap<[u8; 32], CachedSimulation>,
	cache_ttl: Duration,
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
			optimization_rules: Self::default_optimization_rules(),
			safety_margin_percent: DEFAULT_SAFETY_MARGIN_PERCENT,
		}
	}

	/// Simulate a transaction before submission.
	///
	/// The client checks an explicit network pin before invoking the script.
	/// On successful execution, the fee request includes the simulated system
	/// fee and an expiry based on the node's version and block count.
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

		if script.len() > crate::config::NeoConstants::MAX_TRANSACTION_SCRIPT_SIZE as usize {
			return Err(invalid_simulation(
				"The simulation script exceeds the N3 transaction script size limit",
			));
		}
		Signer::validate_list(&signers)
			.map_err(|err| NeoError::transaction("Invalid simulation signers", err))?;

		// A faulty execution can still be inspected when a witness cannot
		// be priced. Skip caching in that case and let the normal fee path
		// report the error only if execution succeeds.
		let Some((cache_key, witnesses)) = (!self.cache_ttl.is_zero())
			.then(|| Self::prepare_cache_entry(script, &signers))
			.flatten()
		else {
			return self.perform_simulation(script, &signers, None).await;
		};
		if let Some(cached) = self.cache.get(&cache_key)
			&& cached.is_valid()
		{
			return Ok(cached.result.clone());
		}

		let result = self.perform_simulation(script, &signers, Some(witnesses)).await?;

		// Drop expired entries before growing the cache further.
		self.cache.retain(|_, cached| cached.is_valid());
		if self.cache.len() >= SIMULATION_CACHE_MAX_ENTRIES
			&& let Some(oldest) = self
				.cache
				.iter()
				.min_by_key(|(_, cached)| cached.timestamp)
				.map(|(key, _)| *key)
		{
			self.cache.remove(&oldest);
		}
		self.cache.insert(
			cache_key,
			CachedSimulation {
				result: result.clone(),
				timestamp: Instant::now(),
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
		witnesses: Option<Vec<PricedWitness>>,
	) -> Result<SimulationResult, NeoError> {
		self.client
			.verify_expected_network()
			.await
			.map_err(|err| network_error("verify the simulation network", err))?;
		// Run the script with diagnostics enabled: one round trip returns the
		// VM result, the notifications and the storage trace.
		let invocation = self
			.client
			.invoke_script_diagnostics_bytes(script, signers)
			.await
			.map_err(|err| network_error("invoke the script for simulation", err))?;

		let success = !invocation.has_state_fault();
		let gas_consumed = parse_gas_consumed(&invocation.gas_consumed)?;

		let transfers = self.parse_transfers(&invocation).await;
		let mut warnings = Vec::new();
		let state_changes = state_changes_from(&invocation, transfers, &mut warnings)?;

		let mut result = SimulationResult {
			success,
			vm_state: invocation.vm_state(),
			exception: invocation.result.exception,
			gas_consumed,
			system_fee: gas_consumed,
			network_fee: None,
			total_fee: None,
			state_changes,
			notifications: invocation.result.notifications,
			return_values: invocation.result.stack,
			warnings,
			suggestions: Vec::new(),
		};

		if success {
			let (network_fee, standard_size_signers) =
				self.network_fee(script, signers, witnesses, gas_consumed).await?;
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
			let total_fee = gas_consumed
				.checked_add(network_fee)
				.filter(|&sum| sum <= i64::MAX as u64)
				.ok_or_else(|| {
					invalid_simulation("The total fee exceeds the N3 signed 64-bit limit")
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
					result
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
		witnesses: Option<Vec<PricedWitness>>,
		system_fee: u64,
	) -> Result<(u64, Vec<ScriptHash>), NeoError> {
		let sys_fee = i64::try_from(system_fee)
			.map_err(|_| invalid_simulation("The system fee exceeds the N3 signed 64-bit limit"))?;
		let valid_until_block =
			self.client.get_max_valid_until_block().await.map_err(|err| match err {
				crate::neo_builder::TransactionError::ProviderError(error) => {
					network_error("read the node's validity window", error)
				},
				other => NeoError::transaction("Invalid transaction validity window", other),
			})?;

		let mut transaction = Transaction {
			network: Some(self.client.as_ref()),
			version: 0,
			nonce: rand::random::<u32>(),
			valid_until_block,
			size: 0,
			sys_fee,
			net_fee: 0,
			signers: signers.to_vec(),
			attributes: Vec::new(),
			script: script.to_vec(),
			witnesses: Vec::new(),
			submission: None,
		};
		let mut standard_size_signers = Vec::new();
		let witnesses = match witnesses {
			Some(ready) => ready,
			None => signers.iter().map(fee_estimate_witness).collect::<Result<_, _>>()?,
		};
		for (signer, witness) in signers.iter().zip(witnesses) {
			if !witness.is_actual() {
				standard_size_signers.push(*signer.get_signer_hash());
			}
			transaction.witnesses.push(witness.into_witness());
		}

		let bytes = transaction.try_to_array().map_err(NeoError::from)?;
		if bytes.len() > crate::config::NeoConstants::MAX_TRANSACTION_SIZE as usize {
			return Err(invalid_simulation("The simulated transaction exceeds the N3 size limit"));
		}
		let fee = self
			.client
			.calculate_network_fee_bytes(&bytes)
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

	/// Warn when the fee payer (`signers.first()`) cannot pay `total_fee`.
	async fn check_fee_coverage(
		&self,
		signers: &[Signer],
		total_fee: u64,
		warnings: &mut Vec<SimulationWarning>,
	) {
		let Some(fee_payer) = signers.first() else {
			warnings.push(SimulationWarning {
				level: WarningLevel::Warning,
				message: format!(
					"No fee-paying signer configured to pay the fee of {} GAS",
					gas_string(total_fee)
				),
				suggestion: Some("Add a sender signer funded with GAS before sending".to_string()),
			});
			return;
		};

		let required = BigInt::from(total_fee);
		match TransactionBuilder::fee_payer_balance(&self.client, fee_payer.get_signer_hash()).await
		{
			Ok(balance) if balance >= required => {},
			Ok(balance) => {
				warnings.push(SimulationWarning {
					level: WarningLevel::Warning,
					message: format!(
						"Fee payer ({}) has {} GAS, below the required {} GAS",
						fee_payer.get_signer_hash(),
						balance_string(&balance),
						gas_string(total_fee)
					),
					suggestion: Some(
						"Fund the first signer (fee payer) with GAS before sending".to_string(),
					),
				});
			},
			Err(err) => {
				warnings.push(SimulationWarning {
					level: WarningLevel::Warning,
					message: format!(
						"The node did not report the GAS balance of fee payer {}, so the fee of {} GAS could not be verified to be covered ({})",
						fee_payer.get_signer_hash(),
						gas_string(total_fee),
						err
					),
					suggestion: Some(
						"Retry the simulation once the node answers balanceOf again".to_string(),
					),
				});
			},
		}
	}

	/// NEP-17 `Transfer` notifications of the invocation as transfer records.
	///
	/// The notification state is a three-element array
	/// `[from: ByteString(20), to: ByteString(20), amount: Integer]`. States of
	/// another shape (for example NEP-11 transfers) are not NEP-17 transfers and
	/// are skipped.
	async fn parse_transfers(&mut self, result: &InvocationResult) -> Vec<TokenTransfer> {
		let mut transfers = Vec::new();
		// Remember unavailable symbols only for this invocation. Repeated
		// transfers share one lookup and a later simulation can retry.
		let mut symbols = HashMap::new();
		for notification in &result.notifications {
			if notification.event_name != "Transfer" {
				continue;
			}
			if let Some(transfer) =
				self.parse_transfer_notification(notification, &mut symbols).await
			{
				transfers.push(transfer);
			}
		}
		transfers
	}

	/// Parse one NEP-17 `Transfer` notification.
	async fn parse_transfer_notification(
		&mut self,
		notification: &Notification,
		symbols: &mut HashMap<ScriptHash, String>,
	) -> Option<TokenTransfer> {
		let state = notification.state.as_array_ref()?;
		let [from_item, to_item, amount_item] = state else {
			return None;
		};

		// From/to are script hashes (or Null on mint/burn); resolve the token symbol via
		// the cache so a multi-transfer script costs at most one `symbol()` RPC per token.
		let parse_participant = |item: &StackItem| -> Option<String> {
			if matches!(item, StackItem::Null) {
				Some(String::new())
			} else {
				Some(item.as_address()?.to_string())
			}
		};
		let from = parse_participant(from_item)?;
		let to = parse_participant(to_item)?;
		let amount =
			decode_token_integer::<BigInt>(amount_item, "Transfer amount").ok()?.to_string();

		// The node models the emitting contract as its canonical `UInt160`.
		let contract = script_hash_from_uint160(&notification.contract);

		let token_symbol = match symbols.entry(contract) {
			std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
			std::collections::hash_map::Entry::Vacant(entry) => {
				let symbol =
					self.get_token_symbol(&contract).await.unwrap_or_else(|_| contract.to_hex());
				entry.insert(symbol).clone()
			},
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
		let invalid = |detail: &str| NeoError::Contract {
			message: format!("Invalid token symbol response: {detail}"),
			contract: Some(contract.to_hex_big_endian()),
			method: Some("symbol".to_string()),
			source: None,
			recovery: ErrorRecovery::new().suggest("Inspect the raw contract response"),
		};
		if result.has_state_fault() {
			return Err(invalid("the invocation failed"));
		}
		let [item] = result.stack.as_slice() else {
			return Err(invalid("expected one stack item"));
		};
		decode_token_symbol(item)
			.map(str::to_owned)
			.map_err(|err| invalid(&err.to_string()))
	}

	/// The safety margin over a base fee: `percent` of `base_fee`, rounded up so
	/// the margin never undercuts the configured percentage.
	fn margin(base_fee: u64, percent: u8) -> u64 {
		super::fee::fee_margin(base_fee, percent)
	}

	/// Apply optimization rules
	fn apply_optimization_rules(&self, result: &SimulationResult) -> Vec<OptimizationSuggestion> {
		self.optimization_rules.iter().filter_map(|rule| rule.check(result)).collect()
	}

	/// Hash the script, ordered signer payloads and the witnesses used for
	/// pricing. Account labels and other local wallet metadata have no effect.
	/// Reuse the prepared witnesses on a cache miss.
	fn prepare_cache_entry(
		script: &[u8],
		signers: &[Signer],
	) -> Option<([u8; 32], Vec<PricedWitness>)> {
		use sha2::{Digest, Sha256};
		let mut hasher = Sha256::new();
		let mut witnesses = Vec::with_capacity(signers.len());
		let mut append = |bytes: &[u8]| {
			hasher.update(bytes.len().to_le_bytes());
			hasher.update(bytes);
		};
		append(script);
		for signer in signers {
			let rpc_signer = signer.try_to_transaction_signer().ok()?;
			append(&rpc_signer.try_to_array().ok()?);
			append(signer.get_signer_hash().as_bytes());
			let priced = fee_estimate_witness(signer).ok()?;
			append(&[u8::from(priced.is_actual())]);
			let (PricedWitness::Actual(witness) | PricedWitness::StandardSize(witness)) = &priced;
			append(witness.invocation_script());
			append(witness.verification_script());
			witnesses.push(priced);
		}
		Some((hasher.finalize().into(), witnesses))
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

	/// Set the lifetime of a simulation result. A zero duration disables caching.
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
