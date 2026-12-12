use std::sync::Arc;

use async_trait::async_trait;
use primitive_types::H160;

// Replace prelude imports with specific types
use crate::{
	ScriptHashExtension,
	neo_builder::{CallFlags, ScriptBuilder},
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, NeoIterator},
	neo_types::{
		Bytes, ContractManifest, ContractParameter, InvocationResult, OpCode, ScriptHash,
		StackItem, StackValueExt, script_hash_from_uint160, uint160_from_script_hash,
	},
};

// Import transaction types from the correct modules
use crate::neo_builder::{ScriptBuilderExt, Signer, TransactionBuilder};

/// Compute the N3 script hash of a native contract from its canonical,
/// case-sensitive manifest name, without an RPC provider.
///
/// ```
/// use neo3::neo_contract::native_contract_hash;
/// let hash = native_contract_hash("NeoToken")?;
/// assert_eq!(format!("{hash:#x}"), "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5");
/// # Ok::<(),neo3::neo_contract::ContractError>(())
/// ```
pub fn native_contract_hash(name: &str) -> Result<H160, ContractError> {
	calculate_contract_hash(H160::zero(), 0, name)
}

/// Calculate a contract's original deployment hash using the sender,
/// the checksum of the deployed NEF and the exact manifest name.
/// A later contract update retains the original script hash.
/// The checksum uses Neo C# integer encoding. See [`calculate_neogo_contract_hash`]
/// for the NeoGo v0.123.0 encoding of checksum 16.
pub fn calculate_contract_hash(
	sender: H160,
	nef_checksum: u32,
	contract_name: &str,
) -> Result<H160, ContractError> {
	if contract_name.is_empty() {
		return Err(ContractError::InvalidNeoName("Contract name cannot be empty".to_string()));
	}

	let hash = neo3_smart_contract::Helper::get_contract_hash(
		&uint160_from_script_hash(&sender),
		nef_checksum,
		contract_name,
	);
	Ok(script_hash_from_uint160(&hash))
}

/// Calculate the deployment hash as emitted by NeoGo v0.123.0.
///
/// For a checksum of exactly 16, that version's `emit.Int` writes `PUSHINT8 16`.
/// The C# builder uses `PUSH16`. Both put the same number on the VM stack, but
/// the byte sequences hash differently. Other checksums use the standard path.
pub fn calculate_neogo_contract_hash(
	sender: H160,
	nef_checksum: u32,
	contract_name: &str,
) -> Result<H160, ContractError> {
	if nef_checksum != 16 || contract_name.is_empty() {
		return calculate_contract_hash(sender, nef_checksum, contract_name);
	}
	let mut script = ScriptBuilder::new();
	script
		.emit_opcode(OpCode::ABORT)
		.emit_push(&uint160_from_script_hash(&sender).to_array())
		.emit_instruction(OpCode::PUSHINT8, &[16])
		.emit_push(contract_name.as_bytes());
	Ok(ScriptHash::from_script(&script.to_array()))
}

pub(crate) fn decode_vm_integer(item: &StackItem, field: &str) -> Result<i64, ContractError> {
	match item {
		StackItem::Integer(_) | StackItem::BigInteger(_) => item.as_int().ok_or_else(|| {
			ContractError::InvalidResponse(format!("{field} is outside the i64 range"))
		}),
		_ => Err(ContractError::UnexpectedReturnType(format!("{field} must return an integer"))),
	}
}

/// Simulate a contract's verification trigger using `invokecontractverify`.
///
/// The node supplies a test transaction. Signers describe the witness context
/// to simulate and do not prove ownership or authorize an actual transaction.
/// Pass an empty list for a simulation without a caller-supplied signer.
/// A clean rejection is `Ok(false)`. VM faults, invalid results and failures
/// to close an invocation session are errors.
pub async fn simulate_contract_verify<P: JsonRpcProvider>(
	client: &RpcClient<P>,
	hash: H160,
	params: Vec<ContractParameter>,
	signers: Vec<Signer>,
) -> Result<bool, ContractError> {
	let mut result = client.invoke_contract_verify(hash, params, signers).await?;
	let cleanup = client.close_invocation_session(&mut result).await;
	if result.has_state_fault() {
		return Err(ContractError::InvocationFailed(
			result.exception.clone().unwrap_or_else(|| "Verification faulted".into()),
		));
	}
	let accepted = match result.stack.as_slice() {
		[StackItem::Boolean(accepted)] => *accepted,
		[_] => {
			return Err(ContractError::UnexpectedReturnType("verify must return a boolean".into()));
		},
		stack => {
			return Err(ContractError::InvalidResponse(format!(
				"Expected one result from verify, received {}",
				stack.len()
			)));
		},
	};
	cleanup?;
	Ok(accepted)
}

#[async_trait]
pub trait SmartContractTrait<'a>: Send + Sync {
	const DEFAULT_ITERATOR_COUNT: usize = 100;
	type P: JsonRpcProvider;

	/// Returns the contract's name as declared in its on-chain manifest.
	///
	/// # Errors
	///
	/// Returns the manifest lookup error ([`ContractError::ProviderNotSet`] when
	/// the contract has no provider, otherwise the node's error) when the
	/// manifest cannot be fetched, or [`ContractError::InvalidResponse`] when
	/// the manifest carries no name.
	async fn name(&self) -> Result<String, ContractError> {
		let name = self.get_manifest().await?.name;
		if name.is_empty() {
			return Err(ContractError::InvalidResponse(
				"Contract manifest is missing name".to_string(),
			));
		}
		Ok(name)
	}

	fn script_hash(&self) -> H160;

	/// Attempts to set the script hash. Ignored by default since most
	/// contract wrappers are bound to a fixed script hash at construction.
	/// Override in implementations that support retargeting.
	fn set_script_hash(&mut self, _script_hash: H160) {
		tracing::debug!("set_script_hash ignored for this contract type");
	}

	fn provider(&self) -> Option<&RpcClient<Self::P>>;

	async fn invoke_function(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<TransactionBuilder<Self::P>, ContractError> {
		let script = self.build_invoke_function_script(function, params).await?;
		let builder = match self.provider() {
			Some(provider) => TransactionBuilder::with_client(provider),
			None => TransactionBuilder::new(),
		};
		let builder = builder.set_script(Some(script));
		Ok(builder)
	}

	async fn build_invoke_function_script(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<Bytes, ContractError> {
		if function.is_empty() {
			return Err(ContractError::InvalidNeoName("Function name cannot be empty".to_string()));
		}

		let script = ScriptBuilder::new()
			.contract_call(&self.script_hash(), function, params.as_slice(), Some(CallFlags::ALL))
			.map_err(|e| {
				ContractError::RuntimeError(format!("Failed to build contract call: {e}"))
			})?
			.to_bytes();

		Ok(script)
	}

	/// Read exactly one stack item from a successful invocation.
	/// For methods with multiple return values use [Self::call_function_value].
	async fn call_function_returning_item(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<StackItem, ContractError> {
		let result = self.call_function_value(function, params).await?;
		let [item]: [StackItem; 1] =
			result.result.stack.try_into().map_err(|items: Vec<StackItem>| {
				ContractError::InvalidResponse(format!(
					"Expected one result from {function}, received {}",
					items.len()
				))
			})?;
		Ok(item)
	}

	/// Read a UTF-8 byte string without replacing malformed sequences.
	async fn call_function_returning_string(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<String, ContractError> {
		match self.call_function_returning_item(function, params).await? {
			StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => String::from_utf8(bytes)
				.map_err(|_| {
					ContractError::InvalidResponse(format!("{function} returned invalid UTF-8"))
				}),
			_ => Err(ContractError::UnexpectedReturnType(format!("{function} must return text"))),
		}
	}

	/// Read one signed VM integer that fits in an `i64`.
	async fn call_function_returning_int(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<i64, ContractError> {
		let item = self.call_function_returning_item(function, params).await?;
		decode_vm_integer(&item, function)
	}

	/// Read one VM boolean.
	async fn call_function_returning_bool(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<bool, ContractError> {
		match self.call_function_returning_item(function, params).await? {
			StackItem::Boolean(b) => Ok(b),
			_ => Err(ContractError::UnexpectedReturnType(format!(
				"{function} must return a boolean"
			))),
		}
	}

	/// Invoke a method for its returned values, closing any session
	/// before checking the VM status. For a live iterator use
	/// [Self::call_function_returning_iterator] instead.
	async fn call_function_value(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<InvocationResult, ContractError> {
		let mut result = self.call_invoke_function(function, params, vec![]).await?;
		let cleanup = if let Some(provider) = self.provider() {
			provider.close_invocation_session(&mut result).await
		} else {
			Ok(())
		};
		self.throw_if_fault_state(&result)?;
		cleanup?;
		Ok(result)
	}

	/// Simulate a script, close any session and require a clean VM halt.
	/// This checks execution status only. For a method with a boolean result,
	/// check the returned value separately.
	async fn call_script_value(
		&self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<InvocationResult, ContractError> {
		let client = self.provider().ok_or_else(|| {
			ContractError::ProviderNotSet("Script simulation requires an RPC client".into())
		})?;
		let mut result = client.invoke_script_bytes(script, signers).await?;
		let cleanup = client.close_invocation_session(&mut result).await;
		self.throw_if_fault_state(&result)?;
		cleanup?;
		Ok(result)
	}

	/// Invoke a method and retain the raw result, including any session.
	/// Call [RpcClient::close_invocation_session] after the last traversal.
	async fn call_invoke_function(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, ContractError> {
		if function.is_empty() {
			return Err(ContractError::InvalidNeoName("Function cannot be empty".to_string()));
		}

		let provider = self.provider().ok_or_else(|| {
			ContractError::ProviderNotSet(
				"Provider is required for contract invocations".to_string(),
			)
		})?;

		provider
			.invoke_function(&self.script_hash(), function.into(), params, Some(signers))
			.await
			.map_err(ContractError::from)
	}

	fn throw_if_fault_state(&self, output: &InvocationResult) -> Result<(), ContractError> {
		if output.has_state_fault() {
			let message =
				output.exception.clone().unwrap_or_else(|| "Invocation faulted".to_string());
			Err(ContractError::InvocationFailed(message))
		} else {
			Ok(())
		}
	}

	// Other methods for different return types
	async fn call_function_returning_script_hash(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
	) -> Result<H160, ContractError> {
		let item = self.call_function_returning_item(function, params).await?;
		// The VM returns the hash as the node's little-endian `UInt160` bytes.
		item.as_hash160()
			.ok_or_else(|| ContractError::UnexpectedReturnType("ByteString".to_string()))
	}

	/// Open an iterator, retaining any results included in the invocation.
	/// An inline-only result needs no traversal RPC. When the node truncates
	/// it, reading past the prefix returns [`ContractError::IteratorTruncated`].
	async fn call_function_returning_iterator<U>(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
		mapper: Arc<dyn Fn(StackItem) -> Result<U, ContractError> + Send + Sync>,
	) -> Result<NeoIterator<U, Self::P>, ContractError>
	where
		U: Send + Sync,
	{
		let provider = self.provider().ok_or_else(|| {
			ContractError::ProviderNotSet("Provider is required for iterator traversal".into())
		})?;
		let output = self.call_invoke_function(function, params, vec![]).await?;
		let validation = self.throw_if_fault_state(&output);
		NeoIterator::from_invocation(output, validation, mapper, provider).await
	}

	async fn call_function_and_unwrap_iterator<U>(
		&self,
		function: &str,
		params: Vec<ContractParameter>,
		max_items: usize,
		mapper: impl Fn(StackItem) -> Result<U, ContractError> + Send,
	) -> Result<Vec<U>, ContractError> {
		if max_items == 0 {
			return Ok(Vec::new());
		}
		let max_items = u32::try_from(max_items).map_err(|_| {
			ContractError::InvalidArgError(format!(
				"Iterator item limit {max_items} exceeds the supported u32 range"
			))
		})?;
		let script = ScriptBuilder::build_contract_call_and_unwrap_iterator(
			&self.script_hash(),
			function,
			&params,
			max_items,
			Some(CallFlags::ALL),
		)
		.map_err(|e| {
			ContractError::RuntimeError(format!("Failed to build iterator script: {e}"))
		})?;

		let output = self.call_script_value(&script, &[]).await?;
		if output.stack.len() > 1 {
			return Err(ContractError::InvalidResponse(
				"Expected one expanded iterator result".into(),
			));
		}

		let array = match output.result.stack.into_iter().next() {
			Some(StackItem::Array(values) | StackItem::Struct(values)) => values,
			Some(_) => return Err(ContractError::UnexpectedReturnType("Array".into())),
			None => {
				return Err(ContractError::InvalidResponse(
					"Iterator returned no stack items".into(),
				));
			},
		};
		if array.len() > max_items as usize {
			return Err(ContractError::InvalidResponse(format!(
				"Requested at most {max_items} iterator items, received {}",
				array.len()
			)));
		}
		array.into_iter().map(mapper).collect()
	}

	fn calc_native_contract_hash(contract_name: &str) -> Result<H160, ContractError> {
		Self::calc_contract_hash(H160::zero(), 0, contract_name)
	}

	/// Calculates a native contract hash, panicking on failure.
	///
	/// This is intended for use with known-good constants like `NeoToken`, `GasToken`, etc.,
	/// where the only failure mode would be an empty name (a programming error).
	fn calc_native_contract_hash_unchecked(contract_name: &str) -> H160 {
		Self::calc_native_contract_hash(contract_name).unwrap_or_else(|e| {
			panic!("BUG: failed to compute native contract hash for '{}': {}", contract_name, e)
		})
	}

	fn calc_contract_hash(
		sender: H160,
		nef_checksum: u32,
		contract_name: &str,
	) -> Result<H160, ContractError> {
		calculate_contract_hash(sender, nef_checksum, contract_name)
	}

	/// Fetches the contract's manifest from the node.
	///
	/// # Errors
	///
	/// Returns [`ContractError::ProviderNotSet`] when the contract has no
	/// provider, otherwise the node's error for `getcontractstate` (unknown
	/// contract, transport failure).
	async fn get_manifest(&self) -> Result<ContractManifest, ContractError> {
		let provider = self.provider().ok_or_else(|| {
			ContractError::ProviderNotSet(
				"Provider is required to fetch contract manifest".to_string(),
			)
		})?;

		let state = provider.get_contract_state(self.script_hash()).await?;
		Ok(state.manifest)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_clients::{MockProvider, RpcClient},
		neo_contract::ContractError,
		neo_types::{ContractAbi, ContractManifest, ContractNef, ContractState, WildCardContainer},
	};
	use async_trait::async_trait;
	use primitive_types::H160;
	use serde_json::json;
	use std::collections::HashMap;

	#[derive(Clone)]
	struct TestContract {
		script_hash: H160,
		provider: Option<RpcClient<MockProvider>>,
	}

	impl TestContract {
		fn without_provider(script_hash: H160) -> Self {
			Self { script_hash, provider: None }
		}

		fn with_provider(script_hash: H160, provider: RpcClient<MockProvider>) -> Self {
			Self { script_hash, provider: Some(provider) }
		}
	}

	#[async_trait]
	impl<'a> SmartContractTrait<'a> for TestContract {
		type P = MockProvider;

		fn script_hash(&self) -> H160 {
			self.script_hash
		}

		fn provider(&self) -> Option<&RpcClient<Self::P>> {
			self.provider.as_ref()
		}
	}

	#[test]
	fn deployment_hash_matches_neogo_across_checksum_encodings() {
		// neo-go v0.123.0 state.CreateContractHash, sender decoded with Uint160DecodeStringLE.
		let sender = H160::from_hex("00112233445566778899aabbccddeeff11223344").unwrap();
		for (checksum, expected) in [
			(0, "23e674072e36ba8d08489e0812e17bde2e24b54e"),
			(16, "216695da95205919d8342d56ab9c5b3b42767fc1"),
			(17, "a4822b3a9eecf9a676bd0069080139206b2909b3"),
			(128, "fa75489535420fc90e7cb9e636b6b931459fa75a"),
			(0x0123_4567, "7f241e0b71a88d86fd57f88d62e7eb13844b764f"),
			(0x8000_0000, "acc2a43925371598ad93e3cba387ec45a54aacef"),
			(u32::MAX, "354167fb86be45c533d7131a110476b92e108df3"),
		] {
			let go_hash = calculate_neogo_contract_hash(sender, checksum, "TestContract").unwrap();
			assert_eq!(go_hash.to_hex(), expected, "NeoGo checksum {checksum}");
			let hash = calculate_contract_hash(sender, checksum, "TestContract").unwrap();
			if checksum == 16 {
				// HASH160 of ABORT, sender push, PUSH16, and TestContract push.
				assert_eq!(hash.to_hex(), "47047097faa69b024fad782ed70268c5825adbc4");
			} else {
				assert_eq!(hash, go_hash, "checksum {checksum}");
			}
		}
		assert!(calculate_contract_hash(sender, 0, "").is_err());
		assert!(calculate_neogo_contract_hash(sender, 16, "").is_err());
	}

	fn test_manifest(name: &str) -> ContractManifest {
		ContractManifest {
			name: name.to_string(),
			groups: vec![],
			features: HashMap::new(),
			supported_standards: vec![],
			abi: ContractAbi::default(),
			permissions: vec![],
			trusts: WildCardContainer::default(),
			extra: None,
		}
	}

	fn test_contract_state(hash: H160, manifest: ContractManifest) -> ContractState {
		ContractState::new(1, 0, hash, ContractNef::default(), manifest)
	}

	#[tokio::test]
	async fn test_get_manifest_returns_provider_not_set_without_provider() {
		let contract = TestContract::without_provider(H160::repeat_byte(0x11));

		assert!(matches!(
			contract.get_manifest().await,
			Err(ContractError::ProviderNotSet(message))
				if message.contains("contract manifest")
		));
	}

	#[tokio::test]
	async fn test_get_manifest_returns_manifest_from_provider() {
		let hash = H160::repeat_byte(0x22);
		let manifest = test_manifest("TestContract");
		let provider = MockProvider::new();
		provider.push_result_with_params(
			"getcontractstate",
			json!([hash.to_hex()]),
			serde_json::to_value(test_contract_state(hash, manifest.clone())).unwrap(),
		);
		let contract = TestContract::with_provider(hash, RpcClient::new(provider));

		let fetched = contract.get_manifest().await.unwrap();
		assert_eq!(fetched.name, "TestContract");
	}

	#[tokio::test]
	async fn test_name_returns_manifest_name() {
		let hash = H160::repeat_byte(0x33);
		let manifest = test_manifest("FriendlyName");
		let provider = MockProvider::new();
		provider.push_result_with_params(
			"getcontractstate",
			json!([hash.to_hex()]),
			serde_json::to_value(test_contract_state(hash, manifest)).unwrap(),
		);
		let contract = TestContract::with_provider(hash, RpcClient::new(provider));

		assert_eq!(contract.name().await.unwrap(), "FriendlyName");
	}

	#[tokio::test]
	async fn test_name_rejects_missing_manifest_name() {
		let hash = H160::repeat_byte(0x34);
		let manifest = test_manifest("");
		let provider = MockProvider::new();
		provider.push_result_with_params(
			"getcontractstate",
			json!([hash.to_hex()]),
			serde_json::to_value(test_contract_state(
				hash,
				ContractManifest { name: String::new(), ..manifest },
			))
			.unwrap(),
		);
		let contract = TestContract::with_provider(hash, RpcClient::new(provider));

		assert!(matches!(
			contract.name().await,
			Err(ContractError::InvalidResponse(message))
				if message.contains("missing name")
		));
	}

	#[tokio::test]
	async fn test_get_manifest_propagates_the_node_error_for_an_unknown_contract() {
		let hash = H160::repeat_byte(0x44);
		let contract = TestContract::with_provider(hash, RpcClient::new(MockProvider::new()));

		assert!(contract.get_manifest().await.is_err());
	}

	#[tokio::test]
	async fn test_name_propagates_the_provider_error() {
		let hash = H160::repeat_byte(0x55);
		let contract = TestContract::without_provider(hash);
		assert!(matches!(contract.name().await, Err(ContractError::ProviderNotSet(_))));
	}

	#[tokio::test]
	async fn test_build_invoke_function_script_uses_call_flags_all() {
		use crate::neo_types::OpCode;

		let hash = H160::repeat_byte(0x66);
		let contract = TestContract::without_provider(hash);
		let script = contract.build_invoke_function_script("symbol", vec![]).await.unwrap();

		// CallFlags::ALL (15) encodes as PUSH15 (`0x1f`) rather than PUSH0 (`0x10`).
		assert!(script.contains(&(OpCode::PUSH15 as u8)));
	}

	#[tokio::test]
	async fn test_invoke_function_attaches_provider_to_transaction_builder() {
		let hash = H160::repeat_byte(0x77);
		let contract = TestContract::with_provider(hash, RpcClient::new(MockProvider::new()));
		let builder = contract.invoke_function("symbol", vec![]).await.unwrap();
		assert!(builder.client.is_some());
	}
}
