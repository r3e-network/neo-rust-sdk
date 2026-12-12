use crate::{
	crypto::KeyPair,
	neo_clients::{MockProvider, RpcClient},
	neo_config::TestConstants,
	neo_protocol::{Account, AccountTrait, ApplicationLog, NeoVersion, RawTransaction},
	prelude::{ContractParameter, ContractParameterExt, InvocationResult},
};
use lazy_static::lazy_static;
use primitive_types::H160;
use serde_json::{Value, json};
use std::{path::PathBuf, str::FromStr};

lazy_static! {
	/// Predefined test account derived from a fixed private key for use in mocks.
	pub static ref ACCOUNT1: Account = Account::from_key_pair(
		KeyPair::from_private_key(
			&hex::decode("e6e919577dd7b8e97805151c05ae07ff4f752654d6d8797597aca989c02c4cb3")
				.unwrap()
		)
		.unwrap(),
		None,
		None
	)
	.expect("Failed to create ACCOUNT1");
	/// Predefined test account derived from a fixed private key for use in mocks.
	pub static ref ACCOUNT2: Account = Account::from_key_pair(
		KeyPair::from_private_key(
			&hex::decode("b4b2b579cac270125259f08a5f414e9235817e7637b9a66cfeb3b77d90c8e7f9")
				.unwrap()
		)
		.unwrap(),
		None,
		None
	)
	.expect("Failed to create ACCOUNT2");
}

/// In-memory mock RPC client for tests.
///
/// Wraps a [`MockProvider`] and exposes helpers to push scripted responses and
/// build an [`RpcClient`] backed by them.
pub struct MockClient {
	provider: MockProvider,
}

/// A `getversion` response in the node's wire form, with default block timing and validity limits.
///
/// The node's `RpcVersion` requires `tcpport`, `nonce`, `useragent` and
/// `protocol`; tests that do not care about the node version use this.
#[must_use]
pub fn node_version_json() -> Value {
	json!({
		"tcpport": 0,
		"nonce": 0,
		"useragent": "",
		"protocol": {
			"network": 0,
			"validatorscount": 0,
			"msperblock": 15000,
			"maxvaliduntilblockincrement": 5760,
			"maxtraceableblocks": 0,
			"addressversion": 0,
			"maxtransactionsperblock": 0,
			"memorypoolmaxtransactions": 0,
			"initialgasdistribution": 0,
			"hardforks": [],
			"seedlist": [],
			"standbycommittee": []
		}
	})
}

impl MockClient {
	/// Create a new empty `MockClient` backed by a fresh [`MockProvider`].
	pub async fn new() -> Self {
		Self { provider: MockProvider::new() }
	}

	/// Queue a scripted result for `method_name` matching the given `params`.
	pub async fn mock_response(
		&mut self,
		method_name: &str,
		params: serde_json::Value,
		result: serde_json::Value,
	) {
		self.provider.push_result_with_params(method_name.to_string(), params, result);
	}

	/// Queue a scripted JSON-RPC error to be returned by the mock provider.
	pub async fn mock_response_error(&mut self, error: serde_json::Value) {
		let json_error: crate::neo_clients::JsonRpcError =
			serde_json::from_value(error).unwrap_or(crate::neo_clients::JsonRpcError {
				code: -32000,
				message: "mock error".to_string(),
				data: None,
			});
		self.provider.push_error_any(json_error);
	}

	/// Queue a scripted result for `method_name` that ignores request parameters.
	pub async fn mock_response_ignore_param(
		&mut self,
		method_name: &str,
		result: serde_json::Value,
	) -> &mut Self {
		self.provider.push_result(method_name.to_string(), result);
		self
	}

	/// Queue a response loaded from a fixture file, matching the given `params`.
	pub async fn mock_response_with_file(
		&mut self,
		method_name: &str,
		response_file: &str,
		params: serde_json::Value,
	) -> &mut Self {
		let response = load_jsonrpc_response(response_file).await;
		match response {
			JsonRpcFixture::Result(value) => {
				self.provider.push_result_with_partial_params(
					method_name.to_string(),
					params,
					value,
				);
			},
			JsonRpcFixture::Error(error) => {
				self.provider.push_error(method_name.to_string(), error);
			},
		}
		self
	}

	/// Queue a fixture-file response for `method_name` that ignores request parameters.
	pub async fn mock_response_with_file_ignore_param(
		&mut self,
		method_name: &str,
		response_file: &str,
	) -> &mut Self {
		let response = load_jsonrpc_response(response_file).await;
		match response {
			JsonRpcFixture::Result(value) => {
				self.provider.push_result(method_name.to_string(), value);
			},
			JsonRpcFixture::Error(error) => {
				self.provider.push_error(method_name.to_string(), error);
			},
		}
		self
	}

	/// Queue an `invokefunction` fixture for `balanceOf` on `account`.
	pub async fn mock_response_for_balance_of(
		&mut self,
		contract_hash: &str,
		account: &H160,
		response_file: &str,
	) -> &mut Self {
		let response = load_jsonrpc_response(response_file).await;
		// The expected parameter is derived from the canonical serializer so the
		// mock follows whatever wire form `ContractParameter` produces.
		let account_param = serde_json::to_value(ContractParameter::h160(account)).unwrap();
		let expected_params = json!([contract_hash, "balanceOf", [account_param]]);

		match response {
			JsonRpcFixture::Result(value) => {
				self.provider.push_result_with_partial_params(
					"invokefunction".to_string(),
					expected_params,
					value,
				);
			},
			JsonRpcFixture::Error(error) => {
				self.provider.push_error("invokefunction".to_string(), error);
			},
		}
		self
	}

	/// Queue the default set of responses used by the SDK's integration tests.
	pub async fn mock_default_responses(&mut self) -> &mut Self {
		self.mock_response_with_file_ignore_param(
			"invokescript",
			"invokescript_necessary_mock.json",
		)
		.await;
		self.mock_response_with_file(
			"invokefunction",
			"invokefunction_transfer_neo.json",
			json!([
				TestConstants::NEO_TOKEN_HASH,
				"transfer",
				vec![
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(
						&H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap(),
					),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
			]),
		)
		.await;
		self.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
			.await;
		self.mock_response_with_file_ignore_param(
			"calculatenetworkfee",
			"calculatenetworkfee.json",
		)
		.await;
		self.mock_response_ignore_param("getversion", node_version_json()).await;
		self
	}

	/// Queue an `invokescript` response returning `result`.
	pub async fn mock_invoke_script(&mut self, result: InvocationResult) -> &mut Self {
		self.mock_response_ignore_param("invokescript", serde_json::to_value(result).unwrap())
			.await;
		self
	}

	/// Configure the block count directly, including zero and boundary values.
	pub async fn mock_get_block_count(&mut self, block_count: u32) -> &mut Self {
		self.mock_response_ignore_param("getblockcount", json!(block_count)).await
	}

	/// Return the supplied transaction hash for a simulated broadcast.
	pub async fn mock_send_raw_transaction(&mut self, result: RawTransaction) -> &mut Self {
		self.mock_response_ignore_param("sendrawtransaction", json!(result)).await
	}

	/// Queue a `getversion` response returning `result`.
	pub async fn mock_get_version(&mut self, result: NeoVersion) -> &mut Self {
		self.mock_response_ignore_param("getversion", serde_json::to_value(result).unwrap())
			.await;
		self
	}

	/// Queue an `invokefunction` response returning `result`.
	pub async fn mock_invoke_function(&mut self, result: InvocationResult) -> &mut Self {
		self.mock_response_ignore_param("invokefunction", serde_json::to_value(result).unwrap())
			.await;
		self
	}

	/// Queue a `getapplicationlog` response returning `result`.
	pub async fn mock_get_application_log(&mut self, result: Option<ApplicationLog>) -> &mut Self {
		self.mock_response_ignore_param("getapplicationlog", serde_json::to_value(result).unwrap())
			.await;
		self
	}

	/// No-op mount step retained for API compatibility with file-based mock providers.
	pub async fn mount_mocks(&mut self) -> &mut Self {
		// In-memory provider does not require an explicit "mount" step.
		self
	}

	/// Build an [`RpcClient`] backed by this mock's provider.
	pub fn into_client(&self) -> RpcClient<MockProvider> {
		RpcClient::new(self.provider.clone())
	}
}

enum JsonRpcFixture {
	Result(Value),
	Error(crate::neo_clients::JsonRpcError),
}

async fn load_jsonrpc_response(response_file: &str) -> JsonRpcFixture {
	let mut response_file_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
	response_file_path.push("test_resources");
	response_file_path.push("responses");
	response_file_path.push(response_file);

	let response_body = tokio::fs::read_to_string(response_file_path)
		.await
		.unwrap_or_else(|e| panic!("Failed to read response file {response_file}: {e}"));

	let parsed: Value = serde_json::from_str(&response_body)
		.unwrap_or_else(|e| panic!("Failed to parse JSON response file {response_file}: {e}"));

	if let Some(error) = parsed.get("error") {
		let json_error: crate::neo_clients::JsonRpcError = serde_json::from_value(error.clone())
			.unwrap_or(crate::neo_clients::JsonRpcError {
				code: -32000,
				message: "mock error".to_string(),
				data: None,
			});
		return JsonRpcFixture::Error(json_error);
	}

	let Some(result) = parsed.get("result") else {
		panic!("Mock response file {response_file} missing 'result' or 'error' field");
	};

	JsonRpcFixture::Result(result.clone())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::APITrait;
	use primitive_types::H256;

	#[tokio::test]
	async fn custom_mock_values_are_not_replaced_by_file_fixtures() {
		let mut mock = MockClient::new().await;
		let client = mock.into_client();
		for count in [0, 37, u32::MAX] {
			mock.mock_get_block_count(count).await;
			assert_eq!(client.get_block_count().await.unwrap(), count);
		}
		for hash in [H256::zero(), H256::from_low_u64_be(1234)] {
			mock.mock_send_raw_transaction(RawTransaction::new(hash)).await;
			assert_eq!(client.send_raw_transaction_bytes(&[1, 2]).await.unwrap().hash, hash);
		}
	}
}
