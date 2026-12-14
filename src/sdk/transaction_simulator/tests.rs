use super::*;
use crate::neo_builder::{AccountSigner, GAS_TOKEN_HASH, TransactionSigner, WitnessScope};
use crate::neo_clients::{HttpProvider, MockClient, MockProvider, RpcClient};
use crate::neo_protocol::{Account, AccountTrait};
use crate::neo_types::{ContractParameterExt, InvokedContract};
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

/// A mock node answering script, network, block count and fee queries.
/// `invokefunction` is answered only when a result is given.
async fn mock_node(invokescript: Value, invokefunction: Option<Value>) -> Arc<Mutex<MockClient>> {
	let mock = Arc::new(Mutex::new(MockClient::new().await));
	let mut node = mock.lock().await;
	node.mock_response_ignore_param("invokescript", invokescript).await;
	node.mock_response_ignore_param("getversion", crate::neo_clients::node_version_json())
		.await;
	node.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
		.await;
	node.mock_response_with_file_ignore_param("calculatenetworkfee", "calculatenetworkfee.json")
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

#[tokio::test]
async fn simulation_rejects_duplicate_signers_and_oversized_scripts_locally() {
	let mut simulator = offline_simulator();
	let first = signer();
	let error = simulator
		.simulate_transaction(&[0x40], vec![first.clone(), first])
		.await
		.unwrap_err();
	assert!(matches!(error, NeoError::Transaction { .. }), "{error}");
	let oversized = vec![0; crate::config::NeoConstants::MAX_TRANSACTION_SCRIPT_SIZE as usize + 1];
	let error = simulator.simulate_transaction(&oversized, vec![signer()]).await.unwrap_err();
	assert!(matches!(error, NeoError::Transaction { .. }), "{error}");
}

// ---- A successful simulation reports the node's numbers -----------------

#[tokio::test]
async fn simulation_rejects_empty_chains_and_overflowing_expiry_before_pricing() {
	for count in [0, u32::MAX] {
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		mock.lock()
			.await
			.mock_response_ignore_param("getversion", crate::neo_clients::node_version_json())
			.await
			.mock_response_ignore_param("getblockcount", json!(count))
			.await;
		let simulator = simulator(&mock);
		let error = simulator.network_fee(&[1], &[signer()], None, 0).await.unwrap_err();
		assert!(error.to_string().contains("validity window"), "{error}");
	}
}

#[tokio::test]
async fn simulation_checks_network_before_evaluating_even_a_faulted_script() {
	let provider = MockProvider::new();
	provider.push_result("getversion", crate::neo_clients::node_version_json());
	provider.push_result(
		"invokescript",
		json!({"state":"FAULT","exception":"boom","gasconsumed":"3","stack":[]}),
	);
	let client = RpcClient::new(provider.clone()).with_expected_network_magic(42);
	let mut simulator = TransactionSimulator::new(Arc::new(client));
	let result = simulator.simulate_transaction(&[0x40], vec![signer()]).await;
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(methods, ["getversion"]);
	let err = result.unwrap_err();
	assert!(err.to_string().contains("node reported 0"), "{err}");
	assert!(!err.is_retryable());
}

#[tokio::test]
async fn simulation_quotes_the_actual_system_fee_and_node_expiry() {
	let provider = MockProvider::new();
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
	provider.push_result("getversion", version);
	provider.push_result("getblockcount", json!(100));
	provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":"3100","stack":[]}));
	provider.push_result("calculatenetworkfee", json!({"networkfee":"12"}));
	provider.push_result("invokefunction", integer_result("200000"));
	let mut simulator = TransactionSimulator::new(Arc::new(RpcClient::new(provider.clone())));
	let result = simulator.simulate_transaction(&[0x40], vec![signer()]).await.unwrap();
	let calls = provider.take_requests();
	let params = &calls.iter().find(|r| r.0 == "calculatenetworkfee").unwrap().1;
	let bytes = base64::engine::general_purpose::STANDARD
		.decode(params[0].as_str().unwrap())
		.unwrap();
	let tx = Transaction::<MockProvider>::from_bytes(&bytes).unwrap();
	assert_eq!((tx.sys_fee, tx.net_fee, tx.valid_until_block), (3100, 0, 111));
	assert_eq!(result.total_fee, Some(3112));
	assert_eq!(calls.iter().filter(|r| r.0 == "getversion").count(), 1);
}

#[tokio::test]
async fn simulation_rejects_a_combined_fee_that_cannot_be_signed() {
	let mock =
		mock_node(json!({"state":"HALT","gasconsumed":i64::MAX.to_string(),"stack":[]}), None)
			.await;
	let mut simulator = simulator(&mock);
	let result = simulator.simulate_transaction(&[0x40], vec![signer()]).await;
	assert!(result.unwrap_err().to_string().contains("total fee"));
}

#[tokio::test]
async fn simulation_reports_the_node_fees_and_state_changes() {
	let from = [0x11u8; 20];
	let to = [0x22u8; 20];
	let deployed = [0x33u8; 20];
	let mock =
		mock_node(halt_invocation(from, to, deployed), Some(integer_result("1000000000000"))).await;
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
async fn fee_coverage_only_queries_the_first_signer() {
	let provider = MockProvider::new();
	let simulator = TransactionSimulator::new(Arc::new(RpcClient::new(provider.clone())));
	provider.push_result("invokefunction", integer_result("1"));
	let signers = [signer(), signer()];
	let mut warnings = Vec::new();
	simulator.check_fee_coverage(&signers, 100, &mut warnings).await;
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 1);
	assert_eq!(requests[0].0, "invokefunction");
	assert_eq!(
		requests[0].1,
		json!([
			GAS_TOKEN_HASH.to_hex(),
			"balanceOf",
			[ContractParameter::h160(signers[0].get_signer_hash())],
			[]
		])
	);
	assert_eq!(warnings.len(), 1);
	assert!(warnings[0].message.contains("below the required"));
}

#[tokio::test]
async fn an_insufficient_fee_payer_balance_is_reported() {
	let mock =
		mock_node(halt_invocation([1; 20], [2; 20], [3; 20]), Some(integer_result("1"))).await;
	let mut simulator = simulator(&mock);

	let fee_payer = signer();
	let result = simulator
		.simulate_transaction(&[1, 2, 3], vec![fee_payer.clone()])
		.await
		.unwrap();

	assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
	assert_eq!(result.warnings[0].level, WarningLevel::Warning);
	assert!(result.warnings[0].message.contains(&format!(
		"Fee payer ({}) has 0.00000001 GAS, below the required {} GAS",
		fee_payer.get_signer_hash(),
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
async fn simulation_with_a_halt_exception_does_not_quote_fees() {
	let mut invocation = halt_invocation([1; 20], [2; 20], [3; 20]);
	invocation["exception"] = serde_json::json!("contradictory reply");
	let mock = mock_node(invocation, None).await;
	let mut simulator = simulator(&mock);
	let result = simulator.simulate_transaction(&[1, 2, 3], vec![signer()]).await.unwrap();
	assert!(!result.success);
	assert!(result.network_fee.is_none());
	assert_eq!(result.exception.as_deref(), Some("contradictory reply"));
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
	let info: Vec<_> = result.warnings.iter().filter(|w| w.level == WarningLevel::Info).collect();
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

#[test]
fn large_fee_margins_match_the_configured_percentage() {
	assert_eq!(TransactionSimulator::<MockProvider>::margin(u64::MAX, 100), u64::MAX);
	assert_eq!(TransactionSimulator::<MockProvider>::margin(u64::MAX, 25), u64::MAX.div_ceil(4));
}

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

#[tokio::test]
async fn fee_coverage_never_trusts_a_fault_or_an_ambiguous_balance() {
	let provider = MockProvider::new();
	let simulator = TransactionSimulator::new(Arc::new(RpcClient::new(provider.clone())));
	let valid = integer_result("1000000000000");
	let mut fault = valid.clone();
	fault["state"] = json!("FAULT");
	let mut ambiguous = valid.clone();
	ambiguous["stack"]
		.as_array_mut()
		.unwrap()
		.push(json!({"type":"Integer","value":"0"}));
	for response in [fault, ambiguous, integer_result("-1")] {
		provider.push_result("invokefunction", response.clone());
		let mut warnings = Vec::new();
		simulator.check_fee_coverage(&[signer()], 100, &mut warnings).await;
		assert!(warnings.iter().any(|w| w.message.contains("could not be verified")), "{response}");
	}
}

#[test]
fn symbols_require_a_single_valid_string_from_a_successful_call() {
	let text = StackItem::ByteString(b"GAS".to_vec());
	let mut fault = InvocationResult::default().with_stack(vec![text.clone()]);
	fault.exception = Some("fault".into());
	for response in [
		fault,
		InvocationResult::default().with_stack(vec![text.clone(), text]),
		InvocationResult::default().with_stack(vec![StackItem::Integer(3)]),
		InvocationResult::default().with_stack(vec![StackItem::ByteString(vec![0xff])]),
		InvocationResult::default().with_stack(vec![StackItem::Buffer(b"G AS".to_vec())]),
	] {
		assert!(
			TransactionSimulator::<HttpProvider>::extract_token_symbol(
				&response,
				&ScriptHash::zero()
			)
			.is_err()
		);
	}
}

#[tokio::test]
async fn unavailable_symbols_are_queried_once_per_token_and_retried_next_time() {
	let provider = MockProvider::new();
	let mut simulator = TransactionSimulator::new(Arc::new(RpcClient::new(provider.clone())));
	let mut invocation: InvocationResult =
		serde_json::from_value(halt_invocation([1; 20], [2; 20], [3; 20])).unwrap();
	let copy = invocation.notifications[0].clone();
	invocation.result.notifications.push(copy);
	let transfers = simulator.parse_transfers(&invocation).await;
	assert_eq!(transfers.len(), 2);
	assert_eq!(transfers[0].symbol, GAS_TOKEN_HASH.to_hex());
	assert_eq!(provider.take_requests().len(), 1);
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","gasconsumed":"1","stack":[{"type":"ByteString","value":"R0FT"}]}),
	);
	let transfers = simulator.parse_transfers(&invocation).await;
	assert!(transfers.iter().all(|transfer| transfer.symbol == "GAS"));
	assert_eq!(provider.take_requests().len(), 1);
}

#[tokio::test]
async fn invalid_transfer_amounts_do_not_invert_balance_deltas_or_request_symbols() {
	let provider = MockProvider::new();
	let mut simulator = TransactionSimulator::new(Arc::new(RpcClient::new(provider.clone())));
	let mut invocation: InvocationResult =
		serde_json::from_value(halt_invocation([1; 20], [2; 20], [3; 20])).unwrap();
	for amount in
		[StackItem::Integer(-1), StackItem::Boolean(true), StackItem::BigInteger(vec![1; 33])]
	{
		let StackItem::Array(fields) = &mut invocation.notifications[0].state else { panic!() };
		fields[2] = amount;
		assert!(simulator.parse_transfers(&invocation).await.is_empty());
	}
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn zero_cache_duration_does_not_store_simulations() {
	let mock = mock_node(
		halt_invocation([1; 20], [2; 20], [3; 20]),
		Some(integer_result("1000000000000")),
	)
	.await;
	let mut simulator = simulator(&mock);
	simulator.cache_ttl = Duration::ZERO;
	simulator.simulate_transaction(&[1], vec![signer()]).await.unwrap();
	assert!(simulator.cache.is_empty());
}

#[test]
fn test_extract_token_symbol_reads_single_stack_item() {
	let result =
		InvocationResult::default().with_stack(vec![StackItem::ByteString(b"GAS".to_vec())]);

	let symbol =
		TransactionSimulator::<HttpProvider>::extract_token_symbol(&result, &ScriptHash::zero())
			.unwrap();
	assert_eq!(symbol, "GAS");
}

#[test]
fn test_extract_token_symbol_rejects_non_string_items() {
	let result = InvocationResult::default().with_stack(vec![StackItem::Map(vec![])]);

	let err =
		TransactionSimulator::<HttpProvider>::extract_token_symbol(&result, &ScriptHash::zero())
			.unwrap_err();
	match err {
		NeoError::Contract { message, .. } => {
			assert!(message.contains("symbol must return text"));
		},
		other => panic!("expected contract error, got {other:?}"),
	}
}

#[tokio::test]
async fn simulation_cache_keys_cover_witness_bytes_and_ignore_wallet_labels() {
	use crate::neo_builder::VerificationScript;
	let mock = mock_node(
		halt_invocation([1; 20], [2; 20], [3; 20]),
		Some(integer_result("1000000000000")),
	)
	.await;
	let mut simulator = simulator(&mock);
	let mut account = Account::create().unwrap();
	let call = |a: &Account| vec![AccountSigner::called_by_entry(a).unwrap().into()];
	account.verification_script = Some(VerificationScript::from(vec![1]));
	simulator.simulate_transaction(&[1], call(&account)).await.unwrap();
	assert!(count_requests(&simulator.client) > 0);
	account.verification_script = Some(VerificationScript::from(vec![2]));
	simulator.simulate_transaction(&[1], call(&account)).await.unwrap();
	assert!(count_requests(&simulator.client) > 0, "different witness script must be repriced");
	account.label = Some("renamed".into());
	simulator.simulate_transaction(&[1], call(&account)).await.unwrap();
	assert_eq!(count_requests(&simulator.client), 0, "labels do not change the transaction");
}

#[test]
fn test_cache_key_covers_signers() {
	let signer_a = Signer::TransactionSigner(
		TransactionSigner::new(ScriptHash::zero(), WitnessScope::CALLED_BY_ENTRY).unwrap(),
	);
	let signer_b = Signer::TransactionSigner(
		TransactionSigner::new(ScriptHash::zero(), WitnessScope::GLOBAL).unwrap(),
	);

	let key = |signer: &Signer| {
		TransactionSimulator::<HttpProvider>::prepare_cache_entry(
			&[0, 1],
			std::slice::from_ref(signer),
		)
		.unwrap()
		.0
	};
	assert_eq!(key(&signer_a), key(&signer_a));
	assert_ne!(key(&signer_a), key(&signer_b));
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
		.parse_transfer_notification(&notification, &mut HashMap::new())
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

	assert!(
		simulator
			.parse_transfer_notification(&notification, &mut HashMap::new())
			.await
			.is_none()
	);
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
	let deployed: [u8; 20] = std::array::from_fn(|i| i as u8);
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
		Notification {
			contract: management,
			event_name: "Deploy".to_string(),
			state: StackItem::Array(vec![StackItem::BigInteger(vec![0x11; 20])]),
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
	let diagnostics = Diagnostics { invoked_contracts: Some(node), storage_changes: Vec::new() };

	let counts = count_contract_calls(&diagnostics);

	assert_eq!(counts[&ScriptHash::zero()], DEPTH + 1);
}

#[test]
fn simulation_result_survives_a_serde_roundtrip() {
	let result = SimulationResult {
		success: true,
		vm_state: neo3_vm::VmState::Halt,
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
		notifications: vec![Notification {
			contract: UInt160::zero(),
			event_name: "Report".into(),
			state: StackItem::Integer(9007199254740993),
		}],
		return_values: vec![StackItem::Integer(9007199254740993)],
		warnings: vec![],
		suggestions: vec![],
	};

	let parsed: SimulationResult =
		serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();

	assert_eq!(parsed.notifications, result.notifications);
	assert_eq!(parsed.return_values, result.return_values);
	let mut saved = serde_json::to_value(&result).unwrap();
	saved["notifications"][0]["state"]["value"] = json!(9007199254740993u64);
	let exact: SimulationResult = serde_json::from_value(saved.clone()).unwrap();
	assert_eq!(exact.notifications, result.notifications);
	let mut invalid = saved.clone();
	invalid["return_values"][0]["value"] = json!(1.75);
	assert!(serde_json::from_value::<SimulationResult>(invalid).is_err());
	saved["notifications"][0]["state"]["value"] = json!(1.75);
	assert!(serde_json::from_value::<SimulationResult>(saved).is_err());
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
