use super::*;

#[tokio::test]
async fn test_testnode_block_height() {
	// Given: A test node initialized at height 1000
	let node = TestNode::builder().with_initial_height(1000).build_with_node();

	// When: Getting the current block count
	let height = node.get_block_count().await.unwrap();

	// Then: Should return the configured initial height
	assert_eq!(height, 1000);

	// And: After mining a block
	node.mine_block().await.unwrap();
	let new_height = node.get_block_count().await.unwrap();

	// Then: Height should have incremented
	assert_eq!(new_height, 1001);
}

#[tokio::test]
async fn test_testnode_fault_injection() {
	// Given: A test node with default configuration
	let node = TestNode::new();

	// When: We inject a fault for a specific transaction
	let tx_hash = H256::from_low_u64_le(12345);
	node.inject_fault(tx_hash, TestNodeError::InsufficientFunds).await;

	// Then: Getting that transaction should return the injected error
	let result = node.get_transaction(tx_hash).await;
	assert!(matches!(result, Err(TestNodeError::InsufficientFunds)));

	// And: Clearing faults should remove the error
	node.clear_faults().await;
	let result = node.get_transaction(tx_hash).await;
	assert!(matches!(result, Err(TestNodeError::UnknownTransaction)));
}

#[tokio::test]
async fn test_testnode_state_snapshot() {
	// Given: A test node starting at block 0
	let node = TestNode::builder().with_initial_height(0).build_with_node();

	// Setup: Add some state
	let account = H160::from_low_u64_le(100);
	node.set_token_balance(&account, U256::from(1000)).await;
	node.mine_block().await.unwrap();

	// When: Taking a snapshot after setup
	let snapshot = node.take_snapshot().await.unwrap();

	// Verify: Snapshot captures correct height
	assert_eq!(snapshot.block_height, 1);

	// Continue: Mine more blocks and modify state
	node.set_token_balance(&account, U256::from(500)).await;
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();

	// When: Restoring the snapshot
	node.restore_snapshot(&snapshot).await.unwrap();
	let restored_height = node.get_block_count().await.unwrap();

	// Then: Should be restored to snapshot height
	assert_eq!(restored_height, 1);
}

#[tokio::test]
async fn test_testnode_block_creation() {
	// Given: A fresh test node
	let node = TestNode::builder().with_initial_height(0).build_with_node();

	// When: Mining multiple blocks
	let block1 = node.mine_block().await.unwrap();
	let block2 = node.mine_block().await.unwrap();
	let block3 = node.mine_block().await.unwrap();

	// Then: Each block should have correct properties
	assert_eq!(block1.index, 0);
	assert_eq!(block2.index, 1);
	assert_eq!(block3.index, 2);

	// And: Blocks should be linked correctly
	assert_eq!(block2.prev_hash, block1.hash);
	assert_eq!(block3.prev_hash, block2.hash);

	// And: Primary validators should rotate
	assert_ne!(block1.primary, block2.primary);
	assert_ne!(block2.primary, block3.primary);
}

#[tokio::test]
async fn test_testnode_transaction_handling() {
	// Given: A test node
	let node = TestNode::builder().with_initial_height(0).build_with_node();

	// Setup: Mine initial block (height 0)
	let block1 = node.mine_block().await.unwrap();
	println!("Mined block at height {}, hash={}", block1.index, block1.hash);

	// When: Creating and adding a transaction to current block
	let tx = TestTransaction {
		hash: H256::from_low_u64_le(999),
		sys_fee: 10000,
		net_fee: 1000,
		sender: H160::from_low_u64_le(100),
		valid_until: 100,
		attributes: Vec::new(),
		witnesses: Vec::new(),
	};

	match node.add_transaction(tx.clone()).await {
		Ok(_) => println!("Added transaction successfully"),
		Err(e) => println!("Failed to add transaction: {}", e),
	}

	// Then: Transaction should be retrievable
	let retrieved = node.get_transaction(tx.hash).await;
	assert!(retrieved.is_ok(), "Expected OK but got {:?}", retrieved.err());
	assert!(retrieved.unwrap().is_some(), "Expected transaction data");
}

#[tokio::test]
async fn test_testnode_token_balance() {
	// Given: A test node
	let node = TestNode::new();
	let account = H160::from_low_u64_le(500);

	// When: Setting initial balance
	node.set_token_balance(&account, U256::from(10000)).await;

	// Then: Balance should be readable
	let balance = node.get_token_balance(&account).await;
	assert_eq!(balance, Some(U256::from(10000)));

	// When: Updating balance
	node.set_token_balance(&account, U256::from(15000)).await;

	// Then: New balance should reflect changes
	let updated_balance = node.get_token_balance(&account).await;
	assert_eq!(updated_balance, Some(U256::from(15000)));
}

#[tokio::test]
async fn test_testnode_builder_pattern() {
	// When: Building a test node with custom configuration
	let node = TestNode::builder()
		.with_initial_height(5000)
		.with_network_name("customnet")
		.with_validator_count(7)
		.with_block_time(10000)
		.with_strict_validation(true)
		.build_with_node();

	// Then: All settings should be applied
	assert_eq!(node.get_block_count().await.unwrap(), 5000);
	assert_eq!(node.config.network_name, "customnet");
	assert_eq!(node.config.validator_count, 7);
	assert_eq!(node.config.block_time_ms, 10000);
	assert!(node.is_strict_validation());
}

#[tokio::test]
async fn test_testnode_response_delay() {
	// Given: A test node
	let mut node = TestNode::new();

	// When: Setting response delay
	node.set_response_delay(100);

	// Then: Delay should be applied
	assert_eq!(node.response_delay(), 100);

	// And: get_block_count should respect the delay
	let start = std::time::Instant::now();
	node.get_block_count().await.unwrap();
	let elapsed = start.elapsed();

	// The elapsed time should be approximately the delay
	assert!(elapsed.as_millis() >= 100);
}

#[tokio::test]
async fn test_testnode_chain_settings() {
	// Given: A test node with default configuration
	let node = TestNode::new();

	// Then: Chain settings should have Neo N3 defaults
	assert_eq!(node.config.chain_settings.max_traceable_blocks, 21_024);
	assert_eq!(node.config.chain_settings.block_reward, 0);
	assert_eq!(node.config.chain_settings.storage_price, 10_000);
}

#[tokio::test]
async fn test_testnode_multi_account_balances() {
	// Given: A test node
	let node = TestNode::new();

	// Setup: Multiple accounts with different balances
	let accounts = vec![
		(H160::from_low_u64_le(1), U256::from(1000)),
		(H160::from_low_u64_le(2), U256::from(2000)),
		(H160::from_low_u64_le(3), U256::from(3000)),
	];

	for (account, balance) in &accounts {
		node.set_token_balance(account, *balance).await;
	}

	// Then: Each account should have correct balance
	for (account, expected_balance) in &accounts {
		let balance = node.get_token_balance(account).await;
		assert_eq!(balance, Some(*expected_balance));
	}

	// When: Querying non-existent account
	let non_existent = H160::from_low_u64_le(999);
	let balance = node.get_token_balance(&non_existent).await;

	// Then: Should return None
	assert_eq!(balance, None);
}

// =========================================================================
// Integration Tests: Chain Reset & Reinitialization
// =========================================================================

#[tokio::test]
async fn test_integration_chain_reset() {
	// Given: A node with mined blocks and state
	let node = TestNode::builder().with_initial_height(1000).build_with_node();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();
	assert_eq!(node.get_block_count().await.unwrap(), 1003);

	// And: Some account state and faults
	let account = H160::from_low_u64_le(1);
	node.set_token_balance(&account, U256::from(5000)).await;
	node.inject_fault(H256::from_low_u64_le(7), TestNodeError::Timeout).await;

	// When: Resetting the chain
	node.reset_chain().await.unwrap();

	// Then: Height returns to initial
	assert_eq!(node.get_block_count().await.unwrap(), 1000);
	// And: State is cleared
	assert_eq!(node.get_token_balance(&account).await, None);
	// And: Faults are cleared
	assert_eq!(node.check_fault(&H256::from_low_u64_le(7)).await, None);
}

#[tokio::test]
async fn test_integration_chain_reinitialization() {
	// Given: A node reset after use
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	node.reset_chain().await.unwrap();

	// When: Re-mining after reset
	let block = node.mine_block().await.unwrap();

	// Then: Block indexing restarts correctly
	assert_eq!(block.index, 0);
	assert_eq!(block.prev_hash, H256::zero());
	assert_eq!(node.get_block_count().await.unwrap(), 1);
}

// =========================================================================
// Integration Tests: Transaction Broadcasting & Validation
// =========================================================================

#[tokio::test]
async fn test_integration_transaction_broadcast_and_retrieve() {
	// Given: A node with an initial block
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();

	// When: Broadcasting multiple transactions
	for i in 1..=5u64 {
		let tx = TestTransaction {
			hash: H256::from_low_u64_le(i),
			sys_fee: 10000 * i as i64,
			net_fee: 1000,
			sender: H160::from_low_u64_le(i),
			valid_until: 100,
			attributes: Vec::new(),
			witnesses: Vec::new(),
		};
		node.add_transaction(tx).await.unwrap();
	}

	// Then: All transactions are retrievable
	for i in 1..=5u64 {
		let retrieved = node.get_transaction(H256::from_low_u64_le(i)).await.unwrap();
		assert!(retrieved.is_some());
		assert_eq!(retrieved.unwrap().sys_fee, 10000 * i as i64);
	}
}

#[tokio::test]
async fn test_integration_add_transaction_without_block_fails() {
	// Given: A node with no mined blocks
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	let tx = TestTransaction {
		hash: H256::from_low_u64_le(1),
		sys_fee: 100,
		net_fee: 10,
		sender: H160::from_low_u64_le(1),
		valid_until: 100,
		attributes: Vec::new(),
		witnesses: Vec::new(),
	};

	// When/Then: Adding a transaction fails with UnknownBlock
	let result = node.add_transaction(tx).await;
	assert!(matches!(result, Err(TestNodeError::UnknownBlock)));
}

#[tokio::test]
async fn test_integration_unknown_transaction_query() {
	// Given: A node with a block but no matching transaction
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();

	// When/Then: Querying an unknown transaction returns error
	let result = node.get_transaction(H256::from_low_u64_le(12321)).await;
	assert!(matches!(result, Err(TestNodeError::UnknownTransaction)));
}

// =========================================================================
// Integration Tests: Fault Injection Patterns
// =========================================================================

#[tokio::test]
async fn test_integration_fault_injection_multiple_errors() {
	// Given: A node with several distinct faults injected
	let node = TestNode::new();
	let faults = vec![
		(H256::from_low_u64_le(1), TestNodeError::InsufficientFunds),
		(H256::from_low_u64_le(2), TestNodeError::Timeout),
		(H256::from_low_u64_le(3), TestNodeError::ValidationFailed("bad sig".to_string())),
		(H256::from_low_u64_le(4), TestNodeError::ConnectionClosed),
	];
	for (hash, err) in &faults {
		node.inject_fault(*hash, err.clone()).await;
	}

	// Then: Each fault is returned for its transaction
	for (hash, err) in &faults {
		assert_eq!(node.check_fault(hash).await.as_ref(), Some(err));
		let result = node.get_transaction(*hash).await;
		assert_eq!(result.err().as_ref(), Some(err));
	}
}

#[tokio::test]
async fn test_integration_fault_override_and_clear() {
	// Given: A node with a fault injected
	let node = TestNode::new();
	let tx = H256::from_low_u64_le(50);
	node.inject_fault(tx, TestNodeError::Timeout).await;
	assert!(matches!(node.check_fault(&tx).await, Some(TestNodeError::Timeout)));

	// When: Overriding the same transaction fault
	node.inject_fault(tx, TestNodeError::InsufficientFunds).await;

	// Then: The latest fault takes precedence
	assert!(matches!(node.check_fault(&tx).await, Some(TestNodeError::InsufficientFunds)));

	// When: Clearing faults
	node.clear_faults().await;

	// Then: No fault remains
	assert_eq!(node.check_fault(&tx).await, None);
}

#[tokio::test]
async fn test_integration_fault_does_not_affect_other_transactions() {
	// Given: A node with one faulted and one valid transaction
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	let valid_tx = TestTransaction {
		hash: H256::from_low_u64_le(100),
		sys_fee: 500,
		net_fee: 50,
		sender: H160::from_low_u64_le(1),
		valid_until: 200,
		attributes: Vec::new(),
		witnesses: Vec::new(),
	};
	node.add_transaction(valid_tx).await.unwrap();
	node.inject_fault(H256::from_low_u64_le(200), TestNodeError::InsufficientFunds)
		.await;

	// Then: Valid transaction is unaffected
	let ok = node.get_transaction(H256::from_low_u64_le(100)).await;
	assert!(ok.unwrap().is_some());
	// And: Faulted transaction returns error
	let err = node.get_transaction(H256::from_low_u64_le(200)).await;
	assert!(matches!(err, Err(TestNodeError::InsufficientFunds)));
}

// =========================================================================
// Integration Tests: Snapshot Creation & Restoration
// =========================================================================

#[tokio::test]
async fn test_integration_snapshot_full_restoration() {
	// Given: A node with blocks, balances, and faults
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();
	let account = H160::from_low_u64_le(10);
	node.set_token_balance(&account, U256::from(7777)).await;
	node.inject_fault(H256::from_low_u64_le(3), TestNodeError::Timeout).await;

	// When: Taking a snapshot
	let snapshot = node.take_snapshot().await.unwrap();
	assert_eq!(snapshot.block_height, 2);
	assert_eq!(snapshot.blocks.len(), 2);

	// And: Mutating state afterward
	node.mine_block().await.unwrap();
	node.set_token_balance(&account, U256::from(1)).await;
	let late = H160::from_low_u64_le(11);
	node.set_token_balance(&late, U256::from(5)).await;
	node.clear_faults().await;

	// When: Restoring the snapshot
	node.restore_snapshot(&snapshot).await.unwrap();

	// Then: Height, balance, and faults are restored
	assert_eq!(node.get_block_count().await.unwrap(), 2);
	assert_eq!(node.get_token_balance(&account).await, Some(U256::from(7777)));
	// And: state created after the snapshot is gone
	assert_eq!(node.get_token_balance(&late).await, None);
	assert!(matches!(
		node.check_fault(&H256::from_low_u64_le(3)).await,
		Some(TestNodeError::Timeout)
	));
}

#[tokio::test]
async fn test_integration_snapshot_preserves_block_hashes() {
	// Given: A node with blocks and a snapshot
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	let block0 = node.mine_block().await.unwrap();
	let block1 = node.mine_block().await.unwrap();
	let snapshot = node.take_snapshot().await.unwrap();

	// When: Resetting and restoring
	node.reset_chain().await.unwrap();
	node.restore_snapshot(&snapshot).await.unwrap();

	// Then: Blocks are retrievable by hash after restore
	let restored0 = node.get_block_by_hash(block0.hash).await.unwrap();
	let restored1 = node.get_block_by_hash(block1.hash).await.unwrap();
	assert_eq!(restored0.unwrap().index, 0);
	assert_eq!(restored1.unwrap().index, 1);
}

// =========================================================================
// Integration Tests: Multi-account Balance Queries
// =========================================================================

#[tokio::test]
async fn test_integration_multi_account_across_chain_state() {
	// Given: A node with several accounts and blocks
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	let accounts: Vec<(H160, U256)> =
		(1..=10u64).map(|i| (H160::from_low_u64_le(i), U256::from(i * 100))).collect();
	for (acc, bal) in &accounts {
		node.set_token_balance(acc, *bal).await;
	}
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();

	// When/Then: All balances persist across mined blocks
	for (acc, bal) in &accounts {
		assert_eq!(node.get_token_balance(acc).await, Some(*bal));
	}

	// And: Snapshot captures all balances
	let snapshot = node.take_snapshot().await.unwrap();
	assert_eq!(snapshot.account_balances.len(), 10);
}

// =========================================================================
// Integration Tests: wait_for_block
// =========================================================================

#[tokio::test]
async fn waits_for_the_next_index_and_wakes_every_waiter() {
	let node = TestNode::builder().with_initial_height(100).build_with_node();
	let mut first = Box::pin(node.wait_for_block(100, 1000));
	let mut second = Box::pin(node.wait_for_block(100, 1000));
	assert!(futures_util::poll!(&mut first).is_pending());
	assert!(futures_util::poll!(&mut second).is_pending());
	let block = node.mine_block().await.unwrap();
	assert_eq!(first.await.unwrap().hash, block.hash);
	assert_eq!(second.await.unwrap().hash, block.hash);
	assert_eq!(node.wait_for_block(100, 0).await.unwrap().index, 100);
	let snapshot = node.take_snapshot().await.unwrap();
	node.reset_chain().await.unwrap();
	let mut restored = Box::pin(node.wait_for_block(100, 1000));
	assert!(futures_util::poll!(&mut restored).is_pending());
	node.restore_snapshot(&snapshot).await.unwrap();
	assert_eq!(restored.await.unwrap().hash, block.hash);
}

#[tokio::test]
async fn waiting_budget_includes_response_delay() {
	let mut node = TestNode::new();
	node.mine_block().await.unwrap();
	node.set_response_delay(100);
	assert!(matches!(node.wait_for_block(0, 1).await, Err(TestNodeError::Timeout)));
}

#[tokio::test]
async fn corrupt_snapshots_and_duplicate_transactions_leave_state_unchanged() {
	let node = TestNode::builder().with_initial_height(12).build_with_node();
	let first = node.mine_block().await.unwrap();
	let tx = TestTransaction {
		hash: H256::from_low_u64_le(99),
		sys_fee: 1,
		net_fee: 2,
		sender: H160::zero(),
		valid_until: 100,
		attributes: vec![],
		witnesses: vec![],
	};
	node.add_transaction(tx.clone()).await.unwrap();
	let last = node.mine_block().await.unwrap();
	assert!(matches!(
		node.add_transaction(tx.clone()).await,
		Err(TestNodeError::ValidationFailed(_))
	));
	let valid = node.take_snapshot().await.unwrap();
	assert_eq!(valid.transaction_to_block[&tx.hash], first.hash);
	node.restore_snapshot(&valid).await.unwrap();
	let mut bad = valid.clone();
	bad.transaction_to_block.clear();
	assert_eq!(node.restore_snapshot(&bad).await, Err(TestNodeError::SnapshotCorrupted));
	let mut bad = valid.clone();
	bad.blocks.get_mut(&last.index).unwrap().prev_hash = H256::zero();
	assert_eq!(node.restore_snapshot(&bad).await, Err(TestNodeError::SnapshotCorrupted));
	let mut bad = valid;
	bad.block_height += 1;
	assert_eq!(node.restore_snapshot(&bad).await, Err(TestNodeError::SnapshotCorrupted));
	assert_eq!(node.get_best_block_hash().await.unwrap(), last.hash);
	assert_eq!(node.get_transaction(tx.hash).await.unwrap().unwrap().sys_fee, tx.sys_fee);
}

#[tokio::test]
async fn cancelled_reset_keeps_ledger_and_faults_consistent() {
	let node = TestNode::new();
	let block = node.mine_block().await.unwrap();
	node.inject_fault(block.hash, TestNodeError::Timeout).await;
	let guard = node.faults.read().await;
	{
		let reset = node.reset_chain();
		tokio::pin!(reset);
		assert!(futures_util::poll!(reset).is_pending());
	}
	drop(guard);
	assert_eq!(node.get_block_by_index(block.index).await.unwrap().unwrap().hash, block.hash);
	assert_eq!(node.check_fault(&block.hash).await, Some(TestNodeError::Timeout));
}

#[tokio::test]
async fn concurrent_miners_produce_distinct_linked_blocks_in_milliseconds() {
	let node = TestNode::builder().with_block_time(750).build_with_node();
	// Queue all miners behind the same writer to exercise lock handoffs.
	let lock = node.ledger.write().await;
	let mut miners = Box::pin(futures_util::future::join_all((0..16).map(|_| node.mine_block())));
	assert!(futures_util::poll!(&mut miners).is_pending());
	drop(lock);
	let blocks = miners.await.into_iter().collect::<Result<Vec<_>, _>>().unwrap();
	assert_eq!(node.get_block_count().await.unwrap(), 16);
	for (index, block) in blocks.iter().enumerate() {
		assert_eq!(block.index as usize, index);
		assert_eq!(block.timestamp, node.timestamp_base + index as u64 * 750);
		assert_eq!(block.primary, index % 4);
		if index > 0 {
			assert_eq!(block.prev_hash, blocks[index - 1].hash);
		}
	}
	assert_eq!(node.get_best_block_hash().await.unwrap(), blocks[15].hash);
}

#[tokio::test]
async fn invalid_mining_configuration_keeps_ledger_unchanged() {
	for node in [
		TestNode::builder().with_validator_count(0).build_with_node(),
		TestNode::builder().with_initial_height(u32::MAX).build_with_node(),
		TestNode::builder()
			.with_initial_height(1)
			.with_block_time(u64::MAX)
			.build_with_node(),
	] {
		assert!(matches!(node.mine_block().await, Err(TestNodeError::InvalidParams(_))));
		assert_eq!(node.get_block_count().await.unwrap(), node.initial_height());
		assert_eq!(node.get_best_block_hash().await, Err(TestNodeError::UnknownBlock));
	}
}

#[tokio::test]
async fn test_integration_wait_for_block_success() {
	// Given: A node at initial height with blocks already present
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();

	// When: Waiting for a block that already exists
	let block = node.wait_for_block(1, 500).await.unwrap();

	// Then: The requested block is returned
	assert_eq!(block.index, 1);
}

#[tokio::test]
async fn test_integration_wait_for_block_timeout() {
	// Given: A node that will never reach the target height
	let node = TestNode::builder().with_initial_height(0).build_with_node();

	// When: Waiting for an unreachable height with a short timeout
	let result = node.wait_for_block(100, 50).await;

	// Then: A timeout error is returned
	assert!(matches!(result, Err(TestNodeError::Timeout)));
}

// =========================================================================
// Integration Tests: Response Delay (Network Latency Simulation)
// =========================================================================

#[tokio::test]
async fn test_integration_response_delay_applies_to_queries() {
	// Given: A node with a configured response delay
	let mut node = TestNode::new();
	node.set_response_delay(50);
	assert_eq!(node.response_delay(), 50);
	node.mine_block().await.unwrap();

	// When: Performing a delayed query
	let start = std::time::Instant::now();
	node.get_best_block_hash().await.unwrap();
	let elapsed = start.elapsed();

	// Then: The delay is respected
	assert!(elapsed.as_millis() >= 50);
}

#[tokio::test]
async fn test_integration_zero_delay_is_fast() {
	// Given: A node with no response delay
	let node = TestNode::new();
	assert_eq!(node.response_delay(), 0);

	// When: Performing a query
	let start = std::time::Instant::now();
	node.get_block_count().await.unwrap();
	let elapsed = start.elapsed();

	// Then: The query completes quickly (well under a delay threshold)
	assert!(elapsed.as_millis() < 50);
}

// =========================================================================
// Integration Tests: Config, Errors, and Provider Trait
// =========================================================================

#[tokio::test]
async fn test_integration_config_magic_number_deterministic() {
	// Given: Two configs with the same network name
	let a = TestNodeConfig { network_name: "testmagic".to_string(), ..Default::default() };
	let b = TestNodeConfig { network_name: "testmagic".to_string(), ..Default::default() };

	// Then: Magic numbers are deterministic and equal
	assert_eq!(a.magic_number(), b.magic_number());

	// And: Different names produce different magic numbers
	let c = TestNodeConfig { network_name: "othernet".to_string(), ..Default::default() };
	assert_ne!(a.magic_number(), c.magic_number());
}

#[tokio::test]
async fn test_integration_error_display_and_conversion() {
	// Given: Various error constructions
	let from_str: TestNodeError = "boom".into();
	let from_string: TestNodeError = String::from("kaboom").into();

	// Then: String conversions map to Internal
	assert!(matches!(from_str, TestNodeError::Internal(_)));
	assert!(matches!(from_string, TestNodeError::Internal(_)));

	// And: Display formatting works for representative variants
	assert_eq!(TestNodeError::UnknownBlock.to_string(), "Unknown block");
	assert_eq!(TestNodeError::Timeout.to_string(), "Request timeout");
	assert!(TestNodeError::InvalidParams("x".to_string()).to_string().contains("x"));
}

#[tokio::test]
async fn strict_mock_broadcast_matches_sdk_hash_and_rejects_incomplete_frames() {
	use crate::{
		neo_builder::{AccountSigner, Transaction, Witness, WitnessExt},
		neo_clients::HttpProvider,
		neo_protocol::Account,
	};
	let node = TestNode::builder().with_strict_validation(true).build_with_node();
	let signer = AccountSigner::none(&Account::from(H160::from_low_u64_le(1))).unwrap();
	let tx = Transaction::<HttpProvider> {
		signers: vec![signer.into()],
		witnesses: vec![Witness::from_scripts(vec![1, 2], vec![3])],
		script: vec![0x11],
		valid_until_block: 100,
		..Default::default()
	};
	let mut wire = tx.try_to_array().unwrap();
	assert_eq!(node.send_raw_transaction(&wire).await.unwrap(), tx.tx_id().unwrap());
	assert!(node.send_raw_transaction(&wire[..wire.len() - 1]).await.is_err());
	wire.push(0);
	assert!(node.send_raw_transaction(&wire).await.is_err());
}

#[tokio::test]
async fn test_integration_mock_rpc_provider_trait() {
	// Given: A node used through the MockRPCProvider trait
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	let provider: &dyn MockRPCProvider = &node;

	// Then: Trait methods delegate correctly
	assert_eq!(provider.get_block_count().await.unwrap(), 1);
	let hash = provider.get_best_block_hash().await.unwrap();
	assert!(provider.get_block_by_hash(hash).await.unwrap().is_some());

	// And: invoke_contract returns a HALT state
	let result = provider.invoke_contract(&H160::zero(), "balanceOf", &[]).await.unwrap();
	assert_eq!(result["state"], "HALT");

	// And: send_raw_transaction returns a hash
	let tx_hash = provider.send_raw_transaction(&[1, 2, 3]).await.unwrap();
	assert_ne!(tx_hash, H256::zero());
	assert_eq!(provider.send_raw_transaction(&[1, 2, 3]).await.unwrap(), tx_hash);
	assert_ne!(provider.send_raw_transaction(&[1, 2, 4]).await.unwrap(), tx_hash);
}

#[tokio::test]
async fn test_integration_block_navigation() {
	// Given: A node with several blocks
	let node = TestNode::builder().with_initial_height(0).build_with_node();
	node.mine_block().await.unwrap();
	node.mine_block().await.unwrap();

	// When/Then: Query by index and by hash agree
	let by_index = node.get_block_by_index(1).await.unwrap().unwrap();
	let by_hash = node.get_block_by_hash(by_index.hash).await.unwrap().unwrap();
	assert_eq!(by_index.index, by_hash.index);
	assert_eq!(by_index.hash, by_hash.hash);

	// And: Unknown index returns None
	assert!(node.get_block_by_index(999).await.unwrap().is_none());
	// And: Unknown hash returns an error
	assert!(node.get_block_by_hash(H256::from_low_u64_le(4242)).await.is_err());
}

#[tokio::test]
async fn test_integration_next_primary_configuration() {
	// Given: A node with a manually set next primary
	let node = TestNode::builder()
		.with_initial_height(0)
		.with_validator_count(4)
		.build_with_node();
	node.set_next_primary(2).await;

	// When: Mining a block
	let block = node.mine_block().await.unwrap();

	// Then: The block uses the configured primary
	assert_eq!(block.primary, 2);
}

#[tokio::test]
async fn test_integration_from_config_constructor() {
	// Given: A custom config
	let config = TestNodeConfig {
		initial_height: 42,
		network_name: "confignet".to_string(),
		validator_count: 5,
		..Default::default()
	};

	// When: Building via from_config
	let node = TestNode::from_config(config);

	// Then: Config is applied
	assert_eq!(node.get_block_count().await.unwrap(), 42);
	assert_eq!(node.initial_height(), 42);
}
