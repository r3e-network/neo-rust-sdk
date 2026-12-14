use super::*;
use crate::{
	neo_builder::{h256_from_uint256, uint160_from_script_hash, uint256_from_h256},
	neo_clients::{MockProvider, RpcClient},
	neo_protocol::{Execution, NeoBlock, RTransaction},
};
use neo3_primitives::TriggerType;
use neo3_rpc_client::models::RpcApplicationLog;
use neo3_vm::VmState;
use serde_json::json;
use std::str::FromStr;

fn sample_account() -> H160 {
	// Deliberately not palindromic: the wire bytes are the reverse of the
	// stored display bytes.
	H160::from_low_u64_be(0x0123456789abcdef)
}

fn sample_contract() -> H160 {
	H160::repeat_byte(0xef)
}

/// A `ByteString` stack item carrying `hash` as the node wires a `UInt160`.
fn account_byte_string(hash: H160) -> StackItem {
	StackItem::ByteString(hash.to_le_vec())
}

/// A `Buffer` stack item carrying `hash` as the node wires a `UInt160`.
///
/// Same payload as [`account_byte_string`] but as the `Buffer` variant, so
/// traversal of both leaf byte types is exercised.
fn account_buffer(hash: H160) -> StackItem {
	StackItem::Buffer(hash.to_le_vec())
}

/// A notification raised by `contract`, as the node models it.
fn notification(contract: H160, event_name: String, state: StackItem) -> LogNotification {
	LogNotification { contract: uint160_from_script_hash(&contract), event_name, state }
}

/// A `Transfer`-shaped notification whose state references `account`.
fn account_notification(contract: H160, event_name: &str, account: H160) -> LogNotification {
	let state = StackItem::Array(vec![account_byte_string(account), StackItem::Integer(42)]);
	notification(contract, event_name.to_string(), state)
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

/// The transaction a test application log belongs to.
fn log_tx_hash(log: &ApplicationLog) -> H256 {
	h256_from_uint256(&log.tx_id.expect("a test log carries a tx id"))
}

fn transaction(tx_hash: H256) -> RTransaction {
	RTransaction::new(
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
	)
}

fn block(index: u32, transactions: Vec<RTransaction>) -> NeoBlock {
	NeoBlock {
		hash: H256::zero(),
		size: 0,
		version: 0,
		prev_block_hash: H256::zero(),
		merkle_root_hash: crate::neo_protocol::transaction_merkle_root(
			transactions.iter().map(|tx| tx.hash),
		)
		.unwrap(),
		time: 0,
		nonce: "0".to_string(),
		index,
		primary: None,
		next_consensus: String::new(),
		witnesses: None,
		transactions: Some(transactions),
		confirmations: 1,
		next_block_hash: None,
	}
}

fn push_block_with_logs(provider: &MockProvider, index: u32, logs: &[ApplicationLog]) {
	let transactions = logs.iter().map(|log| transaction(log_tx_hash(log))).collect();
	provider.push_result_with_params(
		"getblock",
		json!([index, 1]),
		serde_json::to_value(block(index, transactions)).unwrap(),
	);
	for log in logs {
		let tx_hash = log_tx_hash(log);
		provider.push_result_with_params(
			"getapplicationlog",
			json!([hex::encode(tx_hash.0)]),
			serde_json::to_value(log).unwrap(),
		);
	}
}

#[test]
fn builder_stores_filters() {
	let account = sample_account();
	let contract = sample_contract();
	let query = AccountEventQuery::new(account)
		.contract(contract)
		.event_name("Transfer")
		.block_range(10, 20)
		.limit(5);

	assert_eq!(query.account(), account);
	assert_eq!(query.contract_filter(), Some(contract));
	assert_eq!(query.event_name_filter(), Some("Transfer"));
	assert_eq!(query.from_block_index(), Some(10));
	assert_eq!(query.to_block_index(), Some(20));
	assert_eq!(query.result_limit(), Some(5));
}

#[test]
fn effective_result_cap_uses_tighter_bound() {
	let account = sample_account();

	assert_eq!(AccountEventQuery::new(account).options.effective_result_cap(), None);
	assert_eq!(AccountEventQuery::new(account).limit(5).options.effective_result_cap(), Some(5));
	assert_eq!(
		AccountEventQuery::new(account).page_size(3).options.effective_result_cap(),
		Some(3)
	);
	assert_eq!(
		AccountEventQuery::new(account)
			.limit(5)
			.page_size(3)
			.options
			.effective_result_cap(),
		Some(3)
	);
	assert_eq!(
		AccountEventQuery::new(account)
			.limit(2)
			.page_size(3)
			.options
			.effective_result_cap(),
		Some(2)
	);
}

#[test]
fn from_and_to_block_setters_are_independent() {
	let query = AccountEventQuery::new(sample_account()).from_block(7).to_block(9);
	assert_eq!(query.from_block_index(), Some(7));
	assert_eq!(query.to_block_index(), Some(9));
}

#[test]
fn address_constructor_round_trips() {
	let account = sample_account();
	let query = AccountEventQuery::address(&account.to_address()).unwrap();
	assert_eq!(query.account(), account);

	let err = AccountEventQuery::address("not-a-valid-address").unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("Invalid account")));
}

#[test]
fn matches_account_filters_by_state_content() {
	let account = sample_account();
	let other_account = H160::repeat_byte(0xbb);
	let contract = sample_contract();

	let query = AccountEventQuery::new(account);

	// Positive: state references the target account.
	assert!(query.matches_account(&account_notification(contract, "Transfer", account)));

	// Negative: state references a different account.
	assert!(!query.matches_account(&account_notification(contract, "Transfer", other_account)));

	// Negative: no byte-string payload at all.
	let empty = notification(contract, "Transfer".to_string(), StackItem::Null);
	assert!(!query.matches_account(&empty));
}

#[test]
fn matches_account_with_contract_filter() {
	let account = sample_account();
	let contract = sample_contract();
	let other_contract = H160::repeat_byte(0xcd);

	let query = AccountEventQuery::new(account).contract(contract).event_name("Transfer");

	// Right contract, right event, references account.
	assert!(query.matches_account(&account_notification(contract, "Transfer", account)));
	// Wrong contract.
	assert!(!query.matches_account(&account_notification(other_contract, "Transfer", account)));
	// Wrong event name.
	assert!(!query.matches_account(&account_notification(contract, "Approval", account)));
}

#[test]
fn matches_account_traverses_complex_state_and_rejects_wrong_length() {
	let account = sample_account();
	let other_account = H160::repeat_byte(0xbb);
	let contract = sample_contract();
	let query = AccountEventQuery::new(account);

	// Positive: a `Buffer` leaf (not a `ByteString`) that matches the account.
	let buffer_state = StackItem::Array(vec![account_buffer(account)]);
	assert!(query.matches_account(&notification(contract, "Transfer".to_string(), buffer_state,)));

	// Positive: the account is buried deep inside a nested Struct -> Map -> Array.
	let nested_state = StackItem::Struct(vec![
		StackItem::Integer(7),
		StackItem::Map(vec![(
			StackItem::ByteString(b"to".to_vec()),
			StackItem::Array(vec![account_byte_string(account)]),
		)]),
	]);
	assert!(query.matches_account(&notification(contract, "Transfer".to_string(), nested_state,)));

	// Negative: a 19-byte `ByteString` must NOT match (wrong length).
	let short_state = StackItem::Array(vec![StackItem::ByteString(vec![0xaa; 19])]);
	assert!(!query.matches_account(&notification(contract, "Transfer".to_string(), short_state,)));

	// Negative: an equally deep structure that only references a different account.
	let other_nested = StackItem::Struct(vec![StackItem::Map(vec![(
		StackItem::ByteString(b"to".to_vec()),
		StackItem::Array(vec![account_buffer(other_account)]),
	)])]);
	assert!(!query.matches_account(&notification(contract, "Transfer".to_string(), other_nested,)));
}

#[test]
fn collect_from_log_extracts_account_events() {
	let account = sample_account();
	let other_account = H160::repeat_byte(0xbb);
	let contract = sample_contract();
	let tx_hash = H256::repeat_byte(0x11);

	let log = application_log(
		tx_hash,
		vec![
			account_notification(contract, "Transfer", account), // index 0: match
			account_notification(contract, "Transfer", other_account), // index 1: wrong account
			account_notification(contract, "Transfer", account), // index 2: match
		],
	);

	let query = AccountEventQuery::new(account).event_name("Transfer");
	let results = query.collect_from_log(tx_hash, 42, &log);

	assert_eq!(results.len(), 2);
	assert_eq!(results[0].notification_index, 0);
	assert_eq!(results[1].notification_index, 2);
	for result in &results {
		assert_eq!(result.contract, contract);
		assert_eq!(result.event_name, "Transfer");
		assert_eq!(result.tx_hash, tx_hash);
		assert_eq!(result.block_index, 42);
	}
}

#[tokio::test]
async fn execute_requires_block_range() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider);

	// No range configured at all.
	let err = AccountEventQuery::new(sample_account()).execute(&client).await.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("starting block")));

	// Only the start block configured.
	let err = AccountEventQuery::new(sample_account())
		.from_block(5)
		.execute(&client)
		.await
		.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("ending block")));

	// Inverted range.
	let err = AccountEventQuery::new(sample_account())
		.block_range(20, 10)
		.execute(&client)
		.await
		.unwrap_err();
	assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("greater than")));
}

#[tokio::test]
async fn rejects_another_blocks_transactions_even_when_empty() {
	let provider = MockProvider::new();
	provider.push_result("getblock", serde_json::to_value(block(18, vec![])).unwrap());
	let client = RpcClient::new(provider.clone());
	let query = AccountEventQuery::new(sample_account()).block_range(17, 17);
	let err = query.execute(&client).await.unwrap_err();
	assert!(err.to_string().contains("17") && err.to_string().contains("18"));
	assert_eq!(provider.take_requests().len(), 1);
}

#[tokio::test]
async fn rejects_missing_transaction_list_in_a_verbose_block() {
	let provider = MockProvider::new();
	let mut response = serde_json::to_value(block(17, vec![])).unwrap();
	response.as_object_mut().unwrap().remove("tx");
	provider.push_result("getblock", response);
	let client = RpcClient::new(provider);
	let query = AccountEventQuery::new(sample_account()).block_range(17, 17);
	assert!(query.execute(&client).await.is_err());
}

#[tokio::test]
async fn rejects_mismatched_or_absent_transaction_id_before_filtering() {
	let provider = MockProvider::new();
	let tx_hash = H256::from_low_u64_be(0x010203);
	let other = H256::from_low_u64_be(0x040506);
	provider.push_result(
		"getblock",
		serde_json::to_value(block(17, vec![transaction(tx_hash)])).unwrap(),
	);
	let client = RpcClient::new(provider.clone());
	let query = AccountEventQuery::new(sample_account()).block_range(17, 17);
	let mut log = application_log(other, vec![]);
	for id in [log.tx_id, None] {
		log.tx_id = id;
		provider.push_result("getapplicationlog", serde_json::to_value(&log).unwrap());
		let err = query.execute(&client).await.unwrap_err();
		assert!(err.to_string().contains(&format!("{tx_hash:#x}")), "{err}");
	}
}

#[tokio::test]
async fn execute_scans_and_filters() {
	let account = sample_account();
	let other_account = H160::repeat_byte(0xbb);
	let contract = sample_contract();
	let tx_hash =
		H256::from_str("0x1111111111111111111111111111111111111111111111111111111111111111")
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
		index: 100,
		primary: None,
		next_consensus: String::new(),
		witnesses: None,
		transactions: Some(vec![tx]),
		confirmations: 1,
		next_block_hash: None,
	};

	// One notification references the target account, one does not.
	let log = application_log(
		tx_hash,
		vec![
			account_notification(contract, "Transfer", other_account),
			account_notification(contract, "Transfer", account),
		],
	);

	let provider = MockProvider::new();
	provider.push_result_with_params(
		"getblock",
		json!([100, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(tx_hash.0)]),
		serde_json::to_value(&log).unwrap(),
	);
	let client = RpcClient::new(provider.clone());

	let results = AccountEventQuery::new(account)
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

	let requests = provider.take_requests();
	let methods: Vec<String> = requests.iter().map(|(m, _)| m.clone()).collect();
	assert_eq!(methods, vec!["getblock".to_string(), "getapplicationlog".to_string()]);
}

#[tokio::test]
async fn execute_honours_limit() {
	let account = sample_account();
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
			account_notification(contract, "Transfer", account),
			account_notification(contract, "Transfer", account),
			account_notification(contract, "Transfer", account),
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

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(200, 200)
		.limit(2)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn execute_honours_offset() {
	let account = sample_account();
	let contract = sample_contract();
	let tx_hash =
		H256::from_str("0x3333333333333333333333333333333333333333333333333333333333333333")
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
		index: 300,
		primary: None,
		next_consensus: String::new(),
		witnesses: None,
		transactions: Some(vec![tx]),
		confirmations: 1,
		next_block_hash: None,
	};

	// Three matching notifications; offset(1) drops the first, so two remain.
	let log = application_log(
		tx_hash,
		vec![
			account_notification(contract, "Transfer", account), // index 0: skipped by offset
			account_notification(contract, "Transfer", account), // index 1
			account_notification(contract, "Transfer", account), // index 2
		],
	);

	let provider = MockProvider::new();
	provider.push_result_with_params(
		"getblock",
		json!([300, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(tx_hash.0)]),
		serde_json::to_value(&log).unwrap(),
	);
	let client = RpcClient::new(provider);

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(300, 300)
		.offset(1)
		.execute(&client)
		.await
		.unwrap();

	// Two of the three matches survive the offset, and they are the later ones.
	assert_eq!(results.len(), 2);
	assert_eq!(results[0].notification_index, 1);
	assert_eq!(results[1].notification_index, 2);
}

#[tokio::test]
async fn execute_applies_offset_once_across_transactions() {
	let account = sample_account();
	let contract = sample_contract();
	let tx_hashes = [
		H256::repeat_byte(0x41),
		H256::repeat_byte(0x42),
		H256::repeat_byte(0x43),
		H256::repeat_byte(0x44),
	];
	let block = block(301, tx_hashes.iter().copied().map(transaction).collect());
	let provider = MockProvider::new();
	provider.push_result_with_params(
		"getblock",
		json!([301, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	for tx_hash in tx_hashes {
		let log =
			application_log(tx_hash, vec![account_notification(contract, "Transfer", account)]);
		provider.push_result_with_params(
			"getapplicationlog",
			json!([hex::encode(tx_hash.0)]),
			serde_json::to_value(&log).unwrap(),
		);
	}
	let client = RpcClient::new(provider);

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(301, 301)
		.offset(1)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.iter().map(|event| event.tx_hash).collect::<Vec<_>>(), tx_hashes[1..]);
}

#[tokio::test]
async fn execute_honours_page_size_without_limit() {
	let account = sample_account();
	let contract = sample_contract();
	let tx_hash = H256::repeat_byte(0x51);
	let block = block(302, vec![transaction(tx_hash)]);
	let log = application_log(
		tx_hash,
		vec![
			account_notification(contract, "Transfer", account),
			account_notification(contract, "Transfer", account),
			account_notification(contract, "Transfer", account),
		],
	);

	let provider = MockProvider::new();
	provider.push_result_with_params(
		"getblock",
		json!([302, 1]),
		serde_json::to_value(&block).unwrap(),
	);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(tx_hash.0)]),
		serde_json::to_value(&log).unwrap(),
	);
	let client = RpcClient::new(provider);

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(302, 302)
		.page_size(2)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 2);
	assert_eq!(results[0].notification_index, 0);
	assert_eq!(results[1].notification_index, 1);
}

#[tokio::test]
async fn execute_uses_smaller_of_limit_and_page_size_after_offset() {
	let account = sample_account();
	let contract = sample_contract();
	let tx_hash = H256::repeat_byte(0x52);
	let log = application_log(
		tx_hash,
		(0..5).map(|_| account_notification(contract, "Transfer", account)).collect(),
	);

	let provider = MockProvider::new();
	push_block_with_logs(&provider, 303, &[log]);
	let client = RpcClient::new(provider);

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(303, 303)
		.offset(1)
		.limit(3)
		.page_size(2)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 2);
	assert_eq!(results[0].notification_index, 1);
	assert_eq!(results[1].notification_index, 2);
}

#[tokio::test]
async fn execute_applies_offset_across_blocks() {
	let account = sample_account();
	let contract = sample_contract();
	let first_tx = H256::repeat_byte(0x53);
	let second_tx = H256::repeat_byte(0x54);
	let first_log =
		application_log(first_tx, vec![account_notification(contract, "Transfer", account)]);
	let second_log = application_log(
		second_tx,
		vec![
			account_notification(contract, "Transfer", account),
			account_notification(contract, "Transfer", account),
		],
	);

	let provider = MockProvider::new();
	push_block_with_logs(&provider, 304, &[first_log]);
	push_block_with_logs(&provider, 305, &[second_log]);
	let client = RpcClient::new(provider);

	let results = AccountEventQuery::new(account)
		.event_name("Transfer")
		.block_range(304, 305)
		.offset(2)
		.execute(&client)
		.await
		.unwrap();

	assert_eq!(results.len(), 1);
	assert_eq!(results[0].block_index, 305);
	assert_eq!(results[0].tx_hash, second_tx);
	assert_eq!(results[0].notification_index, 1);
}

#[tokio::test]
async fn zero_result_cap_issues_no_rpc_requests() {
	let page_provider = MockProvider::new();
	let page_client = RpcClient::new(page_provider.clone());
	let page_results = AccountEventQuery::new(sample_account())
		.block_range(1, 2)
		.page_size(0)
		.execute(&page_client)
		.await
		.unwrap();

	assert!(page_results.is_empty());
	assert!(page_provider.take_requests().is_empty());

	let limit_provider = MockProvider::new();
	let limit_client = RpcClient::new(limit_provider.clone());
	let limit_results = AccountEventQuery::new(sample_account())
		.block_range(1, 2)
		.limit(0)
		.execute_fast(&limit_client)
		.await
		.unwrap();

	assert!(limit_results.is_empty());
	assert!(limit_provider.take_requests().is_empty());
}

#[tokio::test]
async fn event_records_disambiguate_identical_notifications_and_keep_unfiltered_positions() {
	use crate::neo_contract::ContractEventQuery;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let contract = sample_contract();
	let hash = H256::from_low_u64_be(0x1234);
	let notification = |name| account_notification(contract, name, account);
	let mut log = application_log(hash, vec![notification("Skip"), notification("Transfer")]);
	let duplicate = log.executions[0].clone();
	let mut empty = duplicate.clone();
	empty.notifications.clear();
	log.executions.extend([empty, duplicate]);
	push_block_with_logs(&provider, 42, std::slice::from_ref(&log));

	let accounts = AccountEventQuery::new(account).event_name("Transfer").block_range(42, 42);
	let contracts = ContractEventQuery::new(contract).event_name("Transfer").block_range(42, 42);
	let expected = accounts.records_from_log(42, &log).unwrap();
	assert_eq!(expected.len(), 2);
	assert_eq!(expected[0].event, expected[1].event);
	assert_eq!(expected[0].position(), (hash, 0, 1));
	assert_eq!(expected[1].position(), (hash, 2, 1));
	assert!(expected.iter().all(|r| r.log_successful));
	assert_eq!(contracts.records_from_log(42, &log).unwrap(), expected);
	assert_eq!(accounts.execute_records(&client).await.unwrap(), expected);
	assert_eq!(contracts.execute_records(&client).await.unwrap(), expected);
	assert_eq!(provider.take_requests().len(), 4);

	let mut cursor = accounts.clone().page_size(1).cursor(&client).unwrap();
	assert_eq!(cursor.next_page().await.unwrap(), [expected[0].event.clone()]);
	assert_eq!(cursor.next_records().await.unwrap(), expected[1..]);
	assert!(cursor.next_records().await.unwrap().is_empty());
	assert_eq!(provider.take_requests().len(), 2);
	let mut cursor = contracts.page_size(1).cursor(&client).unwrap();
	assert_eq!(cursor.next_records().await.unwrap(), expected[..1]);
	assert_eq!(cursor.next_page().await.unwrap(), [expected[1].event.clone()]);
	assert_eq!(provider.take_requests().len(), 2);
	assert_eq!(accounts.offset(1).limit(1).execute_records(&client).await.unwrap(), expected[1..]);

	let encoded = serde_json::to_value(&expected[1]).unwrap();
	assert_eq!(encoded["execution_index"], 2);
	assert_eq!(encoded["notification_index"], 1);
	assert_eq!(encoded["tx_hash"], json!(hash));
	assert_eq!(encoded["state"]["type"], "Array");
	assert_eq!(serde_json::from_value::<EventRecord>(encoded.clone()).unwrap(), expected[1]);
	for (field, value) in [
		("contract", json!("ab".repeat(19) + "  ")),
		("tx_hash", json!("0x12")),
		("state", json!({"type":"Array","value":[{"type":"Unknown","value":"1"}]})),
	] {
		let mut bad = encoded.clone();
		bad[field] = value;
		assert!(serde_json::from_value::<EventRecord>(bad).is_err(), "{field}");
	}
}

#[tokio::test]
async fn record_outcome_is_for_the_entire_log_and_survives_a_failed_page() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let notification = || account_notification(sample_contract(), "Transfer", account);
	let (a, b) = (H256::from_low_u64_be(7), H256::from_low_u64_be(8));
	let mut log = application_log(a, vec![notification()]);
	let mut fault = log.executions[0].clone();
	fault.vm_state = VmState::Fault;
	fault.notifications.clear();
	log.executions.push(fault);
	push_block_with_logs(&provider, 1, std::slice::from_ref(&log));
	let query = AccountEventQuery::new(account).block_range(1, 2).page_size(2);
	let mut cursor = query.cursor(&client).unwrap();
	assert!(cursor.next_page().await.is_err());
	assert_eq!(provider.take_requests().len(), 3);
	push_block_with_logs(&provider, 2, &[application_log(b, vec![notification()])]);
	let page = cursor.next_records().await.unwrap();
	assert_eq!(provider.take_requests().len(), 2);
	assert_eq!(page.len(), 2);
	assert_eq!(page[0].position(), (a, 0, 0));
	assert!(!page[0].log_successful);
	assert!(page[1].log_successful);
	assert_eq!(page[1].position(), (b, 0, 0));
	assert_eq!(query.records_from_log(1, &log).unwrap(), page[..1]);
	let successful = query.successful_only();
	assert!(successful.records_from_log(1, &log).unwrap().is_empty());
	assert_eq!(successful.execute_records(&client).await.unwrap(), page[1..]);
	log.executions[0].trigger = TriggerType::OnPersist;
	assert!(successful.records_from_log(1, &log).is_err());
	log.executions.clear();
	assert!(successful.records_from_log(1, &log).is_err());
	assert!(successful.records_from_log(1, &ApplicationLog::default()).is_err());
}

#[tokio::test]
async fn cursor_resumes_inside_executions_and_never_rescans_a_block() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let contract = sample_contract();
	let transfer = || account_notification(contract, "Transfer", account);
	let first = H256::from_low_u64_be(1);
	let second = H256::from_low_u64_be(2);
	let mut log = application_log(first, vec![transfer(), transfer(), transfer(), transfer()]);
	let mut execution = log.executions[0].clone();
	execution.notifications = vec![account_notification(contract, "Other", account), transfer()];
	log.executions.push(execution);
	push_block_with_logs(&provider, 9, &[log]);
	push_block_with_logs(&provider, 10, &[]);
	push_block_with_logs(&provider, 11, &[application_log(second, vec![transfer(), transfer()])]);

	let mut cursor = AccountEventQuery::new(account)
		.contract(contract)
		.event_name("Transfer")
		.block_range(9, 12)
		.offset(1)
		.page_size(2)
		.limit(5)
		.cursor(&client)
		.unwrap();
	assert!(provider.take_requests().is_empty());
	let mut received = Vec::new();
	for expected in [2, 2, 1, 0, 0] {
		let page = cursor.next_page().await.unwrap();
		assert_eq!(page.len(), expected);
		received.extend(
			page.into_iter()
				.map(|event| (event.block_index, event.tx_hash, event.notification_index)),
		);
	}
	assert_eq!(
		received,
		[(9, first, 1), (9, first, 2), (9, first, 3), (9, first, 1), (11, second, 0)]
	);
	let requests = provider.take_requests();
	assert_eq!(
		requests.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(),
		["getblock", "getapplicationlog", "getblock", "getblock", "getapplicationlog"]
	);
}

#[tokio::test]
async fn successful_only_checks_the_whole_log_before_filtering_and_pagination() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let contract = sample_contract();
	let transfer = || account_notification(contract, "Transfer", account);
	let first = H256::from_low_u64_be(1);
	let second = H256::from_low_u64_be(2);
	let third = H256::from_low_u64_be(3);
	let mut fault = application_log(first, vec![transfer()]);
	let mut last = fault.executions[0].clone();
	last.vm_state = neo3_vm::VmState::Fault;
	last.notifications.clear();
	fault.executions.push(last);
	let mut exception = application_log(second, vec![transfer()]);
	exception.executions[0].exception_message = Some("abort".into());
	let success = application_log(third, vec![transfer(), transfer()]);
	let accounts = AccountEventQuery::new(account).block_range(9, 9);
	let contracts = crate::neo_contract::ContractEventQuery::new(contract).block_range(9, 9);
	assert_eq!(accounts.collect_from_log(first, 9, &fault).len(), 1);
	assert_eq!(contracts.collect_from_log(first, 9, &fault).len(), 1);
	let accounts = accounts.successful_only().offset(1).limit(1);
	let contracts = contracts.successful_only().offset(1).limit(1);
	assert!(accounts.collect_from_log(first, 9, &fault).is_empty());
	assert!(contracts.collect_from_log(second, 9, &exception).is_empty());
	assert_eq!(accounts.collect_from_log(third, 9, &success).len(), 2);
	push_block_with_logs(&provider, 9, &[fault, exception, success]);
	for page in
		[accounts.execute(&client).await.unwrap(), contracts.execute(&client).await.unwrap()]
	{
		assert_eq!(page.len(), 1);
		assert_eq!((page[0].tx_hash, page[0].notification_index), (third, 1));
	}
}

#[tokio::test]
async fn cursor_retries_an_empty_execution_list_without_skipping_the_transaction() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H256::from_low_u64_be(42);
	let account = sample_account();
	provider.push_result("getblock", json!({"index":42,"merkleroot":hash,"tx":[{"hash":hash}]}));
	provider.push_result("getapplicationlog", json!({"txid":hash,"executions":[]}));
	let query = AccountEventQuery::new(account).block_range(42, 42);
	let mut cursor = query.cursor(&client).unwrap();
	let error = cursor.next_page().await.unwrap_err();
	assert!(error.to_string().contains(&format!("{hash:#x}")), "{error}");
	let transfer = account_notification(sample_contract(), "Transfer", account);
	provider.push_result(
		"getapplicationlog",
		serde_json::to_value(application_log(hash, vec![transfer])).unwrap(),
	);
	assert_eq!(cursor.next_page().await.unwrap()[0].tx_hash, hash);
	assert_eq!(provider.take_requests().len(), 3);
}

#[tokio::test]
async fn failed_page_preserves_matches_and_retries_only_the_failed_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let contract = sample_contract();
	let first = H256::from_low_u64_be(1);
	let second = H256::from_low_u64_be(2);
	let transfer = || account_notification(contract, "Transfer", account);
	// Unrelated transaction fields are not needed by the scanner.
	provider.push_result(
		"getblock",
		json!({"index":u32::MAX,"merkleroot":crate::neo_protocol::transaction_merkle_root([first,second].into_iter()).unwrap(), "tx":[{"hash":first},{"hash":second}]}),
	);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(first.0)]),
		serde_json::to_value(application_log(first, vec![transfer(), transfer()])).unwrap(),
	);
	let query = crate::neo_contract::ContractEventQuery::new(contract)
		.block_range(u32::MAX, u32::MAX)
		.offset(1)
		.page_size(2);
	assert_eq!(query.pagination_offset(), Some(1));
	assert_eq!(query.page_size_value(), Some(2));
	let mut cursor = query.cursor(&client).unwrap();
	assert!(cursor.next_page().await.is_err());
	assert_eq!(provider.take_requests().len(), 3);
	provider.push_result_with_params(
		"getapplicationlog",
		json!([hex::encode(second.0)]),
		serde_json::to_value(application_log(second, vec![transfer(), transfer()])).unwrap(),
	);
	let page = cursor.next_page().await.unwrap();
	assert_eq!(page.len(), 2);
	assert_eq!((page[0].tx_hash, page[0].notification_index), (first, 1));
	assert_eq!((page[1].tx_hash, page[1].notification_index), (second, 0));
	assert_eq!(cursor.next_page().await.unwrap()[0].notification_index, 1);
	assert!(cursor.next_page().await.unwrap().is_empty());
	assert_eq!(provider.take_requests().len(), 1);
	assert_eq!(query.execute(&client).await.unwrap(), page);
}

#[tokio::test]
async fn cancelling_a_pending_page_retries_the_same_block() {
	use crate::neo_clients::{JsonRpcProvider, ProviderError};
	use std::sync::atomic::{AtomicUsize, Ordering};

	#[derive(Debug)]
	struct PauseSecondBlock(MockProvider, AtomicUsize);

	#[async_trait::async_trait]
	impl JsonRpcProvider for PauseSecondBlock {
		type Error = ProviderError;
		async fn fetch<T, R>(&self, method: &str, params: T) -> Result<R, ProviderError>
		where
			T: std::fmt::Debug + serde::Serialize + Send + Sync,
			R: serde::de::DeserializeOwned + Send,
		{
			if method == "getblock" && self.1.fetch_add(1, Ordering::Relaxed) == 1 {
				return std::future::pending().await;
			}
			self.0.fetch(method, params).await
		}
	}

	let provider = MockProvider::new();
	let client = RpcClient::new(PauseSecondBlock(provider.clone(), AtomicUsize::new(0)));
	let account = sample_account();
	for index in 1..=2 {
		let event = account_notification(sample_contract(), "Transfer", account);
		push_block_with_logs(
			&provider,
			index,
			&[application_log(H256::from_low_u64_be(index.into()), vec![event])],
		);
	}
	let mut cursor = AccountEventQuery::new(account)
		.block_range(1, 2)
		.page_size(2)
		.cursor(&client)
		.unwrap();
	tokio::select! {
		biased;
		result = cursor.next_page() => panic!("second block should be pending: {result:?}"),
		() = std::future::ready(()) => {}
	}
	assert_eq!(provider.take_requests().len(), 2);
	let page = cursor.next_page().await.unwrap();
	assert_eq!(page.iter().map(|event| event.block_index).collect::<Vec<_>>(), [1, 2]);
	assert_eq!(provider.take_requests().len(), 2);
	assert!(cursor.next_page().await.unwrap().is_empty());
}

#[tokio::test]
async fn cursor_default_page_size_does_not_limit_execute() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = sample_account();
	let notification = account_notification(sample_contract(), "Transfer", account);
	push_block_with_logs(&provider, 1, &[application_log(H256::zero(), vec![notification; 101])]);
	let query = AccountEventQuery::new(account).block_range(1, 1);
	let all = query.execute(&client).await.unwrap();
	assert_eq!(all.len(), 101);
	let mut cursor = query.cursor(&client).unwrap();
	assert_eq!(cursor.next_page().await.unwrap(), all[..100]);
	assert_eq!(cursor.next_page().await.unwrap(), all[100..]);
	assert!(cursor.next_page().await.unwrap().is_empty());
	assert_eq!(provider.take_requests().len(), 4);
	let empty = crate::neo_contract::ContractEventQuery::new(sample_contract())
		.block_range(1, 1)
		.page_size(0);
	assert!(empty.cursor(&client).unwrap().next_page().await.unwrap().is_empty());
	assert!(empty.execute(&client).await.unwrap().is_empty());
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn execute_fast_delegates_with_identical_order_and_pagination() {
	let account = sample_account();
	let contract = sample_contract();
	let first_tx = H256::repeat_byte(0x61);
	let second_tx = H256::repeat_byte(0x62);
	let first_log = application_log(
		first_tx,
		vec![
			account_notification(contract, "Approval", account),
			account_notification(contract, "Transfer", account),
		],
	);
	let second_log =
		application_log(second_tx, vec![account_notification(contract, "Mint", account)]);
	let configured_provider = || {
		let provider = MockProvider::new();
		push_block_with_logs(&provider, 400, std::slice::from_ref(&first_log));
		push_block_with_logs(&provider, 401, std::slice::from_ref(&second_log));
		provider
	};
	let query = AccountEventQuery::new(account).block_range(400, 401).offset(1).page_size(2);

	let canonical_provider = configured_provider();
	let canonical_client = RpcClient::new(canonical_provider.clone());
	let canonical = query.execute(&canonical_client).await.unwrap();

	let compatibility_provider = configured_provider();
	let compatibility_client = RpcClient::new(compatibility_provider.clone());
	let compatibility = query.execute_fast(&compatibility_client).await.unwrap();

	assert_eq!(compatibility, canonical);
	assert_eq!(
		compatibility.iter().map(|event| event.event_name.as_str()).collect::<Vec<_>>(),
		vec!["Transfer", "Mint"]
	);
	assert_eq!(compatibility_provider.take_requests(), canonical_provider.take_requests());
}
