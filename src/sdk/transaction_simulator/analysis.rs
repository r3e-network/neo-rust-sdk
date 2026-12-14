use std::{
	collections::HashMap,
	time::{Duration, Instant},
};

use base64::Engine as _;
use num_bigint::BigInt;
use num_traits::Signed;
use once_cell::sync::Lazy;

use super::types::*;
use crate::constants::native_contracts::CONTRACT_MANAGEMENT;
use crate::neo_builder::script_hash_from_uint160;
use crate::neo_error::unified::{ErrorRecovery, NeoError};
use crate::neo_types::{
	Diagnostics, InvocationResult, Notification, ScriptHash, ScriptHashExtension, StackValueExt,
};
use crate::sdk::DecimalAmount;

const GAS_DECIMALS: u8 = 8;
pub(super) const HIGH_GAS_THRESHOLD: u64 = 10_000_000;
const BATCH_TRANSFER_THRESHOLD: usize = 3;
const STORAGE_OPERATION_THRESHOLD: usize = 10;

/// Script hash of the `ContractManagement` native contract, the emitter of the
/// `Deploy` and `Update` notifications. The constant is the chain's `0x…` form,
/// whose digit order is the byte order the SDK stores script hashes in.
pub(super) static CONTRACT_MANAGEMENT_HASH: Lazy<ScriptHash> = Lazy::new(|| {
	let bytes = hex::decode(CONTRACT_MANAGEMENT.trim_start_matches("0x"))
		.expect("CONTRACT_MANAGEMENT is valid hex");
	ScriptHash::from_slice(&bytes)
});
/// Address of the zero script hash, the source of mints and the sink of burns.
pub(super) static ZERO_ADDRESS: Lazy<String> = Lazy::new(|| ScriptHash::zero().to_address());

/// Assemble the state changes of an invocation from the node's diagnostics and
/// notifications. Warnings about information the node did not provide are
/// appended to `warnings`.
pub(super) fn state_changes_from(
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
pub(super) fn count_contract_calls(diagnostics: &Diagnostics) -> HashMap<ScriptHash, usize> {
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
pub(super) fn balance_deltas(
	transfers: &[TokenTransfer],
) -> HashMap<String, HashMap<ScriptHash, String>> {
	let mut balances: HashMap<String, HashMap<ScriptHash, BigInt>> = HashMap::new();
	for transfer in transfers {
		let Ok(amount) = transfer.amount.parse::<BigInt>() else {
			continue;
		};
		if !transfer.from.is_empty() && transfer.from != *ZERO_ADDRESS {
			*balances
				.entry(transfer.from.clone())
				.or_default()
				.entry(transfer.token)
				.or_default() -= &amount;
		}
		if !transfer.to.is_empty() && transfer.to != *ZERO_ADDRESS {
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
pub(super) fn contract_lifecycle(
	notifications: &[Notification],
) -> (Vec<ContractDeployment>, Vec<ContractUpdate>) {
	let mut deployments = Vec::new();
	let mut updates = Vec::new();
	for notification in notifications {
		if script_hash_from_uint160(&notification.contract) != *CONTRACT_MANAGEMENT_HASH {
			continue;
		}
		let Some(hash) = notification
			.state
			.as_array_ref()
			.and_then(|items| items.first())
			.and_then(StackValueExt::as_hash160)
		else {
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

fn format_gas_amount(negative: bool, abs_raw: String) -> String {
	DecimalAmount::try_from_raw(abs_raw, GAS_DECIMALS)
		.map(|amount| if negative { format!("-{amount}") } else { amount.to_string() })
		.unwrap_or_else(|_| String::new())
}

/// Format a GAS amount in base units as a decimal GAS string.
pub(super) fn gas_string(base_units: u64) -> String {
	let raw = base_units.to_string();
	DecimalAmount::try_from_raw(raw.clone(), GAS_DECIMALS)
		.map(|amount| amount.to_string())
		.unwrap_or(raw)
}

/// Format a token amount in base units as a decimal string.
pub(super) fn balance_string(base_units: &BigInt) -> String {
	format_gas_amount(base_units.is_negative(), base_units.abs().to_string())
}

/// A transaction-level failure of the simulation request itself.
pub(super) fn invalid_simulation(message: &str) -> NeoError {
	NeoError::Transaction {
		message: message.to_string(),
		tx_hash: None,
		source: None,
		recovery: ErrorRecovery::new(),
	}
}

/// Convert the node's `gasconsumed` text into GAS base units, in either form
/// nodes quote it (integer base units or decimal GAS text).
pub(super) fn parse_gas_consumed(gas_consumed: &str) -> Result<u64, NeoError> {
	let base_units = crate::neo_builder::parse_gas_consumed(gas_consumed)
		.map_err(|err| invalid_simulation(&err.to_string()))?;
	u64::try_from(base_units).map_err(|_| {
		invalid_simulation(&format!("The node reported a negative gas consumption: {base_units}"))
	})
}

/// An RPC failure while simulating.
pub(super) fn network_error(action: &str, err: crate::neo_clients::ProviderError) -> NeoError {
	NeoError::provider(&format!("Failed to {action}"), err)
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
	pub(super) fn check(&self, result: &SimulationResult) -> Option<OptimizationSuggestion> {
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
pub(super) struct CachedSimulation {
	pub(super) result: SimulationResult,
	pub(super) timestamp: Instant,
	pub(super) ttl: Duration,
}

impl CachedSimulation {
	pub(super) fn is_valid(&self) -> bool {
		self.timestamp.elapsed() < self.ttl
	}
}
