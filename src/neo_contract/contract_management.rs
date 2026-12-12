use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::{
	ContractIdentifiers,
	neo_builder::TransactionBuilder,
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, NeoIterator, SmartContractTrait, checked_vm_integer},
	neo_types::{
		ContractParameter, ContractParameterExt, ContractState, NefFile, ScriptHash, StackItem,
		StackValueExt,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

/// A struct representing contract management functionalities
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractManagement<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> ContractManagement<'a, P> {
	pub const NAME: &'static str = "ContractManagement";

	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME), provider }
	}

	/// Creates a ContractManagement with an explicit script hash (for non-native usage).
	pub fn with_script_hash(script_hash: H160, provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash, provider }
	}

	pub async fn get_minimum_deployment_fee(&self) -> Result<u64, ContractError> {
		crate::neo_contract::token_integer(self, "getMinimumDeploymentFee", vec![]).await
	}

	pub async fn set_minimum_deployment_fee(
		&self,
		fee: u64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function(
			"setMinimumDeploymentFee",
			vec![ContractParameter::integer(fee.into())],
		)
		.await
	}

	pub async fn get_contract(&self, hash: H160) -> Result<ContractState, ContractError> {
		let provider = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet("Provider is required for ContractManagement".to_string())
		})?;
		Ok(provider.get_contract_state(hash).await?)
	}

	pub async fn get_contract_by_id(&self, id: i32) -> Result<ContractState, ContractError> {
		let provider = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet("Provider is required for ContractManagement".into())
		})?;
		Ok(provider.get_contract_state_by_id(i64::from(id)).await?)
	}

	pub async fn get_contract_hash_by_id(&self, id: i32) -> Result<ScriptHash, ContractError> {
		let item = self
			.call_function_returning_item(
				"getContractById",
				vec![ContractParameter::integer(id.into())],
			)
			.await?;
		let fields = item
			.as_array_ref()
			.ok_or_else(|| ContractError::UnexpectedReturnType("Array or Struct".to_string()))?;
		if !matches!(fields.first(),Some(StackItem::Integer(actual)) if *actual==i64::from(id)) {
			return Err(ContractError::InvalidResponse(format!("Expected contract ID {id}")));
		}
		let hash_item = fields.get(2).ok_or_else(|| {
			ContractError::InvalidResponse(
				"ContractState stack item missing hash field at index 2".to_string(),
			)
		})?;
		hash_item.as_hash160().ok_or_else(|| {
			ContractError::InvalidScriptHash(
				"ContractState hash field at index 2 is not a valid Hash160".to_string(),
			)
		})
	}

	/// Read exactly one contract mapping, retaining the original single-row API.
	/// For zero or multiple deployed contracts use [Self::get_contract_hashes_iterator].
	pub async fn get_contract_hashes(&self) -> Result<ContractIdentifiers, ContractError> {
		let mut rows = self.get_contract_hashes_up_to(2, 2).await?;
		if rows.len() != 1 {
			return Err(ContractError::InvalidResponse(
				"Expected exactly one contract. Use get_contract_hashes_iterator for a collection"
					.into(),
			));
		}
		Ok(rows.remove(0))
	}

	fn decode_identifier(item: StackItem) -> Result<ContractIdentifiers, ContractError> {
		ContractState::contract_identifiers(&item)
			.map_err(|e| ContractError::InvalidResponse(e.into()))
	}

	/// Open the native iterator over non-native contract IDs and script hashes.
	///
	/// Use [NeoIterator::collect_up_to] for a bounded read and automatic
	/// cleanup. Use [Self::get_contract_hashes_expanded] for a node that
	/// provides neither sessions nor inline iterator values.
	pub async fn get_contract_hashes_iterator(
		&self,
	) -> Result<NeoIterator<'_, ContractIdentifiers, P>, ContractError> {
		let provider = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet("Provider is required for contract enumeration".into())
		})?;
		let mut output = self.call_invoke_function("getContractHashes", vec![], vec![]).await?;
		let validation = self.throw_if_fault_state(&output);
		let mapper = Arc::new(Self::decode_identifier);
		// A custom contract can return a single pair directly.
		if validation.is_ok()
			&& matches!(output.stack.as_slice(), [StackItem::Array(_) | StackItem::Struct(_)])
		{
			provider.close_invocation_session(&mut output).await?;
			return Ok(NeoIterator::inline(
				crate::neo_types::IteratorExpansion {
					values: output.result.stack,
					truncated: false,
				},
				mapper,
			));
		}
		NeoIterator::from_invocation(output, validation, mapper, provider).await
	}

	/// Read a bounded prefix of non-native contracts, closing any session.
	///
	/// Some nodes omit the entire values array for an empty iterator. A bare
	/// interop object is ambiguous, so retry this read with one bounded VM
	/// script. No traversal failures or partial batches are retried.
	pub async fn get_contract_hashes_up_to(
		&self,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<ContractIdentifiers>, ContractError> {
		super::iterator::collect_read_only_prefix(
			limit,
			batch_size,
			self.get_contract_hashes_iterator(),
			async |n| self.get_contract_hashes_expanded(n).await,
		)
		.await
	}

	/// Fetch at most `max_items` non-native mappings in one VM invocation.
	/// A zero limit skips the RPC. The node's gas and stack limits still apply.
	pub async fn get_contract_hashes_expanded(
		&self,
		max_items: usize,
	) -> Result<Vec<ContractIdentifiers>, ContractError> {
		self.call_function_and_unwrap_iterator(
			"getContractHashes",
			vec![],
			max_items,
			Self::decode_identifier,
		)
		.await
	}

	/// Gets the ID of the contract with the specified hash.
	///
	/// Returns `None` if the contract does not exist. This is an optimized
	/// alternative to [`Self::get_contract`] when only the ID is needed, since
	/// the node skips the full contract state deserialization.
	///
	/// Available since Neo v3.11.2 (`getContractId`).
	pub async fn get_contract_id(&self, hash: H160) -> Result<Option<i32>, ContractError> {
		let item = self
			.call_function_returning_item("getContractId", vec![ContractParameter::h160(&hash)])
			.await?;
		if matches!(item, StackItem::Null) {
			return Ok(None);
		}
		let id = crate::neo_contract::decode_vm_integer(&item, "getContractId")?;
		checked_vm_integer(id, "contract id").map(Some)
	}

	pub async fn has_method(
		&self,
		hash: H160,
		method: &str,
		params: usize,
	) -> Result<bool, ContractError> {
		self.call_function_returning_bool(
			"hasMethod",
			vec![
				ContractParameter::h160(&hash),
				ContractParameter::string(method.into()),
				ContractParameter::integer(params.into()),
			],
		)
		.await
	}

	/// Rejects malformed NEF files and stale checksums before building the script.
	/// After intentionally editing a file, call [NefFile::update_checksum] first.
	pub async fn deploy(
		&self,
		nef: &NefFile,
		manifest: &[u8],
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let params = vec![
			ContractParameter::try_from_nef_file(nef)
				.map_err(|err| ContractError::InvalidArgError(format!("Invalid NEF: {err}")))?,
			ContractParameter::byte_array(manifest.to_vec()),
			data.unwrap_or_else(ContractParameter::any),
		];
		self.invoke_function("deploy", params).await
	}

	/// Rejects malformed NEF files and stale checksums before building the script.
	/// After intentionally editing a file, call [NefFile::update_checksum] first.
	pub async fn update(
		&self,
		nef: &NefFile,
		manifest: &[u8],
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let params = vec![
			ContractParameter::try_from_nef_file(nef)
				.map_err(|err| ContractError::InvalidArgError(format!("Invalid NEF: {err}")))?,
			ContractParameter::byte_array(manifest.to_vec()),
			data.unwrap_or_else(ContractParameter::any),
		];
		self.invoke_function("update", params).await
	}

	pub async fn destroy(&self) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function("destroy", vec![]).await
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for ContractManagement<'a, P> {
	type P = P;

	fn script_hash(&self) -> H160 {
		self.script_hash
	}

	fn set_script_hash(&mut self, script_hash: H160) {
		self.script_hash = script_hash;
	}

	fn provider(&self) -> Option<&RpcClient<P>> {
		self.provider
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::MockProvider;
	use crate::neo_types::Base64Encode;
	use serde_json::json;

	fn pair(id: i32) -> StackItem {
		StackItem::Struct(vec![
			StackItem::ByteString(id.to_be_bytes().to_vec()),
			StackItem::ByteString((0..20).collect()),
		])
	}

	#[tokio::test]
	async fn unexpected_sessions_are_closed_before_returning_scalar_values_or_faults() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = ContractManagement::new(Some(&client));
		for (state, closed) in [("HALT", true), ("FAULT", false)] {
			provider.push_result(
				"invokefunction",
				json!({"state":state,"session":"s","stack":[StackItem::Integer(123)]}),
			);
			provider.push_result("terminatesession", json!(closed));
			let result = contract.get_minimum_deployment_fee().await;
			if state == "HALT" {
				assert_eq!(result.unwrap(), 123)
			} else {
				assert!(matches!(result, Err(ContractError::InvocationFailed(_))))
			}
			let calls = provider.take_requests();
			assert_eq!(calls.len(), 2);
			assert_eq!(calls[1], ("terminatesession".into(), json!(["s"])));
		}
	}

	#[tokio::test]
	async fn ambiguous_empty_iterator_is_verified_with_a_bounded_script() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = ContractManagement::new(Some(&client));
		assert!(contract.get_contract_hashes_up_to(1, 0).await.is_err());
		assert!(contract.get_contract_hashes_up_to(0, 1).await.unwrap().is_empty());
		assert!(provider.take_requests().is_empty());
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"InteropInterface"}]}),
		);
		for values in [vec![], vec![pair(7)]] {
			let count = values.len();
			provider.push_result(
				"invokescript",
				json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Array(values)]}),
			);
			let rows = contract.get_contract_hashes_up_to(1, 1).await.unwrap();
			assert_eq!(rows.len(), count);
			let requests = provider.take_requests();
			assert_eq!(requests.len(), 2);
			assert_eq!(requests[0].0, "invokefunction");
			assert_eq!(requests[1].0, "invokescript");
		}
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"it"}]}),
		);
		provider.push_result("terminatesession", json!(true));
		assert!(contract.get_contract_hashes_up_to(1, 1).await.is_err());
		assert!(provider.take_requests().iter().all(|(method, _)| method != "invokescript"));
	}

	#[tokio::test]
	async fn contract_enumeration_handles_inline_truncation_and_vm_limits() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = ContractManagement::new(Some(&client));
		assert!(contract.get_contract_hashes_expanded(0).await.unwrap().is_empty());
		assert!(provider.take_requests().is_empty());
		provider.push_result("invokefunction",json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[pair(5)],"truncated":true}]}));
		let iter = contract.get_contract_hashes_iterator().await.unwrap();
		assert!(matches!(iter.collect_all(3).await, Err(ContractError::IteratorTruncated)));
		assert_eq!(provider.take_requests().len(), 1);
		for stack in [
			json!([[pair(1)]]),
			json!([StackItem::Array(vec![pair(1), pair(2)])]),
			json!([StackItem::Array(vec![pair(1)]), StackItem::Integer(3)]),
		] {
			provider.push_result(
				"invokescript",
				json!({"state":"HALT","gasconsumed":"1","session":"s","stack":stack}),
			);
			provider.push_result("terminatesession", json!(true));
			assert!(contract.get_contract_hashes_expanded(1).await.is_err());
			assert_eq!(provider.take_requests().len(), 2);
		}
	}
	#[tokio::test]
	async fn single_contract_hash_is_read_from_an_inline_iterator() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = ContractManagement::new(Some(&client));
		for item in
			[json!(pair(0x123456)), json!({"type":"InteropInterface","iterator":[pair(0x123456)]})]
		{
			provider.push_result("invokefunction", json!({"state":"HALT","stack":[item]}));
			let value = contract.get_contract_hashes().await.unwrap();
			assert_eq!(value.id, 0x123456);
			assert!(value.hash.as_bytes().iter().copied().eq((0..20).rev()));
		}
	}

	#[tokio::test]
	async fn multiple_contract_hashes_are_not_silently_reduced_to_one() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = ContractManagement::new(Some(&client));
		provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"it","iterator":[pair(1),pair(2)]}]}));
		provider.push_result("terminatesession", json!(true));
		let err = contract.get_contract_hashes().await.unwrap_err();
		let requests = provider.take_requests();
		assert_eq!(requests.back().unwrap(), &("terminatesession".into(), json!(["s"])));
		assert!(err.to_string().contains("get_contract_hashes_iterator"));
	}

	#[tokio::test]
	async fn deployment_and_update_reject_invalid_nef_without_repairing_it() {
		let management = ContractManagement::<MockProvider>::new(None);
		let mut stale = NefFile::new("test".into(), vec![0x11, 0x40]);
		stale.checksum ^= 1;
		let empty = NefFile::new("test".into(), Vec::new());
		for nef in [&stale, &empty] {
			for result in [
				management.deploy(nef, b"{}", None).await,
				management.update(nef, b"{}", None).await,
			] {
				assert!(
					matches!(result, Err(ContractError::InvalidArgError(message)) if message.contains("NEF"))
				);
			}
		}
		stale.update_checksum();
		assert!(management.deploy(&stale, b"{}", None).await.is_ok());
		assert!(management.update(&stale, b"{}", None).await.is_ok());
	}

	#[tokio::test]
	async fn lookup_by_id_uses_one_request_and_rejects_an_unrelated_contract() {
		let provider = MockProvider::new();
		let response = json!({"id":-5,"hash":"0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5","nef":{},"manifest":{"name":"NeoToken","abi":{"methods":[],"events":[]}}});
		provider.push_result_with_params("getcontractstate", json!([-5]), response.clone());
		let client = RpcClient::new(provider.clone());
		let cm = ContractManagement::new(Some(&client));
		assert_eq!(cm.get_contract_by_id(-5).await.unwrap().id, -5);
		assert_eq!(provider.take_requests().len(), 1);
		provider.push_result("getcontractstate", response);
		assert!(cm.get_contract_by_id(-6).await.is_err());
		provider.take_requests();
		assert!(client.get_contract_state_by_id(i64::MAX).await.is_err());
		assert!(provider.take_requests().is_empty());
		provider.push_result("invokefunction",json!({"state":"HALT","script":"", "gasconsumed":"0","stack":[{"type":"Struct","value":[{"type":"Integer","value":"2"},{"type":"Integer","value":"0"},{"type":"ByteString","value":vec![5u8;20].to_base64()}]}]}));
		assert!(matches!(
			cm.get_contract_hash_by_id(1).await,
			Err(ContractError::InvalidResponse(_))
		));
	}

	#[tokio::test]
	async fn get_contract_hash_by_id_decodes_contract_state_element_2() {
		let expected = ScriptHash::repeat_byte(0xab);
		let mut le_bytes = expected.as_bytes().to_vec();
		le_bytes.reverse();

		let provider = MockProvider::new();
		provider.push_result(
			"invokefunction",
			json!({
				"script": "",
				"state": "HALT",
				"gasconsumed": "100000",
				"stack": [{
					"type": "Array",
					"value": [
						{ "type": "Integer", "value": "1" },
						{ "type": "Integer", "value": "0" },
						{ "type": "ByteString", "value": le_bytes.to_base64() },
						{ "type": "ByteString", "value": "" },
						{ "type": "ByteString", "value": "" }
					]
				}]
			}),
		);
		let client = RpcClient::new(provider);
		let cm = ContractManagement::new(Some(&client));
		let hash = cm.get_contract_hash_by_id(1).await.unwrap();
		assert_eq!(hash, expected);
	}
}
