use super::*;
use crate::{
	neo_builder::{uint160_from_script_hash, uint256_from_h256},
	neo_clients::{MockProvider, RpcClient},
	neo_protocol::{Execution, NeoBlock, RTransaction},
};
use neo3_primitives::TriggerType;
use neo3_rpc_client::models::RpcApplicationLog;
use neo3_vm::VmState;
use serde_json::json;
use std::str::FromStr;

fn sample_contract() -> H160 {
	H160::repeat_byte(0xef)
}

fn notification(contract: H160, event_name: &str) -> LogNotification {
	LogNotification {
		contract: uint160_from_script_hash(&contract),
		event_name: event_name.to_string(),
		state: StackItem::Null,
	}
}

fn application_log(tx_hash: H256, notifications: Vec<LogNotification>) -> ApplicationLog {
	ApplicationLog::new(RpcApplicationLog {
		tx_id: Some(uint256_from_h256(&tx_hash)),
		block_hash: None,
		executions: vec![Execution {
			trigger: TriggerType::Application,
			vm_state: VmState::Halt,
			gas_consumed: "0".to_string(),
			exception_message: None,
			stack: vec![],
			notifications,
		}],
	})
}

#[tokio::test]
async fn invalid_notification_does_not_advance_the_event_cursor_or_shift_indexes() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = sample_contract();
	let hash = H256::from_low_u64_be(1234);
	provider.push_result("getblock", json!({"index":12,"merkleroot":hash,"tx":[{"hash":hash}]}));
	let log = application_log(
		hash,
		vec![notification(contract, "First"), notification(contract, "Second")],
	);
	let valid = serde_json::to_value(log).unwrap();
	let mut damaged = valid.clone();
	damaged["executions"][0]["notifications"][0] = json!({"eventname":"First"});
	provider.push_result("getapplicationlog", damaged);
	let query = ContractEventQuery::new(contract).event_name("Second").block_range(12, 12);
	let mut cursor = query.cursor(&client).unwrap();
	assert!(cursor.next_page().await.is_err());
	assert_eq!(provider.take_requests().len(), 2);
	provider.push_result("getapplicationlog", valid);
	let page = cursor.next_page().await.unwrap();
	assert_eq!(page.len(), 1);
	assert_eq!(page[0].notification_index, 1);
	assert_eq!(provider.take_requests().len(), 1);
}

#[test]
fn builder_stores_filters() {
	let contract = H160::repeat_byte(0xab);
	let query = ContractEventQuery::new(contract)
		.event_name("Transfer")
		.block_range(10, 20)
		.limit(5);

	assert_eq!(query.contract(), contract);
	assert_eq!(query.event_name_filter(), Some("Transfer"));
	assert_eq!(query.from_block_index(), Some(10));
	assert_eq!(query.to_block_index(), Some(20));
	assert_eq!(query.result_limit(), Some(5));
}

#[test]
fn from_and_to_block_setters_are_independent() {
	let query = ContractEventQuery::new(H160::repeat_byte(0x01)).from_block(7).to_block(9);
	assert_eq!(query.from_block_index(), Some(7));
	assert_eq!(query.to_block_index(), Some(9));
}

#[test]
fn matches_filters_by_contract_and_event_name() {
	let contract = H160::repeat_byte(0xab);
	let other = H160::repeat_byte(0xcd);

	// No event-name filter: only the contract matters.
	let any_event = ContractEventQuery::new(contract);
	assert!(any_event.matches(&notification(contract, "Transfer")));
	assert!(any_event.matches(&notification(contract, "Approval")));
	assert!(!any_event.matches(&notification(other, "Transfer")));

	// With event-name filter: both must match.
	let transfers = ContractEventQuery::new(contract).event_name("Transfer");
	assert!(transfers.matches(&notification(contract, "Transfer")));
	assert!(!transfers.matches(&notification(contract, "Approval")));
	assert!(!transfers.matches(&notification(other, "Transfer")));
}

#[test]
fn collect_from_log_extracts_only_matching_notifications() {
	let contract = H160::repeat_byte(0xab);
	let other = H160::repeat_byte(0xcd);
	let tx_hash = H256::repeat_byte(0x11);

	let log = application_log(
		tx_hash,
		vec![
			notification(contract, "Transfer"), // index 0: match
			notification(other, "Transfer"),    // index 1: wrong contract
			notification(contract, "Approval"), // index 2: wrong event
			notification(contract, "Transfer"), // index 3: match
		],
	);

	let query = ContractEventQuery::new(contract).event_name("Transfer");
	let results = query.collect_from_log(tx_hash, 42, &log);

	assert_eq!(results.len(), 2);
	assert_eq!(results[0].notification_index, 0);
	assert_eq!(results[1].notification_index, 3);
	for result in &results {
		assert_eq!(result.contract, contract);
		assert_eq!(result.event_name, "Transfer");
		assert_eq!(result.tx_hash, tx_hash);
		assert_eq!(result.block_index, 42);
	}
}

#[tokio::test]
async fn execute_requires_a_block_range() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider);

	// No range configured at all.
	let err = ContractEventQuery::new(H160::repeat_byte(0xab))
		.execute(&client)
		.await
		.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("starting block")));

	// Only the start block configured.
	let err = ContractEventQuery::new(H160::repeat_byte(0xab))
		.from_block(5)
		.execute(&client)
		.await
		.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("ending block")));

	// Inverted range.
	let err = ContractEventQuery::new(H160::repeat_byte(0xab))
		.block_range(20, 10)
		.execute(&client)
		.await
		.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("greater than")));
}

#[tokio::test]
async fn execute_scans_blocks_and_filters_notifications() {
	let contract = sample_contract();
	let other = H160::repeat_byte(0xcd);
	let tx_hash =
		H256::from_str("0x1111111111111111111111111111111111111111111111111111111111111111")
			.unwrap();

	// Build a block that contains exactly one transaction.
	let tx = RTransaction::new(
		tx_hash,
		0,
		0,
		0,
		String::new(),
		"0".to_string(),
		"0".to_string(),
		0,
		vec![],
		vec![],
		String::new(),
		vec![],
	);
	let block = NeoBlock {
		hash: H256::zero(),
		size: 0,
		version: 0,
		prev_block_hash: H256::zero(),
		merkle_root_hash: tx.hash,
		time: 0,
		nonce: "0".to_string(),
		index: 100,
		primary: None,
		next_consensus: String::new(),
		witnesses: None,
		transactions: Some(vec![tx]),
		confirmations: 1,
		next_block_hash: None,
	};

	// Application log with one matching and one non-matching notification.
	let log = application_log(
		tx_hash,
		vec![notification(other, "Transfer"), notification(contract, "Transfer")],
	);

	let provider = MockProvider::new();
	// getblock params are [index, 1] (full transactions).
	provider.push_result_with_params(
		"getblock",
		json!([100, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	// getapplicationlog params are [hex(tx_hash)] (no 0x prefix, little-endian bytes).
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(tx_hash.0)]),
		serde_json::to_value(&log).unwrap(),
	);
	let client = RpcClient::new(provider.clone());

	let results = ContractEventQuery::new(contract)
		.event_name("Transfer")
		.block_range(100, 100)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 1);
	assert_eq!(results[0].contract, contract);
	assert_eq!(results[0].event_name, "Transfer");
	assert_eq!(results[0].tx_hash, tx_hash);
	assert_eq!(results[0].block_index, 100);
	assert_eq!(results[0].notification_index, 1);

	// Both RPC methods were exercised exactly once.
	let requests = provider.take_requests();
	let methods: Vec<String> = requests.iter().map(|(m, _)| m.clone()).collect();
	assert_eq!(methods, vec!["getblock".to_string(), "getapplicationlog".to_string()]);
}

#[tokio::test]
async fn execute_honours_limit() {
	let contract = sample_contract();
	let tx_hash =
		H256::from_str("0x2222222222222222222222222222222222222222222222222222222222222222")
			.unwrap();

	let tx = RTransaction::new(
		tx_hash,
		0,
		0,
		0,
		String::new(),
		"0".to_string(),
		"0".to_string(),
		0,
		vec![],
		vec![],
		String::new(),
		vec![],
	);
	let block = NeoBlock {
		hash: H256::zero(),
		size: 0,
		version: 0,
		prev_block_hash: H256::zero(),
		merkle_root_hash: tx.hash,
		time: 0,
		nonce: "0".to_string(),
		index: 200,
		primary: None,
		next_consensus: String::new(),
		witnesses: None,
		transactions: Some(vec![tx]),
		confirmations: 1,
		next_block_hash: None,
	};

	// Three matching notifications, but the limit caps the result at two.
	let log = application_log(
		tx_hash,
		vec![
			notification(contract, "Transfer"),
			notification(contract, "Transfer"),
			notification(contract, "Transfer"),
		],
	);

	let provider = MockProvider::new();
	provider.push_result_with_params(
		"getblock",
		json!([200, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(tx_hash.0)]),
		serde_json::to_value(&log).unwrap(),
	);
	let client = RpcClient::new(provider);

	let results = ContractEventQuery::new(contract)
		.event_name("Transfer")
		.block_range(200, 200)
		.limit(2)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn contract_event_query_limit_zero_makes_no_rpc_calls() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let results = ContractEventQuery::new(sample_contract())
		.block_range(1, 10)
		.limit(0)
		.execute(&client)
		.await
		.unwrap();
	assert!(results.is_empty());
	assert!(provider.take_requests().is_empty());
}
