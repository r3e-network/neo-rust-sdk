use super::{PolicyContract, PolicyField};
use crate::{
	neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt},
	neo_clients::JsonRpcProvider,
	neo_contract::{ContractError, ContractManagement, SmartContractTrait},
	neo_types::{ContractParameter, ContractParameterExt, OpCode, StackItem},
};
use serde::Serialize;

/// Network policy read in a single VM invocation.
///
/// Optional values are absent when the Policy ABI lacks that getter.
/// A failing getter or malformed response fails the whole read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicySnapshot {
	/// Network fee per byte in GAS base units.
	pub fee_per_byte: i64,
	/// Execution fee factor truncated to whole GAS base units.
	pub exec_fee_factor: u32,
	/// Storage price per byte in GAS base units.
	pub storage_price: u32,
	/// Full execution fee factor in picoGAS, available from HF_Faun.
	pub exec_pico_fee_factor: Option<i64>,
	/// Target interval between blocks, in milliseconds.
	pub milliseconds_per_block: Option<u32>,
	/// Maximum transaction validity increment, in blocks.
	pub max_valid_until_block_increment: Option<u32>,
	/// Number of historical blocks accessible to smart contracts.
	pub max_traceable_blocks: Option<u32>,
	/// Maximum temporary storage lifetime, in milliseconds.
	pub temporary_storage_max_ttl: Option<u64>,
}

impl<P: JsonRpcProvider + 'static> PolicyContract<'_, P> {
	/// Read the current fee and block settings with one `invokescript` RPC.
	/// The script checks optional getters using `ContractManagement.hasMethod`.
	pub async fn get_snapshot(&self) -> Result<PolicySnapshot, ContractError> {
		let result = self.call_script_value(&self.snapshot_script()?, &[]).await?;
		Self::decode_snapshot(&result.stack)
	}

	fn snapshot_script(&self) -> Result<Vec<u8>, ContractError> {
		let management = ContractManagement::<P>::new(None).script_hash();
		let mut script = ScriptBuilder::new();
		let flags = Some(CallFlags::READ_ONLY);
		let build_error =
			|e| ContractError::RuntimeError(format!("Cannot build policy query: {e}"));
		for field in [Self::FEE, Self::EXEC, Self::STORAGE] {
			script
				.contract_call(&self.script_hash, field.method, &[], flags)
				.map_err(build_error)?;
		}
		for field in [Self::PICO, Self::BLOCK_MS, Self::VUB, Self::TRACEABLE, Self::TTL] {
			let params = [
				ContractParameter::h160(&self.script_hash),
				ContractParameter::string(field.method.into()),
				ContractParameter::integer(0.into()),
			];
			script
				.contract_call(&management, "hasMethod", &params, flags)
				.map_err(build_error)?;
			// Keep the availability flag on the stack. A false flag skips
			// exactly the call, so a missing getter cannot hide a VM fault.
			let mut call = ScriptBuilder::new();
			call.contract_call(&self.script_hash, field.method, &[], flags)
				.map_err(build_error)?;
			let offset = i8::try_from(call.len() + 2).map_err(|_| {
				ContractError::RuntimeError("Policy getter exceeds short jump range".into())
			})?;
			script
				.op_code(&[OpCode::DUP])
				.op_code_with_arg(OpCode::JMPIFNOT, vec![offset as u8]);
			script.emit_bytes(&call.to_array());
		}
		script.op_code(&[OpCode::RET]);
		Ok(script.to_bytes())
	}

	fn decode_snapshot(stack: &[StackItem]) -> Result<PolicySnapshot, ContractError> {
		let mut items = stack.iter();
		let snapshot = PolicySnapshot {
			fee_per_byte: required(&mut items, Self::FEE)?,
			exec_fee_factor: required(&mut items, Self::EXEC)?,
			storage_price: required(&mut items, Self::STORAGE)?,
			exec_pico_fee_factor: optional(&mut items, Self::PICO)?,
			milliseconds_per_block: optional(&mut items, Self::BLOCK_MS)?,
			max_valid_until_block_increment: optional(&mut items, Self::VUB)?,
			max_traceable_blocks: optional(&mut items, Self::TRACEABLE)?,
			temporary_storage_max_ttl: optional(&mut items, Self::TTL)?,
		};
		if items.next().is_some() {
			return Err(ContractError::InvalidResponse("Unexpected extra policy results".into()));
		}
		if let Some(pico) = snapshot.exec_pico_fee_factor
			&& pico / Self::EXEC_FEE_FACTOR_MULTIPLIER as i64 != i64::from(snapshot.exec_fee_factor)
		{
			return Err(ContractError::InvalidResponse(
				"Inconsistent execution fee factors".into(),
			));
		}
		Ok(snapshot)
	}
}

fn required<T: TryFrom<i64>>(
	items: &mut std::slice::Iter<'_, StackItem>,
	field: PolicyField,
) -> Result<T, ContractError> {
	let item = items.next().ok_or_else(|| {
		ContractError::InvalidResponse(format!("Missing result for {}", field.method))
	})?;
	field.decode(item)
}

fn optional<T: TryFrom<i64>>(
	items: &mut std::slice::Iter<'_, StackItem>,
	field: PolicyField,
) -> Result<Option<T>, ContractError> {
	match items.next() {
		Some(StackItem::Boolean(false)) => Ok(None),
		Some(StackItem::Boolean(true)) => required(items, field).map(Some),
		_ => Err(ContractError::InvalidResponse(format!(
			"Missing or invalid availability flag for {}",
			field.method
		))),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{MockProvider, RpcClient};
	use StackItem::{Boolean as B, Integer as I};
	use serde_json::json;

	#[tokio::test]
	async fn snapshot_reads_available_methods_in_one_request_and_preserves_subunit_factors() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let policy = PolicyContract::new(Some(&client));
		for (whole, pico) in [(0, 1), (30, 300_001)] {
			let stack = [
				I(1000),
				I(whole),
				I(100_000),
				B(true),
				I(pico),
				B(true),
				I(15000),
				B(true),
				I(5760),
				B(true),
				I(2_102_400),
				B(true),
				I(31_536_000_000),
			];
			provider.push_result(
				"invokescript",
				json!({"gasconsumed":"123","state":"HALT","stack":stack}),
			);
			let result = policy.get_snapshot().await.unwrap();
			assert_eq!(result.exec_pico_fee_factor, Some(pico));
			assert_eq!(i64::from(result.exec_fee_factor), whole);
			assert_eq!(result.milliseconds_per_block, Some(15000));
			assert_eq!(result.max_valid_until_block_increment, Some(5760));
			assert_eq!(result.max_traceable_blocks, Some(2_102_400));
			assert_eq!(result.temporary_storage_max_ttl, Some(31_536_000_000));
			let requests = provider.take_requests();
			assert_eq!(requests.len(), 1);
			assert_eq!(requests[0].0, "invokescript");
		}
	}

	#[test]
	fn snapshot_distinguishes_absent_getters_from_missing_or_invalid_results() {
		type Policy<'a> = PolicyContract<'a, MockProvider>;
		let mut stack = vec![I(0), I(30), I(1), B(false), B(false), B(false), B(false), B(false)];
		let state = Policy::decode_snapshot(&stack).unwrap();
		assert_eq!(state.exec_pico_fee_factor, None);
		assert_eq!(state.milliseconds_per_block, None);
		for end in 0..stack.len() {
			assert!(Policy::decode_snapshot(&stack[..end]).is_err());
		}
		stack.push(I(9));
		assert!(Policy::decode_snapshot(&stack).is_err());
		stack.pop();
		stack[3] = I(0);
		assert!(Policy::decode_snapshot(&stack).is_err());
		stack[3] = B(true);
		for invalid in [I(0), I(29_999), I(310_000), B(false), StackItem::Null] {
			stack.insert(4, invalid);
			assert!(Policy::decode_snapshot(&stack).is_err());
			stack.remove(4);
		}
	}

	#[tokio::test]
	async fn snapshot_closes_sessions_on_malformed_results_and_preserves_fault_messages() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let policy = PolicyContract::new(Some(&client));
		for state in ["FAULT", "HALT"] {
			let exception = (state == "FAULT").then_some("test fault");
			provider.push_result(
				"invokescript",
				json!({
					"gasconsumed":"123", "state":state, "session":"s",
					"stack":[], "exception":exception
				}),
			);
			provider.push_result("terminatesession", json!(true));
			let err = policy.get_snapshot().await.unwrap_err();
			if state == "FAULT" {
				assert!(err.to_string().contains("test fault"));
			}
			let calls = provider.take_requests();
			assert_eq!(calls.len(), 2);
			assert_eq!(calls[1], ("terminatesession".into(), json!(["s"])));
		}
	}
}
