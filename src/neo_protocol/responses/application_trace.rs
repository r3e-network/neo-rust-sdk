//! Extended execution records for nodes that save contract calls.
use super::{
	ApplicationLog, Execution, TriggerType, deserialize_rpc_script_hash,
	neo_application_log::{WireExecution, WireLog},
};
use crate::neo_types::{StackItem, WireStackItem, uint256_from_h256};
use neo3_rpc_client::models::RpcApplicationLog;
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};
use std::ops::{Deref, DerefMut};

/// One contract call recorded by NeoGo. Arguments may be unavailable even
/// when the node supplies the original argument count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WireCall")]
pub struct ContractInvocation {
	/// Target contract in RPC display order.
	pub hash: H160,
	/// Invoked contract method.
	pub method: String,
	/// Original argument count, also present when arguments are unavailable.
	#[serde(rename = "argumentscount")]
	pub arguments_count: u32,
	/// Whether the node truncated the call when recording it.
	pub truncated: bool,
	/// Arguments in call order. `None` means unavailable, `Some(vec![])`
	/// means that the caller supplied an empty argument array.
	#[serde(skip_serializing_if = "Option::is_none", serialize_with = "serialize_arguments")]
	pub arguments: Option<Vec<StackItem>>,
}

#[derive(Deserialize)]
struct WireCall {
	#[serde(deserialize_with = "deserialize_rpc_script_hash")]
	hash: H160,
	method: String,
	argumentscount: u32,
	truncated: bool,
	arguments: Option<WireStackItem>,
}

impl TryFrom<WireCall> for ContractInvocation {
	type Error = &'static str;
	fn try_from(row: WireCall) -> Result<Self, Self::Error> {
		let arguments = match row.arguments {
			None => None,
			Some(_) if row.truncated => return Err("Truncated invocation includes arguments"),
			Some(WireStackItem(StackItem::Array(items))) => {
				if items.len() != row.argumentscount as usize {
					return Err("Invocation argument count does not match the array");
				}
				Some(items)
			},
			Some(_) => return Err("Invocation arguments must be a VM Array"),
		};
		Ok(Self {
			hash: row.hash,
			method: row.method,
			arguments_count: row.argumentscount,
			truncated: row.truncated,
			arguments,
		})
	}
}

// Preserve the VM Array envelope without copying potentially large arguments.
fn serialize_arguments<S: serde::Serializer>(
	args: &Option<Vec<StackItem>>,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	#[derive(Serialize)]
	struct Array<'a> {
		r#type: &'static str,
		value: &'a [StackItem],
	}
	args.as_deref()
		.map(|value| Array { r#type: "Array", value })
		.serialize(serializer)
}

/// A VM execution with the optional NeoGo `invocations` extension.
/// The ordinary execution fields are also available through `Deref`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WireExecution<Vec<ContractInvocation>>")]
pub struct ExecutionTrace {
	/// Standard N3 execution fields.
	#[serde(flatten, serialize_with = "serialize_execution")]
	pub result: Execution,
	/// Calls in node order. An omitted or null list is unavailable, not
	/// evidence that the script made no calls.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub invocations: Option<Vec<ContractInvocation>>,
}

impl TryFrom<WireExecution<Vec<ContractInvocation>>> for ExecutionTrace {
	type Error = String;
	fn try_from(mut row: WireExecution<Vec<ContractInvocation>>) -> Result<Self, String> {
		let invocations = row.invocations.take();
		Ok(Self { result: row.decode()?, invocations })
	}
}

impl From<Execution> for ExecutionTrace {
	fn from(execution: Execution) -> Self {
		Self { result: execution, invocations: None }
	}
}

/// A historical execution with its position in the original application log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRecord {
	/// Transaction ID for Application, block hash for OnPersist or PostPersist.
	#[serde(deserialize_with = "super::deserialize_rpc_hash")]
	pub container: H256,
	/// Zero-based position within this container, before any filtering.
	pub execution_index: usize,
	/// VM outcome, stack, notifications and any recorded calls.
	pub execution: ExecutionTrace,
}

impl Deref for ExecutionTrace {
	type Target = Execution;
	fn deref(&self) -> &Self::Target {
		&self.result
	}
}
impl DerefMut for ExecutionTrace {
	fn deref_mut(&mut self) -> &mut Self::Target {
		&mut self.result
	}
}

fn serialize_execution<S: serde::Serializer>(
	execution: &Execution,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	// The upstream serializer assumes a final VM state even for manually built events.
	if execution.vm_state.final_name().is_none() {
		return Err(serde::ser::Error::custom("Expected a final execution state"));
	}
	execution.serialize(serializer)
}

/// Identity of the script container for an application log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ExecutionContainer {
	/// A transaction ID in RPC display order.
	#[serde(rename = "txid")]
	Transaction(H256),
	/// A block hash in RPC display order.
	#[serde(rename = "blockhash")]
	Block(H256),
}

impl ExecutionContainer {
	/// Block or transaction hash in RPC display order.
	#[must_use]
	pub fn hash(self) -> H256 {
		match self {
			Self::Transaction(hash) | Self::Block(hash) => hash,
		}
	}

	pub(crate) fn check(
		self,
		tx: Option<H256>,
		block: Option<H256>,
		mut triggers: impl Iterator<Item = TriggerType>,
	) -> Result<(), String> {
		let (kind, hash) = match self {
			Self::Transaction(hash) => ("transaction", hash),
			Self::Block(hash) => ("block", hash),
		};
		if Self::from_ids(tx, block) != Some(self) {
			return Err(format!("Application log does not match {kind} {hash:#x}"));
		}
		if let Some(index) = triggers.position(|trigger| match self {
			Self::Transaction(_) => trigger != TriggerType::Application,
			Self::Block(_) => !matches!(trigger, TriggerType::OnPersist | TriggerType::PostPersist),
		}) {
			return Err(format!("Invalid trigger at execution {index} for {kind} {hash:#x}"));
		}
		Ok(())
	}

	fn from_ids(tx: Option<H256>, block: Option<H256>) -> Option<Self> {
		match (tx, block) {
			(Some(hash), None) => Some(Self::Transaction(hash)),
			(None, Some(hash)) => Some(Self::Block(hash)),
			_ => None,
		}
	}
}

/// A transaction or block application log including optional contract calls.
/// Use [Self::into_log] to explicitly discard the extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WireLog<ExecutionTrace>")]
pub struct ApplicationTrace {
	/// Exactly one of `txid` or `blockhash`.
	#[serde(flatten)]
	pub container: ExecutionContainer,
	/// Executions, including faults, in node order.
	pub executions: Vec<ExecutionTrace>,
}

impl TryFrom<WireLog<ExecutionTrace>> for ApplicationTrace {
	type Error = String;
	fn try_from(log: WireLog<ExecutionTrace>) -> Result<Self, String> {
		let container = ExecutionContainer::from_ids(log.txid, log.blockhash)
			.ok_or("Expected either a transaction ID or a block hash")?;
		container.check(log.txid, log.blockhash, log.executions.iter().map(|e| e.trigger))?;
		Ok(Self { container, executions: log.executions })
	}
}

impl ApplicationTrace {
	/// Iterate recorded calls with their execution index in the original log.
	/// Check each execution's `invocations` field to distinguish unavailable data.
	pub fn calls(&self) -> impl Iterator<Item = (usize, &ContractInvocation)> {
		self.executions.iter().enumerate().flat_map(|(index, execution)| {
			execution.invocations.iter().flatten().map(move |call| (index, call))
		})
	}

	/// Convert to the standard log without cloning stacks or notifications.
	#[must_use]
	pub fn into_log(self) -> ApplicationLog {
		let (tx_id, block_hash) = match self.container {
			ExecutionContainer::Transaction(hash) => (Some(uint256_from_h256(&hash)), None),
			ExecutionContainer::Block(hash) => (None, Some(uint256_from_h256(&hash))),
		};
		ApplicationLog::new(RpcApplicationLog {
			tx_id,
			block_hash,
			executions: self.executions.into_iter().map(|t| t.result).collect(),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{MockProvider, ProviderError, RpcClient};
	use serde_json::{Value, json};

	fn invocation() -> Value {
		json!({
			"hash":H160::from_low_u64_be(42),"method":"transfer","argumentscount":2,"truncated":false,
			"arguments":{"type":"Array","value":[{"type":"Integer","value":"9007199254740993"},
				{"type":"Array","value":[{"type":"ByteString","value":"AAE="}]}]}
		})
	}

	fn execution() -> Value {
		json!({"trigger":"Application","vmstate":"HALT","stack":[],"notifications":[],
            "gasconsumed":"9007199254740993","exception":null})
	}

	#[test]
	fn preserve_call_order_arguments_and_faults_across_round_trip() {
		let tx = H256::from_low_u64_be(7);
		let call = invocation();
		let unavailable =
			json!({"hash":H160::zero(),"method":"vote","argumentscount":2,"truncated":true});
		let mut fault = execution();
		fault["vmstate"] = json!("FAULT");
		fault["exception"] = json!("failure");
		fault["invocations"] = json!([call, unavailable]);
		let input = json!({"txid":tx,"executions":[execution(),fault]});
		let trace: ApplicationTrace = serde_json::from_value(input.clone()).unwrap();
		assert_eq!(trace.container, ExecutionContainer::Transaction(tx));
		assert_eq!(
			trace.calls().map(|(i, c)| (i, c.method.as_str())).collect::<Vec<_>>(),
			[(1, "transfer"), (1, "vote")]
		);
		assert_eq!(trace.executions[1].exception_message.as_deref(), Some("failure"));
		let calls = trace.executions[1].invocations.as_ref().unwrap();
		assert_eq!(
			calls[0].arguments.as_ref().unwrap()[0],
			StackItem::Integer(9_007_199_254_740_993)
		);
		assert_eq!(calls[1].arguments, None);
		assert!(calls[1].truncated);
		assert_eq!(serde_json::to_value(&trace).unwrap(), input);
		let standard: ApplicationLog = serde_json::from_value(input).unwrap();
		assert_eq!(trace.into_log(), standard);
		assert!(!standard.is_successful());
	}

	#[test]
	fn distinguish_missing_records_and_empty_lists() {
		for value in [Value::Null, json!([])] {
			let mut row = execution();
			row["invocations"] = value.clone();
			let trace: ExecutionTrace = serde_json::from_value(row).unwrap();
			assert_eq!(trace.invocations.is_some(), value.is_array());
			assert_eq!(serde_json::to_value(trace).unwrap()["invocations"], value);
		}
		let mut call = invocation();
		call["argumentscount"] = json!(0);
		call["arguments"]["value"] = json!([]);
		let empty: ContractInvocation = serde_json::from_value(call.clone()).unwrap();
		assert_eq!(empty.arguments, Some(vec![]));
		call.as_object_mut().unwrap().remove("arguments");
		let omitted: ContractInvocation = serde_json::from_value(call.clone()).unwrap();
		assert_eq!(omitted.arguments, None);
		assert_eq!(serde_json::to_value(omitted).unwrap(), call);
	}

	#[test]
	fn malformed_calls_fail_without_shifting_indexes() {
		let mut invalid_nested = invocation();
		invalid_nested["arguments"]["value"][1]["value"][0]["type"] = json!("Unsupported");
		for (field, value) in [
			("hash", json!("0x01")),
			("argumentscount", json!(3)),
			("argumentscount", json!(-1)),
			("argumentscount", json!(4_294_967_296u64)),
			("truncated", json!(true)),
			("truncated", json!(null)),
			("method", json!(false)),
			("arguments", json!({"type":"Struct","value":[]})),
			("arguments", invalid_nested["arguments"].clone()),
		] {
			let mut bad = invocation();
			bad[field] = value;
			let mut row = execution();
			row["invocations"] = json!([invocation(), bad, invocation()]);
			assert!(serde_json::from_value::<ExecutionTrace>(row).is_err(), "{field}");
		}
	}

	#[tokio::test]
	async fn application_trace_checks_both_identities_and_every_trigger() {
		let hash = H256::from_low_u64_be(8);
		let mut hook = execution();
		hook["trigger"] = json!("OnPersist");
		for invalid in [
			json!({"executions":[]}),
			json!({"txid":hash,"blockhash":hash,"executions":[]}),
			json!({"txid":hash,"executions":[execution(),hook]}),
			json!({"blockhash":hash,"executions":[hook,execution()]}),
		] {
			assert!(serde_json::from_value::<ApplicationTrace>(invalid).is_err());
		}
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let log = json!({"blockhash":hash,"executions":[hook]});
		provider.push_result("getapplicationlog", log.clone());
		let trace = client.get_block_application_trace(hash).await.unwrap();
		provider.assert_request("getapplicationlog", [hex::encode(hash)]).unwrap();
		assert_eq!(trace.container, ExecutionContainer::Block(hash));
		assert_eq!(serde_json::to_value(&trace).unwrap(), log);
		assert_eq!(trace.into_log().block_hash(), Some(hash));
		assert!(matches!(
			client.get_application_trace(hash).await,
			Err(ProviderError::ParseError(_))
		));
		assert!(matches!(
			client.get_block_application_trace(H256::zero()).await,
			Err(ProviderError::ParseError(_))
		));
		provider.push_result("getapplicationlog", json!({"txid":hash,"executions":[execution()]}));
		assert_eq!(
			client.get_application_trace(hash).await.unwrap().container,
			ExecutionContainer::Transaction(hash)
		);
	}
}
