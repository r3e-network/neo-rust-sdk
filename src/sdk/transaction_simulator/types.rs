use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::neo_types::{Notification, ScriptHash, StackItem};

/// Transaction simulation result
///
/// The outcome of running a script through the node, with the fees the real
/// transaction would pay and the state it would change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationResult {
	/// Whether the script reached `HALT` without an exception
	pub success: bool,
	/// VM state after execution
	pub vm_state: neo3_vm::VmState,
	/// The exception the node reported for a faulted execution
	pub exception: Option<String>,
	/// Gas the script consumed, in GAS base units (`1e-8` GAS)
	pub gas_consumed: u64,
	/// System fee the transaction must carry: exactly the gas consumed
	pub system_fee: u64,
	/// Network fee in GAS base units, available only for a successful invocation
	pub network_fee: Option<u64>,
	/// `system_fee + network_fee`; `None` when the script faulted
	pub total_fee: Option<u64>,
	/// State changes the execution would cause
	pub state_changes: StateChanges,
	/// Notifications the execution raised
	#[serde(deserialize_with = "deserialize_notifications")]
	pub notifications: Vec<Notification>,
	/// Values the script left on the evaluation stack
	#[serde(deserialize_with = "deserialize_return_values")]
	pub return_values: Vec<StackItem>,
	/// Warnings about the transaction
	pub warnings: Vec<SimulationWarning>,
	/// Optimization suggestions
	pub suggestions: Vec<OptimizationSuggestion>,
}

// Reports use the same wire types as the invocation that produced them.
// Avoid converting event integers through the upstream JSON number type.
fn deserialize_notifications<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Vec<Notification>, D::Error> {
	let events = Vec::<crate::neo_types::WireNotification>::deserialize(deserializer)?;
	Ok(events.into_iter().map(Into::into).collect())
}

fn deserialize_return_values<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Vec<StackItem>, D::Error> {
	let items = Vec::<crate::neo_types::WireStackItem>::deserialize(deserializer)?;
	Ok(items.into_iter().map(|item| item.0).collect())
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
