//! `GasEstimator` against a mock node: the request it sends, the figures it
//! returns and the answers it refuses.
#![cfg(feature = "mock")]

use base64::Engine;
use hex_literal::hex;
use neo3::neo_builder::{
	AccountSigner, CallFlags, GasEstimator, ScriptBuilder, ScriptBuilderExt, Signer,
	TransactionError, uint160_from_script_hash,
};
use neo3::neo_clients::{MockProvider, RpcClient};
use neo3::neo_protocol::{Account, AccountTrait};
use neo3::neo_types::{ContractParameter, ContractParameterExt, OpCode};
use num_bigint::BigInt;
use primitive_types::H160;
use serde_json::{Value, json};

/// A WIF-held account; its key is only used to derive the signer's script hash.
const SIGNER_WIF: &str = "L1QqQJnpBwbsPGAuutuzPTac8piqvbR1HRjrY5qHup48TBCBFe4g";

/// NEP-17 `transfer(from, to, amount, data)` on the NEO token, built by the
/// production script builder.
fn transfer_script() -> Vec<u8> {
	let neo_token = H160::from(hex!("ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5"));
	let from = H160::from_low_u64_be(1);
	let to = H160::from_low_u64_be(2);
	let mut builder = ScriptBuilder::new();
	builder
		.contract_call(
			&neo_token,
			"transfer",
			&[
				ContractParameter::h160(&from),
				ContractParameter::h160(&to),
				ContractParameter::integer(100_000_000.into()),
				ContractParameter::any(),
			],
			Some(CallFlags::ALL),
		)
		.expect("a NEP-17 transfer call is a valid script")
		.to_bytes()
		.to_vec()
}

fn signer() -> Signer {
	let account =
		<Account as AccountTrait>::from_wif(SIGNER_WIF).expect("SIGNER_WIF is a valid WIF");
	AccountSigner::called_by_entry(&account)
		.expect("an account with a key pair is a valid signer")
		.into()
}

/// The signer account's hash in the form the node writes it.
fn signer_account_text() -> String {
	let account =
		<Account as AccountTrait>::from_wif(SIGNER_WIF).expect("SIGNER_WIF is a valid WIF");
	uint160_from_script_hash(&account.get_script_hash()).to_string()
}

fn client(provider: &MockProvider) -> RpcClient<MockProvider> {
	RpcClient::new(provider.clone())
}

/// An `invokescript` answer that halted and consumed `gas_consumed`.
fn halted(gas_consumed: &str) -> Value {
	json!({
		"script": "",
		"state": "HALT",
		"gasconsumed": gas_consumed,
		"exception": null,
		"notifications": [],
		"diagnostics": null,
		"stack": [],
		"tx": null,
		"pendingsignature": null,
		"session": null
	})
}

fn faulted(exception: &str) -> Value {
	let mut result = halted("0.00000100");
	result["state"] = json!("FAULT");
	result["exception"] = json!(exception);
	result
}

fn base64(script: &[u8]) -> String {
	base64::engine::general_purpose::STANDARD.encode(script)
}

#[tokio::test]
async fn a_transfer_is_quoted_in_base_units_and_sent_with_its_signer() {
	let provider = MockProvider::new();
	// A C# node reports decimal GAS text.
	provider.push_result("invokescript", halted("0.0007500"));

	let script = transfer_script();
	let gas = GasEstimator::estimate_gas_realtime(&client(&provider), &script, vec![signer()])
		.await
		.expect("a halted invocation is an estimate");

	assert_eq!(gas, 75_000);

	// The node received the script and the signer the estimate is valid for.
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 1);
	let (method, params) = &requests[0];
	assert_eq!(method, "invokescript");
	let params = params.as_array().expect("invokescript params are an array");
	assert_eq!(
		base64::engine::general_purpose::STANDARD
			.decode(params[0].as_str().expect("the script is Base64 text"))
			.unwrap(),
		script
	);
	let signers = params[1].as_array().expect("the signers are an array");
	assert_eq!(signers.len(), 1);
	assert_eq!(signers[0]["account"], json!(signer_account_text()));
	assert_eq!(signers[0]["scopes"], json!("CalledByEntry"));
}

#[tokio::test]
async fn integer_and_decimal_gasconsumed_quote_the_same_gas() {
	let rust_node = MockProvider::new();
	rust_node.push_result("invokescript", halted("984030"));
	let csharp_node = MockProvider::new();
	csharp_node.push_result("invokescript", halted("0.0098403"));

	let script = transfer_script();
	let signers = vec![signer()];
	let from_rust_node =
		GasEstimator::estimate_gas_realtime(&client(&rust_node), &script, signers.clone())
			.await
			.unwrap();
	let from_csharp_node =
		GasEstimator::estimate_gas_realtime(&client(&csharp_node), &script, signers)
			.await
			.unwrap();

	assert_eq!(from_rust_node, 984_030);
	assert_eq!(from_csharp_node, 984_030);
}

#[tokio::test]
async fn a_faulted_script_is_an_error_naming_the_exception() {
	let provider = MockProvider::new();
	provider.push_result("invokescript", faulted("Insufficient funds"));

	let result =
		GasEstimator::estimate_gas_realtime(&client(&provider), &transfer_script(), vec![signer()])
			.await;

	match result {
		Err(TransactionError::TransactionConfiguration(message)) => {
			assert!(message.contains("Insufficient funds"), "{message}");
		},
		other => panic!("a faulted script must not be estimated, got {other:?}"),
	}
}

#[tokio::test]
async fn an_unparseable_gasconsumed_is_an_error() {
	let provider = MockProvider::new();
	provider.push_result("invokescript", halted("about a million"));

	let result =
		GasEstimator::estimate_gas_realtime(&client(&provider), &transfer_script(), vec![signer()])
			.await;

	assert!(
		matches!(result, Err(TransactionError::IllegalState(_))),
		"unparseable gas must be refused, got {result:?}"
	);
}

#[tokio::test]
async fn the_margin_is_a_share_of_the_quoted_gas() {
	let provider = MockProvider::new();
	provider.push_result("invokescript", halted("0.0007500"));
	let client = client(&provider);
	let script = transfer_script();
	let signers = vec![signer()];

	let quoted = GasEstimator::estimate_gas_realtime(&client, &script, signers.clone())
		.await
		.unwrap();
	let with_margin = GasEstimator::estimate_gas_with_margin(&client, &script, signers.clone(), 10)
		.await
		.unwrap();
	let without_margin = GasEstimator::estimate_gas_with_margin(&client, &script, signers, 0)
		.await
		.unwrap();

	assert_eq!(quoted, 75_000);
	assert_eq!(with_margin, 82_500);
	assert_eq!(without_margin, 75_000);
	assert_eq!(provider.take_requests().len(), 3);
}

#[tokio::test]
async fn the_margin_truncates_and_is_taken_from_the_quote() {
	let provider = MockProvider::new();
	provider.push_result("invokescript", halted("33"));

	let gas = GasEstimator::estimate_gas_with_margin(
		&client(&provider),
		&transfer_script(),
		vec![signer()],
		10,
	)
	.await
	.unwrap();

	// 10% of 33 base units is 3, not 3.3.
	assert_eq!(gas, 36);
}

#[tokio::test]
async fn a_batch_keeps_the_order_of_its_scripts() {
	let provider = MockProvider::new();
	let scripts = [
		ScriptBuilder::new()
			.push_integer(BigInt::from(1))
			.push_integer(BigInt::from(2))
			.op_code(&[OpCode::ADD])
			.to_bytes()
			.to_vec(),
		ScriptBuilder::new()
			.push_data(b"Hello".to_vec())
			.op_code(&[OpCode::SIZE])
			.to_bytes()
			.to_vec(),
		ScriptBuilder::new()
			.push_integer(BigInt::from(100))
			.push_integer(BigInt::from(50))
			.op_code(&[OpCode::SUB])
			.to_bytes()
			.to_vec(),
	];
	// The node answers by script, out of the order they are sent.
	provider.push_result_with_params(
		"invokescript",
		json!([base64(&scripts[2]), []]),
		halted("0.00000300"),
	);
	provider.push_result_with_params(
		"invokescript",
		json!([base64(&scripts[0]), []]),
		halted("0.00000100"),
	);
	provider.push_result_with_params(
		"invokescript",
		json!([base64(&scripts[1]), []]),
		halted("0.00000200"),
	);

	let estimates = GasEstimator::batch_estimate_gas(
		&client(&provider),
		vec![(&scripts[0], vec![]), (&scripts[1], vec![]), (&scripts[2], vec![])],
	)
	.await
	.unwrap();

	assert_eq!(estimates, vec![100, 200, 300]);
	assert_eq!(provider.take_requests().len(), 3);
}

#[tokio::test]
async fn a_batch_with_a_faulting_script_is_an_error() {
	let provider = MockProvider::new();
	let good = transfer_script();
	let bad = ScriptBuilder::new().op_code(&[OpCode::ABORT]).to_bytes().to_vec();
	provider.push_result_with_params(
		"invokescript",
		json!([base64(&good), []]),
		halted("0.00000100"),
	);
	provider.push_result_with_params("invokescript", json!([base64(&bad), []]), faulted("Aborted"));

	let result =
		GasEstimator::batch_estimate_gas(&client(&provider), vec![(&good, vec![]), (&bad, vec![])])
			.await;

	assert!(
		matches!(result, Err(TransactionError::TransactionConfiguration(_))),
		"one faulting script fails the batch, got {result:?}"
	);
}
