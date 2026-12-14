//! # Test Node Emulator for Neo N3
//!
//! An in-process mock RPC server serving deterministic responses for testing and simulation.
//! Provides complete control over blockchain state, response delays, and fault injection.
//!
//! ## Overview
//!
//! This module implements a lightweight test node that emulates Neo N3 RPC behavior with:
//!
//! - **Deterministic responses**: Predictable behavior for reproducible tests
//! - **State snapshotting**: Save/load node state for test scenarios
//! - **Fault injection**: Inject FAULT states, RPC errors, and network issues
//! - **In-memory ledger**: Complete control over block height, transactions, and accounts
//! - **Contract state management**: Simulate smart contract storage and execution
//!
//! ## Examples
//!
//! ### Basic usage with default configuration
//!
//! ```rust,no_run
//! use neo3::neo_protocol::TestNode;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Create a test node starting at block 1000
//!     let mut node = TestNode::builder()
//!         .with_initial_height(1000)
//!         .build_with_node();
//!     
//!     // Get current block count (returns deterministic value)
//!     let height = node.get_block_count().await?;
//!     println!("Starting block height: {}", height);
//!     
//!     Ok(())
//! }
//! ```
//!
//! ### Fault injection testing
//!
//! ```rust,no_run
//! use neo3::neo_protocol::{TestNode, TestNodeError};
//! use primitive_types::H256;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut node = TestNode::builder().build_with_node();
//!     
//!     // Configure to return FAULT state for specific transaction
//!     let tx_hash = H256::from_low_u64_le(12345);
//!     node.inject_fault(tx_hash, TestNodeError::InsufficientFunds).await;
//!     
//!     // Subsequent calls will fail with injected error
//!     match node.get_transaction(tx_hash).await {
//!         Err(e) => println!("Got expected error: {}", e),
//!         _ => panic!("Expected error but got success"),
//!     }
//!     
//!     Ok(())
//! }
//! ```
//!
//! ### State snapshot and restoration
//!
//! ```rust,no_run
//! use neo3::neo_protocol::TestNode;
//! use primitive_types::{H160, U256};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut node = TestNode::builder()
//!         .with_initial_height(0)
//!         .build_with_node();
//!     
//!     // Setup initial state
//!     let account = H160::from_low_u64_le(100);
//!     node.set_token_balance(&account, U256::from(1000)).await;
//!     
//!     // Advance chain
//!     node.mine_block().await?;
//!     node.mine_block().await?;
//!     
//!     // Take a snapshot before important operation
//!     let snapshot = node.take_snapshot().await?;
//!     
//!     // Perform operations
//!     node.set_token_balance(&account, U256::from(500)).await;
//!     node.mine_block().await?;
//!     
//!     // Restore previous state
//!     node.restore_snapshot(&snapshot).await?;
//!     
//!     assert_eq!(node.get_token_balance(&account).await, Some(U256::from(1000)));
//!     
//!     Ok(())
//! }
//! ```
//!
//! ## API Stability
//!
//! The TestNode API is organized into stable and experimental surfaces. Stable
//! items follow semantic versioning guarantees; experimental items may change in
//! minor releases.
//!
//! ### Stable API (production-ready, semver-guaranteed)
//!
//! - **Types**: [`TestNode`], [`TestNodeBuilder`], [`TestNodeConfig`], [`TestNodeError`],
//!   [`NodeSnapshot`], [`TestBlock`], [`TestTransaction`]
//! - **Construction**: [`TestNode::new`], [`TestNode::builder`], [`TestNode::from_config`]
//! - **Chain queries**: [`TestNode::get_block_count`], [`TestNode::get_best_block_hash`],
//!   [`TestNode::get_block_by_index`], [`TestNode::get_block_by_hash`],
//!   [`TestNode::get_transaction`]
//! - **Chain control**: [`TestNode::mine_block`], [`TestNode::add_transaction`],
//!   [`TestNode::reset_chain`], [`TestNode::wait_for_block`]
//! - **State**: [`TestNode::take_snapshot`], [`TestNode::restore_snapshot`],
//!   [`TestNode::set_token_balance`], [`TestNode::get_token_balance`]
//! - **Fault injection**: [`TestNode::inject_fault`], [`TestNode::clear_faults`],
//!   [`TestNode::check_fault`]
//! - **Latency**: [`TestNode::set_response_delay`], [`TestNode::response_delay`]
//!
//! ### Experimental API (may change without major version bump)
//!
//! - **Types**: [`ChainSettings`], [`TestWitness`], [`TestTxAttribute`]
//! - **RPC trait**: [`MockRPCProvider`] and its `invoke_contract` / `send_raw_transaction`
//!   methods (simulated results only, subject to refinement)
//! - **Validator control**: [`TestNode::set_next_primary`]
//!
//! Experimental items are functional but their signatures or semantics may be
//! refined as the emulator matures toward the v3.3.0 developer-experience goals.

use primitive_types::{H160, H256, U256};
use std::collections::HashMap;
use std::sync::Arc;
use time::OffsetDateTime;
use tokio::sync::{Notify, RwLock};

mod provider;
#[cfg(test)]
mod tests;
mod types;

pub use provider::MockRPCProvider;
pub use types::{
	ChainSettings, NodeSnapshot, TestBlock, TestNodeBuilder, TestNodeConfig, TestNodeError,
	TestTransaction, TestTxAttribute, TestWitness,
};
use types::{ContractState, LedgerState};

// =============================================================================
// Core TestNode Implementation
// =============================================================================

/// Main test node structure
pub struct TestNode {
	/// Configuration
	config: TestNodeConfig,
	/// Ledger state
	ledger: Arc<RwLock<LedgerState>>,
	/// Contract states
	contracts: Arc<RwLock<HashMap<H160, ContractState>>>,
	/// Fault injections
	faults: Arc<RwLock<HashMap<H256, TestNodeError>>>,
	/// Response delay (for simulating latency)
	response_delay_ms: u64,
	/// Wake all block waiters on mining or snapshot restoration.
	blocks_changed: Notify,
	/// Timestamp base for deterministic time
	timestamp_base: u64,
}

impl TestNode {
	/// Creates a new TestNode with default configuration
	pub fn new() -> Self {
		Self::builder().build_with_node()
	}

	/// Creates a TestNodeBuilder for custom configuration
	pub fn builder() -> TestNodeBuilder {
		TestNodeBuilder::new()
	}

	/// Builds a TestNode from a custom configuration
	pub fn from_config(config: TestNodeConfig) -> Self {
		Self::builder_with_config(config)
	}

	/// Creates a new TestNode with given configuration
	pub fn builder_with_config(config: TestNodeConfig) -> Self {
		let ledger = LedgerState {
			block_height: config.initial_height,
			blocks: HashMap::new(),
			blocks_by_hash: HashMap::new(),
			transactions: HashMap::new(),
			state_root: H256::zero(),
			next_primary: 0,
		};

		Self {
			config,
			ledger: Arc::new(RwLock::new(ledger)),
			contracts: Arc::new(RwLock::new(HashMap::new())),
			faults: Arc::new(RwLock::new(HashMap::new())),
			response_delay_ms: 0,
			blocks_changed: Notify::new(),
			timestamp_base: ((OffsetDateTime::now_utc() - OffsetDateTime::UNIX_EPOCH)
				.whole_milliseconds() as u64)
				/ 1000
				* 1000,
		}
	}

	/// Builds a TestNode directly
	pub fn build_with_node(self) -> TestNode {
		self
	}

	async fn maybe_delay(&self) {
		if self.response_delay_ms > 0 {
			tokio::time::sleep(std::time::Duration::from_millis(self.response_delay_ms)).await;
		}
	}

	fn default_token_contract() -> H160 {
		H160::from_low_u64_le(1)
	}

	/// Gets the initial block height from config
	pub fn initial_height(&self) -> u32 {
		self.config.initial_height
	}

	/// Returns the next block index, including the configured initial offset.
	pub async fn get_block_count(&self) -> Result<u32, TestNodeError> {
		self.maybe_delay().await;
		Ok(self.ledger.read().await.block_height)
	}

	/// Gets the best block hash
	///
	/// Returns the hash of the most recently mined block (the highest block
	/// index present in the ledger).
	///
	/// # Returns
	/// * `Ok(H256)` - Hash of the latest block
	/// * `Err(TestNodeError::UnknownBlock)` - If no blocks have been mined yet
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = TestNode::builder().with_initial_height(0).build_with_node();
	///     node.mine_block().await?;
	///     let hash = node.get_best_block_hash().await?;
	///     println!("Best block: {}", hash);
	///     Ok(())
	/// }
	/// ```
	pub async fn get_best_block_hash(&self) -> Result<H256, TestNodeError> {
		self.maybe_delay().await;
		let ledger = self.ledger.read().await;
		let index = ledger.block_height.checked_sub(1).ok_or(TestNodeError::UnknownBlock)?;
		ledger.blocks.get(&index).map(|b| b.hash).ok_or(TestNodeError::UnknownBlock)
	}

	/// Gets block by height
	pub async fn get_block_by_index(&self, index: u32) -> Result<Option<TestBlock>, TestNodeError> {
		self.maybe_delay().await;
		Ok(self.ledger.read().await.blocks.get(&index).cloned())
	}

	/// Gets block by hash
	pub async fn get_block_by_hash(&self, hash: H256) -> Result<Option<TestBlock>, TestNodeError> {
		self.maybe_delay().await;
		let ledger = self.ledger.read().await;
		let index = *ledger.blocks_by_hash.get(&hash).ok_or(TestNodeError::UnknownBlock)?;
		Ok(ledger.blocks.get(&index).cloned())
	}

	/// Gets transaction by hash
	pub async fn get_transaction(
		&self,
		hash: H256,
	) -> Result<Option<TestTransaction>, TestNodeError> {
		if let Some(error) = self.faults.read().await.get(&hash) {
			return Err(error.clone());
		}

		self.maybe_delay().await;

		let ledger = self.ledger.read().await;
		let block_hash =
			*ledger.transactions.get(&hash).ok_or(TestNodeError::UnknownTransaction)?;
		let index = ledger
			.blocks_by_hash
			.get(&block_hash)
			.ok_or(TestNodeError::UnknownTransaction)?;
		let block = ledger.blocks.get(index).ok_or(TestNodeError::UnknownTransaction)?;
		Ok(block.transactions.iter().find(|tx| tx.hash == hash).cloned())
	}

	/// Mines a new block
	///
	/// Creates and appends a new block to the ledger at the current height.
	/// Transactions can be added to blocks before mining the next one.
	///
	/// # Returns
	/// The newly mined `TestBlock` with all properties populated
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let mut node = TestNode::builder()
	///         .with_initial_height(0)
	///         .build_with_node();
	///     
	///     let block = node.mine_block().await?;
	///     println!("Mined block {} at height {}", block.hash, block.index);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn mine_block(&self) -> Result<TestBlock, TestNodeError> {
		// Reserve the index and update both lookup tables in the same critical section.
		let mut ledger = self.ledger.write().await;
		let index = ledger.block_height;
		let next_index = index
			.checked_add(1)
			.ok_or_else(|| TestNodeError::InvalidParams("Block count would exceed u32".into()))?;
		let validators = usize::from(self.config.validator_count);
		if ledger.next_primary >= validators {
			return Err(TestNodeError::InvalidParams(
				"Primary validator index is out of range".into(),
			));
		}
		let prev_hash = index
			.checked_sub(1)
			.and_then(|previous| ledger.blocks.get(&previous))
			.map(|block| block.hash)
			.unwrap_or_default();
		let timestamp = u64::from(index)
			.checked_mul(self.config.block_time_ms)
			.and_then(|offset| self.timestamp_base.checked_add(offset))
			.ok_or_else(|| {
				TestNodeError::InvalidParams("Block timestamp would exceed u64".into())
			})?;
		let block = TestBlock {
			index,
			hash: H256::from_low_u64_le(u64::from(index)),
			prev_hash,
			merkle_root: H256::zero(),
			timestamp,
			primary: ledger.next_primary,
			witnesses: None,
			transactions: Vec::new(),
		};
		ledger.blocks.insert(index, block.clone());
		ledger.blocks_by_hash.insert(block.hash, index);
		ledger.next_primary = (block.primary + 1) % validators;
		ledger.block_height = next_index;
		drop(ledger);
		self.blocks_changed.notify_waiters();

		Ok(block)
	}

	/// Adds a transaction to the most recent block
	///
	/// Appends a transaction to the latest mined block without triggering
	/// a block mine. Useful for batch transaction operations.
	///
	/// # Arguments
	/// * `tx` - The transaction to add
	///
	/// # Returns
	/// * `Ok(())` if successful
	/// * `Err(TestNodeError::UnknownBlock)` if no blocks exist yet
	/// * A validation error if the transaction hash already exists
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::{TestNode, TestTransaction};
	/// use primitive_types::{H160, H256};
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = TestNode::builder()
	///         .with_initial_height(0)
	///         .build_with_node();
	///     
	///     // Mine initial block first
	///     node.mine_block().await?;
	///     
	///     // Create and add transaction
	///     let tx = TestTransaction {
	///         hash: H256::from_low_u64_le(1),
	///         sys_fee: 10000,
	///         net_fee: 1000,
	///         sender: H160::from_low_u64_le(100),
	///         valid_until: 100,
	///         attributes: vec![],
	///         witnesses: vec![],
	///     };
	///     
	///     node.add_transaction(tx).await?;
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn add_transaction(&self, tx: TestTransaction) -> Result<(), TestNodeError> {
		let mut ledger = self.ledger.write().await;
		if ledger.transactions.contains_key(&tx.hash) {
			return Err(TestNodeError::ValidationFailed("Duplicate transaction hash".into()));
		}
		let index = ledger.block_height.checked_sub(1).ok_or(TestNodeError::UnknownBlock)?;
		let block = ledger.blocks.get_mut(&index).ok_or(TestNodeError::UnknownBlock)?;
		let block_hash = block.hash;
		let tx_hash = tx.hash;
		block.transactions.push(tx);
		ledger.transactions.insert(tx_hash, block_hash);
		Ok(())
	}

	/// Takes a snapshot of the current state
	///
	/// Creates a complete snapshot of the node state including blocks, transactions,
	/// balances, contracts, and fault injections.
	///
	/// # Returns
	/// A `NodeSnapshot` that can be used to restore the exact state later
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let mut node = TestNode::builder().build_with_node();
	///     
	///     // Setup some state
	///     node.mine_block().await?;
	///     
	///     // Take snapshot
	///     let snapshot = node.take_snapshot().await?;
	///     
	///     // Modify state
	///     node.mine_block().await?;
	///     
	///     // Restore
	///     node.restore_snapshot(&snapshot).await?;
	///     assert_eq!(node.get_block_count().await?, 1);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn take_snapshot(&self) -> Result<NodeSnapshot, TestNodeError> {
		let ledger = self.ledger.read().await;
		let contracts = self.contracts.read().await;
		let faults = self.faults.read().await;

		// Collect all account balances
		let mut account_balances = HashMap::new();
		for contract in contracts.values() {
			for (account, balance) in &contract.token_balances {
				account_balances
					.entry(*account)
					.or_insert_with(HashMap::new)
					.insert(contract.hash, *balance);
			}
		}

		let snapshot = NodeSnapshot {
			timestamp: OffsetDateTime::now_utc(),
			block_height: ledger.block_height,
			state_root_hash: ledger.state_root,
			account_balances,
			pending_transactions: ledger.transactions.keys().cloned().collect(),
			faults: faults.clone(),
			next_primary: ledger.next_primary,
			blocks: ledger.blocks.clone(),
			transaction_to_block: ledger.transactions.clone(),
		};

		Ok(snapshot)
	}

	/// Restores state from a snapshot
	///
	/// Completely restores the node to the state captured in the snapshot,
	/// including blocks, transactions, balances, and fault injections.
	///
	/// Invalid block links, indices or transaction mappings produce
	/// [TestNodeError::SnapshotCorrupted] and leave the node unchanged.
	///
	/// # Arguments
	/// * `snapshot` - The snapshot to restore from
	///
	/// # Returns
	/// * `Ok(())`
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let mut node = TestNode::builder().build_with_node();
	///     
	///     let snapshot = node.take_snapshot().await?;
	///     
	///     // Perform operations
	///     node.mine_block().await?;
	///     
	///     // Restore to previous state
	///     node.restore_snapshot(&snapshot).await?;
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn restore_snapshot(&self, snapshot: &NodeSnapshot) -> Result<(), TestNodeError> {
		let restored_ledger = LedgerState::from_snapshot(snapshot)?;
		let mut restored_contracts = HashMap::new();
		for (account, balances) in &snapshot.account_balances {
			for (contract_hash, balance) in balances {
				restored_contracts
					.entry(*contract_hash)
					.or_insert_with(|| ContractState::new(*contract_hash))
					.token_balances
					.insert(*account, *balance);
			}
		}

		let restored_faults = snapshot.faults.clone();
		let mut ledger = self.ledger.write().await;
		let mut contracts = self.contracts.write().await;
		let mut faults = self.faults.write().await;
		*ledger = restored_ledger;
		*contracts = restored_contracts;
		*faults = restored_faults;
		self.blocks_changed.notify_waiters();
		Ok(())
	}

	/// Sets token balance for an account
	///
	/// Configures a NEP-17 compatible token balance for the given account.
	/// Uses a simulated contract at hash `0x0000000000000000000000000000000000000001`.
	///
	/// # Arguments
	/// * `account` - The account address to set balance for
	/// * `amount` - The token amount (NEP-17 U256 format)
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	/// use primitive_types::{H160, U256};
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = TestNode::new();
	///     let account = H160::from_low_u64_le(123);
	///     
	///     node.set_token_balance(&account, U256::from(1000)).await;
	///     
	///     let balance = node.get_token_balance(&account).await;
	///     assert_eq!(balance, Some(U256::from(1000)));
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn set_token_balance(&self, account: &H160, amount: U256) {
		let contract_hash = Self::default_token_contract();

		let mut contracts = self.contracts.write().await;
		let contract = contracts
			.entry(contract_hash)
			.or_insert_with(|| ContractState::new(contract_hash));

		contract.token_balances.insert(*account, amount);
	}

	/// Gets token balance for an account
	///
	/// Retrieves the NEP-17 token balance for the specified account.
	/// Returns `None` if the account has no balance set.
	///
	/// # Arguments
	/// * `account` - The account address to query
	///
	/// # Returns
	/// `Option<U256>` - The token balance or `None` if not set
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	/// use primitive_types::{H160, U256};
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = TestNode::new();
	///     let account = H160::from_low_u64_le(456);
	///     
	///     // Query non-existent balance
	///     assert_eq!(node.get_token_balance(&account).await, None);
	///     
	///     // After setting balance
	///     node.set_token_balance(&account, U256::from(5000)).await;
	///     assert_eq!(node.get_token_balance(&account).await, Some(U256::from(5000)));
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn get_token_balance(&self, account: &H160) -> Option<U256> {
		let contracts = self.contracts.read().await;
		let contract_hash = H160::from_low_u64_le(1);
		contracts
			.get(&contract_hash)
			.and_then(|c| c.token_balances.get(account).copied())
	}

	/// Injects a fault for a specific transaction
	///
	/// Configures the test node to return a specific error when queried for
	/// the given transaction hash. Useful for testing error handling and
	/// fault tolerance in smart contracts.
	///
	/// # Arguments
	/// * `tx_hash` - The transaction hash to inject a fault for
	/// * `error` - The error to return when this transaction is queried
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::{TestNode, TestNodeError};
	/// use primitive_types::H256;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = TestNode::new();
	///     let tx_hash = H256::from_low_u64_le(42);
	///     
	///     // Inject insufficient funds error
	///     node.inject_fault(tx_hash, TestNodeError::InsufficientFunds).await;
	///     
	///     // Later queries will fail
	///     let result = node.get_transaction(tx_hash).await;
	///     assert!(matches!(result, Err(TestNodeError::InsufficientFunds)));
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn inject_fault(&self, tx_hash: H256, error: TestNodeError) {
		self.faults.write().await.insert(tx_hash, error);
	}

	/// Clears all fault injections
	///
	/// Removes all previously injected faults, restoring normal behavior
	/// for all transactions.
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::{TestNode, TestNodeError};
	/// use primitive_types::H256;
	///
	/// # #[tokio::main]
	/// # async fn main() {
	/// let node = TestNode::new();
	///
	/// // Inject a fault
	/// node.inject_fault(H256::from_low_u64_le(1), TestNodeError::Timeout).await;
	///
	/// // Clear all faults
	/// node.clear_faults().await;
	/// assert_eq!(node.check_fault(&H256::from_low_u64_le(1)).await, None);
	/// # }
	/// ```
	pub async fn clear_faults(&self) {
		self.faults.write().await.clear();
	}

	/// Checks if a transaction should fail due to injected fault
	///
	/// Returns the configured error for the transaction if a fault exists,
	/// otherwise returns `None`.
	///
	/// # Arguments
	/// * `tx_hash` - The transaction hash to check
	///
	/// # Returns
	/// `Option<TestNodeError>` - The fault error if present
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::{TestNode, TestNodeError};
	/// use primitive_types::H256;
	///
	/// # #[tokio::main]
	/// # async fn main() {
	/// let node = TestNode::new();
	/// let tx_hash = H256::from_low_u64_le(999);
	///
	/// // No fault initially
	/// assert_eq!(node.check_fault(&tx_hash).await, None);
	///
	/// // After injection
	/// node.inject_fault(tx_hash, TestNodeError::Timeout).await;
	/// assert!(matches!(node.check_fault(&tx_hash).await, Some(TestNodeError::Timeout)));
	/// # }
	/// ```
	pub async fn check_fault(&self, tx_hash: &H256) -> Option<TestNodeError> {
		self.faults.read().await.get(tx_hash).cloned()
	}

	/// Sets response delay (simulates network latency)
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// let mut node = TestNode::builder().build_with_node();
	/// node.set_response_delay(100); // Add 100ms delay to all RPC calls
	/// ```
	pub fn set_response_delay(&mut self, ms: u64) {
		self.response_delay_ms = ms;
	}

	/// Gets response delay setting
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// let node = TestNode::new();
	/// assert_eq!(node.response_delay(), 0);
	/// ```
	pub fn response_delay(&self) -> u64 {
		self.response_delay_ms
	}

	/// Waits for a specific block height to be mined
	///
	/// Waits for mining or snapshot restoration. Simulated latency counts toward the timeout.
	///
	/// # Arguments
	/// * `height` - The target block height to wait for
	/// * `timeout_ms` - Maximum time to wait in milliseconds
	///
	/// # Returns
	/// * `Ok(TestBlock)` - The block when it's mined
	/// * `Err(TestNodeError::Timeout)` - If timeout expires before block is mined
	///
	/// # Example
	/// ```rust,no_run
	/// use std::sync::Arc;
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let node = Arc::new(TestNode::builder()
	///         .with_initial_height(100)
	///         .build_with_node());
	///
	///     // Start mining blocks in background (TestNode methods take &self,
	///     // so the mining task and the waiter can share one node via Arc).
	///     let miner = node.clone();
	///     let _handle = tokio::spawn(async move {
	///         for _ in 0..10 {
	///             miner.mine_block().await.unwrap();
	///             tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	///         }
	///     });
	///
	///     // Wait for block 105
	///     let block = node.wait_for_block(105, 1000).await?;
	///     println!("Reached block {}", block.index);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn wait_for_block(
		&self,
		height: u32,
		timeout_ms: u64,
	) -> Result<TestBlock, TestNodeError> {
		let wait = async {
			loop {
				// Register before looking up the block so a concurrent miner cannot
				// complete between our lookup and subscription.
				let changed = self.blocks_changed.notified();
				self.maybe_delay().await;
				{
					let ledger = self.ledger.read().await;
					if let Some(block) = ledger.blocks.get(&height) {
						return Ok(block.clone());
					}
					if height < ledger.block_height {
						return Err(TestNodeError::UnknownBlock);
					}
				}
				changed.await;
			}
		};
		tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), wait)
			.await
			.map_err(|_| TestNodeError::Timeout)?
	}

	/// Resets the chain to initial state
	///
	/// Clears all blocks, transactions, and contract states, returning to the
	/// configured initial height. Useful for starting fresh test scenarios.
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let mut node = TestNode::builder()
	///         .with_initial_height(1000)
	///         .build_with_node();
	///     
	///     // Mine some blocks
	///     node.mine_block().await?;
	///     node.mine_block().await?;
	///     assert_eq!(node.get_block_count().await?, 1002);
	///     
	///     // Reset to initial state
	///     node.reset_chain().await?;
	///     assert_eq!(node.get_block_count().await?, 1000);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn reset_chain(&self) -> Result<(), TestNodeError> {
		// Acquire all guards before mutating any state, including when cancelled.
		let mut ledger = self.ledger.write().await;
		let mut contracts = self.contracts.write().await;
		let mut faults = self.faults.write().await;
		*ledger = LedgerState { block_height: self.config.initial_height, ..Default::default() };
		contracts.clear();
		faults.clear();
		self.blocks_changed.notify_waiters();

		Ok(())
	}

	/// Configures the next primary validator
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// # #[tokio::main]
	/// # async fn main() {
	/// let node = TestNode::new();
	/// node.set_next_primary(2).await;
	/// # }
	/// ```
	pub async fn set_next_primary(&self, index: usize) {
		let mut ledger = self.ledger.write().await;
		ledger.next_primary = index;
	}

	/// Returns whether strict validation is enabled
	///
	/// When enabled, additional validation checks are performed on transactions
	/// and blocks. This simulates a more production-like environment.
	///
	/// # Returns
	/// `true` if strict validation mode is active, `false` otherwise
	///
	/// # Example
	/// ```rust,no_run
	/// use neo3::neo_protocol::TestNode;
	///
	/// let node = TestNode::builder()
	///     .with_strict_validation(true)
	///     .build_with_node();
	///
	/// assert!(node.is_strict_validation());
	/// ```
	pub fn is_strict_validation(&self) -> bool {
		self.config.strict_validation
	}
}

impl Default for TestNode {
	fn default() -> Self {
		Self::new()
	}
}
