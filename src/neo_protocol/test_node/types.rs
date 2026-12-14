use std::collections::HashMap;

use primitive_types::{H160, H256, U256};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;

use super::TestNode;

/// Configuration for TestNode initialization
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestNodeConfig {
	/// Initial block height (default: 0)
	pub initial_height: u32,
	/// Network name identifier (default: "unittest")
	pub network_name: String,
	/// Number of validators (default: 4)
	pub validator_count: u8,
	/// Block time in milliseconds (default: 15000 for Neo N3)
	pub block_time_ms: u64,
	/// Whether to enforce strict validation (default: false)
	pub strict_validation: bool,
	/// Custom chain settings
	pub chain_settings: ChainSettings,
}

impl Default for TestNodeConfig {
	fn default() -> Self {
		Self {
			initial_height: 0,
			network_name: "unittest".to_string(),
			validator_count: 4,
			block_time_ms: 15_000,
			strict_validation: false,
			chain_settings: ChainSettings::default(),
		}
	}
}

impl TestNodeConfig {
	/// Returns the magic number for this network configuration
	pub fn magic_number(&self) -> u32 {
		// Deterministic based on network name
		self.network_name
			.bytes()
			.fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32))
	}
}

/// Chain-specific settings for customization
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChainSettings {
	/// Max traceable blocks (rollback limit)
	pub max_traceable_blocks: u32,
	/// Token reward per block
	pub block_reward: u64,
	/// Storage price per byte
	pub storage_price: u64,
	/// Committee size
	pub committee_size: u8,
	/// Number of members needed to make a change
	pub members_needed_to_make_a_change: u8,
}

impl Default for ChainSettings {
	fn default() -> Self {
		Self {
			max_traceable_blocks: 21_024, // Neo's default
			block_reward: 0,              // Neo N3 has no block reward
			storage_price: 10_000,        // Neo N3: 0.00001 NET per byte
			committee_size: 7,
			members_needed_to_make_a_change: 5,
		}
	}
}

/// Builder pattern for TestNode configuration
pub struct TestNodeBuilder {
	config: TestNodeConfig,
}

impl TestNodeBuilder {
	/// Creates a new builder with default configuration
	pub fn new() -> Self {
		Self { config: TestNodeConfig::default() }
	}

	/// Sets initial block height
	pub fn with_initial_height(mut self, height: u32) -> Self {
		self.config.initial_height = height;
		self
	}

	/// Sets network name
	pub fn with_network_name(mut self, name: &str) -> Self {
		self.config.network_name = name.to_string();
		self
	}

	/// Sets validator count
	pub fn with_validator_count(mut self, count: u8) -> Self {
		self.config.validator_count = count;
		self
	}

	/// Sets block time in milliseconds
	pub fn with_block_time(mut self, ms: u64) -> Self {
		self.config.block_time_ms = ms;
		self
	}

	/// Enables strict validation mode
	pub fn with_strict_validation(mut self, enabled: bool) -> Self {
		self.config.strict_validation = enabled;
		self
	}

	/// Builds the final configuration
	pub fn build(self) -> TestNodeConfig {
		self.config
	}

	/// Builds a TestNode directly from the builder
	pub fn build_with_node(self) -> TestNode {
		TestNode::builder_with_config(self.config)
	}
}

impl Default for TestNodeBuilder {
	fn default() -> Self {
		Self::new()
	}
}

// =============================================================================
// Error Types
// =============================================================================

/// Error types for TestNode operations
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum TestNodeError {
	/// Generic internal error
	#[error("Internal error: {0}")]
	Internal(String),
	/// Invalid parameters
	#[error("Invalid params: {0}")]
	InvalidParams(String),
	/// Transaction not found
	#[error("Unknown transaction")]
	UnknownTransaction,
	/// Block not found
	#[error("Unknown block")]
	UnknownBlock,
	/// Insufficient funds
	#[error("Insufficient funds")]
	InsufficientFunds,
	/// Validation failed
	#[error("Validation failed: {0}")]
	ValidationFailed(String),
	/// Contract execution failed
	#[error("Contract execution failed: {0}")]
	ContractExecutionFailed(String),
	/// State snapshot corrupted
	#[error("Snapshot corrupted")]
	SnapshotCorrupted,
	/// Method not found
	#[error("Method not found: {0}")]
	MethodNotFound(String),
	/// Invalid RPC request
	#[error("Invalid request")]
	InvalidRequest,
	/// Parse error
	#[error("Parse error: {0}")]
	ParseError(String),
	/// Server error
	#[error("Server error: {0}")]
	ServerError(String),
	/// Timeout
	#[error("Request timeout")]
	Timeout,
	/// Connection closed
	#[error("Connection closed")]
	ConnectionClosed,
}

impl From<String> for TestNodeError {
	fn from(s: String) -> Self {
		TestNodeError::Internal(s)
	}
}

impl From<&str> for TestNodeError {
	fn from(s: &str) -> Self {
		TestNodeError::Internal(s.to_string())
	}
}

// =============================================================================
// State Management
// =============================================================================

/// Snapshot of the entire node state
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeSnapshot {
	/// Snapshot timestamp
	pub timestamp: OffsetDateTime,
	/// Block height at snapshot time
	pub block_height: u32,
	/// Ledger state hash
	pub state_root_hash: H256,
	/// NEP-17 balances per account, each map keyed by the token's contract hash
	pub account_balances: HashMap<H160, HashMap<H160, U256>>,
	/// Pending transactions
	pub pending_transactions: Vec<H256>,
	/// Fault injection rules
	pub faults: HashMap<H256, TestNodeError>,
	/// Next primary validator index
	pub next_primary: usize,
	/// All blocks at snapshot time
	pub blocks: HashMap<u32, TestBlock>,
	/// Transaction to block mapping
	pub transaction_to_block: HashMap<H256, H256>,
}

/// In-memory ledger storage
#[derive(Clone, Default)]
pub(super) struct LedgerState {
	/// Current block height
	pub(super) block_height: u32,
	/// All blocks indexed by height
	pub(super) blocks: HashMap<u32, TestBlock>,
	/// Blocks indexed by hash
	pub(super) blocks_by_hash: HashMap<H256, u32>,
	/// Transaction hashes to block hashes
	pub(super) transactions: HashMap<H256, H256>,
	/// Last known state root hash
	pub(super) state_root: H256,
	/// Next primary validator index
	pub(super) next_primary: usize,
}

impl LedgerState {
	// Validate the public, editable snapshot before replacing any live state.
	pub(super) fn from_snapshot(snapshot: &NodeSnapshot) -> Result<Self, TestNodeError> {
		let mut blocks_by_hash = HashMap::with_capacity(snapshot.blocks.len());
		let mut transactions = HashMap::with_capacity(snapshot.transaction_to_block.len());
		let mut height = snapshot.block_height;
		let mut expected_hash = None;
		for _ in 0..snapshot.blocks.len() {
			height = height.checked_sub(1).ok_or(TestNodeError::SnapshotCorrupted)?;
			let block = snapshot.blocks.get(&height).ok_or(TestNodeError::SnapshotCorrupted)?;
			if block.index != height
				|| expected_hash.is_some_and(|hash| hash != block.hash)
				|| blocks_by_hash.insert(block.hash, height).is_some()
			{
				return Err(TestNodeError::SnapshotCorrupted);
			}
			expected_hash = Some(block.prev_hash);
			for tx in &block.transactions {
				if transactions.insert(tx.hash, block.hash).is_some() {
					return Err(TestNodeError::SnapshotCorrupted);
				}
			}
		}
		if transactions != snapshot.transaction_to_block {
			return Err(TestNodeError::SnapshotCorrupted);
		}
		Ok(Self {
			block_height: snapshot.block_height,
			blocks: snapshot.blocks.clone(),
			blocks_by_hash,
			transactions,
			state_root: snapshot.state_root_hash,
			next_primary: snapshot.next_primary,
		})
	}
}

/// A single block in the test ledger
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestBlock {
	/// Block index (height)
	pub index: u32,
	/// Block hash
	pub hash: H256,
	/// Previous block hash
	pub prev_hash: H256,
	/// Merkle root of transactions
	pub merkle_root: H256,
	/// Block timestamp in milliseconds since the Unix epoch
	pub timestamp: u64,
	/// Primary validator index
	pub primary: usize,
	/// Witnesses
	pub witnesses: Option<Vec<TestWitness>>,
	/// Transactions in this block
	pub transactions: Vec<TestTransaction>,
}

/// Test transaction structure
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestTransaction {
	/// Transaction hash
	pub hash: H256,
	/// Fee amount
	pub sys_fee: i64,
	/// Gas used
	pub net_fee: u64,
	/// Sender script hash
	pub sender: H160,
	/// Valid until block
	pub valid_until: u32,
	/// Attributes
	pub attributes: Vec<TestTxAttribute>,
	/// Witnesses
	pub witnesses: Vec<TestWitness>,
}

/// Test transaction attribute
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestTxAttribute {
	/// Attribute type
	pub ty: u8,
	/// Data
	pub data: Vec<u8>,
}

/// Test witness structure
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestWitness {
	/// Invocation script
	pub invocation: Vec<u8>,
	/// Verification script
	pub verification: Vec<u8>,
}

// =============================================================================
// Contract State
// =============================================================================

/// The balances one token contract tracks: per account.
#[derive(Clone, Default)]
pub(super) struct ContractState {
	/// Contract hash
	pub(super) hash: H160,
	/// NEP-17 token balances
	pub(super) token_balances: HashMap<H160, U256>,
}

impl ContractState {
	pub(super) fn new(hash: H160) -> Self {
		Self { hash, token_balances: HashMap::new() }
	}
}
