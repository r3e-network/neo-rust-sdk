use std::collections::BTreeMap;
use std::hash::Hash;
use std::ops::{Deref, DerefMut};

use neo3_json::JToken;
use neo3_rpc_client::models::RpcInvokeResult;
use serde::ser::{SerializeSeq, SerializeStruct};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::stack_wire::{self, Source};
use crate::TypeError;
use crate::neo_types::VmStateExt;
use neo3::prelude::StackItem;

/// The result of a contract invocation as reported by `invokefunction`.
///
/// The wire fields are the node's [`RpcInvokeResult`], reached through
/// `Deref`. Top-level iterator handles and preloaded values are stored by
/// stack position because the VM's interop item has no JSON payload.
/// A response can contain both a session handle and preloaded items.
///
/// Use [`Self::iterator_id`] and [`Self::iterator_expansion`] to inspect
/// these fields, and [`Self::with_stack`] to replace the result stack.
///
/// The RPC client validates completed invocations, notifications and nested
/// diagnostics. When a query omits GAS, the result has an empty
/// `gas_consumed` string. Use [`Self::gas_consumed_units`] to distinguish
/// a missing amount from a reported zero.
/// Direct deserialization also supports older saved reports
/// with missing fields and skips malformed notifications for compatibility.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct InvocationResult {
	/// The invocation result as the node's RPC client models it.
	pub result: RpcInvokeResult,
	/// Session iterator id per stack item, aligned with `stack`.
	pub iterator_ids: Vec<Option<String>>,
	/// Preloaded iterator results, keyed by top-level stack position.
	pub iterator_expansions: BTreeMap<usize, IteratorExpansion>,
}

/// Values returned directly in an iterator's RPC envelope.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct IteratorExpansion {
	/// Items already consumed on the node, in iterator order.
	pub values: Vec<StackItem>,
	/// Whether the node omitted additional items without a continuation.
	pub truncated: bool,
}

/// The storage changes and invoked contracts of an invocation; the node's model.
pub use neo3_rpc_client::models::RpcInvocationDiagnostics as Diagnostics;
/// The invoked-contract tree of an invocation; the node's model.
pub use neo3_rpc_client::models::RpcInvokedContract as InvokedContract;
/// The payload of a notification raised by the invocation; the node's model.
pub use neo3_rpc_client::models::RpcNotifyEventArgs as Notification;
/// A storage entry written by an invocation; the node's model.
pub use neo3_rpc_client::models::RpcStorageChange as StorageChange;

impl Deref for InvocationResult {
	type Target = RpcInvokeResult;

	fn deref(&self) -> &Self::Target {
		&self.result
	}
}

impl DerefMut for InvocationResult {
	fn deref_mut(&mut self) -> &mut Self::Target {
		&mut self.result
	}
}

impl From<RpcInvokeResult> for InvocationResult {
	fn from(result: RpcInvokeResult) -> Self {
		Self { result, iterator_ids: Vec::new(), iterator_expansions: BTreeMap::new() }
	}
}

/// The VM state reported by `invokefunction` responses is the canonical
/// node type `neo3_vm::VmState`; the name `NeoVMStateType` is kept as a
/// facade alias so existing imports keep working.
pub use neo3_vm::VmState as NeoVMStateType;

// Decode one envelope at a time so a large application log does not
// require a second JSON representation of the entire response.
#[derive(Deserialize)]
#[serde(try_from = "Value")]
pub(crate) struct WireStackItem(pub(crate) StackItem);

pub(crate) fn deserialize_event_state<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<StackItem, D::Error> {
	WireStackItem::deserialize(deserializer).map(|item| item.0)
}

impl TryFrom<Value> for WireStackItem {
	type Error = String;

	fn try_from(item: Value) -> Result<Self, String> {
		stack_wire::decode(item, Source::Rpc).map(Self)
	}
}

#[derive(Deserialize)]
pub(crate) struct WireNotification {
	#[serde(deserialize_with = "crate::neo_protocol::deserialize_rpc_script_hash")]
	contract: primitive_types::H160,
	eventname: String,
	state: WireStackItem,
}

impl From<WireNotification> for Notification {
	fn from(row: WireNotification) -> Self {
		Self {
			contract: crate::neo_types::uint160_from_script_hash(&row.contract),
			event_name: row.eventname,
			state: row.state.0,
		}
	}
}

pub(crate) fn decode_iterator_values(raw: Value) -> Result<Vec<StackItem>, String> {
	let Value::Array(values) = raw else {
		return Err("Expected an array of iterator values".into());
	};
	values
		.into_iter()
		.enumerate()
		.map(|(index, item)| {
			WireStackItem::try_from(item)
				.map(|item| item.0)
				.map_err(|e| format!("Item {index}: {e}"))
		})
		.collect()
}

// Keep decimal text intact for consumers that parse it as GAS. JSON floats
// can lose digits before this point and cannot safely represent base units.
pub(crate) fn gas_consumed_text(amount: Value) -> Result<String, String> {
	match amount {
		Value::String(text) if !text.trim().is_empty() => Ok(text),
		Value::Number(n) if n.as_i64().is_some_and(|i| i >= 0) => Ok(n.to_string()),
		_ => {
			Err("Expected gasconsumed as nonnegative integer base units or quoted GAS text".into())
		},
	}
}

/// Reads the node's invocation result from a buffered wire value.
///
/// The node's own codec refuses a response without `script`, `state` and
/// `gasconsumed`; an invocation that was never executed may omit them, so
/// preserve a missing GAS amount as an empty string.
fn decode_result(
	mut value: Map<String, Value>,
	source: Source,
) -> Result<InvocationResult, String> {
	let script = take_string(&mut value, "script").unwrap_or_default();
	let state = value
		.get("state")
		.and_then(Value::as_str)
		.map(NeoVMStateType::from_rpc_str)
		.unwrap_or(neo3_vm::VmState::None);
	let gas_consumed = match value.remove("gasconsumed") {
		None => String::new(),
		Some(Value::Null) if source == Source::Saved => String::new(),
		Some(Value::String(text)) if source == Source::Saved && text.is_empty() => text,
		Some(amount) => gas_consumed_text(amount)?,
	};
	let exception = take_string(&mut value, "exception");
	let tx = take_string(&mut value, "tx");
	let session = take_string(&mut value, "session");
	let mut iterator_ids = Vec::new();
	let mut iterator_expansions = BTreeMap::new();
	let stack = match value.remove("stack") {
		None | Some(Value::Null) => Vec::new(),
		Some(Value::Array(items)) => {
			iterator_ids.reserve(items.len());
			let mut stack = Vec::with_capacity(items.len());
			for (index, mut item) in items.into_iter().enumerate() {
				iterator_ids.push(iterator_id_from_value(&item));
				if item["type"] == "InteropInterface"
					&& let Some(fields) = item.as_object_mut()
				{
					if let Some(expanded) = fields.remove("iterator") {
						let truncated = match fields.remove("truncated") {
							Some(Value::Bool(flag)) => flag,
							None => false,
							_ => return Err(format!("Invalid truncated flag at stack[{index}]")),
						};
						let values = decode_iterator_values(expanded)
							.map_err(|e| format!("Invalid iterator at stack[{index}]: {e}"))?;
						iterator_expansions.insert(index, IteratorExpansion { values, truncated });
					} else if fields.contains_key("truncated") {
						return Err(format!("Missing iterator values at stack[{index}]"));
					}
				}
				stack.push(
					stack_wire::decode(item, source)
						.map_err(|e| format!("Invalid stack[{index}]: {e}"))?,
				);
			}
			stack
		},
		Some(_) => return Err("Invalid 'stack' field: expected an array".into()),
	};

	// Saved reports can contain incomplete rows. Keep valid events without
	// passing integer values through the node's floating-point JSON adapter.
	let notifications = match value.remove("notifications") {
		Some(Value::Array(items)) => items
			.into_iter()
			.filter_map(|row| serde_json::from_value::<WireNotification>(row).ok())
			.map(Into::into)
			.collect(),
		_ => Vec::new(),
	};

	let diagnostics = value
		.remove("diagnostics")
		.filter(|diagnostics| diagnostics.is_object())
		.and_then(|mut diagnostics| {
			normalize_diagnostics(&mut diagnostics).ok()?;
			JToken::deserialize(diagnostics).ok()
		})
		.as_ref()
		.and_then(JToken::as_object)
		.and_then(|obj| Diagnostics::from_json(obj).ok());

	Ok(InvocationResult {
		result: RpcInvokeResult {
			script,
			state,
			gas_consumed,
			stack,
			notifications,
			diagnostics,
			tx,
			exception,
			session,
		},
		iterator_ids,
		iterator_expansions,
	})
}

fn take_string(value: &mut Map<String, Value>, field: &str) -> Option<String> {
	match value.remove(field) {
		Some(Value::String(text)) => Some(text),
		_ => None,
	}
}

impl<'de> Deserialize<'de> for InvocationResult {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		// Iterator ids only exist on the wire; buffer the response so they can be
		// lifted out of `stack` before the stack items are decoded.
		let Value::Object(value) = Value::deserialize(deserializer)? else {
			return Err(serde::de::Error::custom("Expected an invocation result object"));
		};
		decode_result(value, Source::Saved).map_err(serde::de::Error::custom)
	}
}

/// Reads the `id` of an `InteropInterface` stack item, as text or number.
fn iterator_id_from_value(item: &serde_json::Value) -> Option<String> {
	if item.get("type")?.as_str()? != "InteropInterface" {
		return None;
	}
	match item.get("id")? {
		serde_json::Value::String(id) => Some(id.clone()),
		serde_json::Value::Number(id) => Some(id.to_string()),
		_ => None,
	}
}

impl Serialize for InvocationResult {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let stack = StackWithIterators(self);
		let mut state = serializer.serialize_struct("InvocationResult", 9)?;
		state.serialize_field("script", &self.script)?;
		state
			.serialize_field("state", crate::neo_types::vm_state_helpers::rpc_name(&self.state))?;
		state.serialize_field("gasconsumed", &self.gas_consumed)?;
		state.serialize_field("exception", &self.exception)?;
		state.serialize_field("notifications", &self.notifications)?;
		state.serialize_field("diagnostics", &self.diagnostics)?;
		state.serialize_field("stack", &stack)?;
		state.serialize_field("tx", &self.tx)?;
		state.serialize_field("session", &self.session)?;
		state.end()
	}
}

struct StackWithIterators<'a>(&'a InvocationResult);

impl Serialize for StackWithIterators<'_> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let mut sequence = serializer.serialize_seq(Some(self.0.stack.len()))?;
		for (index, item) in self.0.stack.iter().enumerate() {
			let id = self.0.iterator_id(index);
			let expansion = self.0.iterator_expansion(index);
			if id.is_some() || expansion.is_some() {
				sequence.serialize_element(&InteropWireItem { id, expansion })?;
			} else {
				sequence.serialize_element(item)?;
			}
		}
		sequence.end()
	}
}

struct InteropWireItem<'a> {
	id: Option<&'a str>,
	expansion: Option<&'a IteratorExpansion>,
}

impl Serialize for InteropWireItem<'_> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let fields = 1
			+ 2 * usize::from(self.id.is_some())
			+ self.expansion.map_or(0, |v| 1 + usize::from(v.truncated));
		let mut state = serializer.serialize_struct("InteropInterface", fields)?;
		state.serialize_field("type", "InteropInterface")?;
		if let Some(id) = self.id {
			state.serialize_field("id", id)?;
			state.serialize_field("interface", "IIterator")?;
		}
		if let Some(expansion) = self.expansion {
			state.serialize_field("iterator", &expansion.values)?;
			if expansion.truncated {
				state.serialize_field("truncated", &true)?;
			}
		}
		state.end()
	}
}

// NeoGo wraps the entry script in a list and omits the value of deleted
// keys. Normalize these shapes before either the saved-report or RPC decoder
// runs. The node model has one root and uses an empty string for no value.
fn normalize_diagnostics(raw: &mut Value) -> Result<(), &'static str> {
	if let Some(root) = raw.get_mut("invokedcontracts")
		&& let Value::Array(roots) = root
	{
		*root = match roots.len() {
			0 => Value::Null,
			1 if roots[0].is_object() => roots.pop().expect("one root"),
			1 => return Err("Expected an invocation root object"),
			_ => return Err("Multiple invocation roots cannot be represented"),
		};
	}
	if let Some(Value::Array(changes)) = raw.get_mut("storagechanges") {
		for change in changes {
			if change.get("state").and_then(Value::as_str) == Some("Deleted")
				&& change["value"].is_null()
			{
				change["value"] = Value::String(String::new());
			}
		}
	}
	Ok(())
}

// The upstream diagnostic decoder filters invalid rows. Keep the exact RPC
// structure until every nested call and storage entry has been checked.
#[derive(Deserialize)]
struct WireDiagnostics {
	invokedcontracts: Option<WireCall>,
	#[serde(default)]
	storagechanges: Vec<StorageChange>,
}

#[derive(Deserialize)]
struct WireCall {
	hash: primitive_types::H160,
	#[serde(default)]
	call: Vec<WireCall>,
}

impl From<WireCall> for InvokedContract {
	fn from(call: WireCall) -> Self {
		Self {
			hash: crate::neo_types::uint160_from_script_hash(&call.hash),
			call: call.call.into_iter().map(Into::into).collect(),
		}
	}
}

impl InvocationResult {
	/// Check live RPC results without changing the tolerant deserializer for
	/// previously stored invocation reports.
	pub(crate) fn from_rpc_value(method: &str, value: Value) -> Result<Self, String> {
		let Value::Object(mut fields) = value else {
			return Err("Expected an invocation result object".into());
		};
		if fields.get("exception").is_some_and(|v| !v.is_null() && !v.is_string()) {
			return Err("Expected a string or null for invocation exception".into());
		}
		let notifications = match fields.remove("notifications") {
			None | Some(Value::Null) => Vec::new(),
			Some(rows) => serde_json::from_value::<Vec<WireNotification>>(rows)
				.map_err(|e| format!("Invalid invocation notifications: {e}"))?
				.into_iter()
				.map(Into::into)
				.collect(),
		};
		let diagnostics = match fields.remove("diagnostics") {
			None | Some(Value::Null) => None,
			Some(mut raw) => {
				normalize_diagnostics(&mut raw)
					.map_err(|err| format!("Invalid invocation diagnostics: {err}"))?;
				let wire: WireDiagnostics = serde_json::from_value(raw)
					.map_err(|err| format!("Invalid invocation diagnostics: {err}"))?;
				Some(Diagnostics {
					invoked_contracts: wire.invokedcontracts.map(Into::into),
					storage_changes: wire.storagechanges,
				})
			},
		};
		if fields.get("session").is_some_and(|v| !v.is_null() && !v.is_string()) {
			return Err("Expected a string or null for invocation session".into());
		}
		let mut result = decode_result(fields, Source::Rpc)?;
		// Compact function results can still answer read-only queries.
		if method != "invokefunction"
			&& result.state.final_name().is_some()
			&& result.gas_consumed.is_empty()
		{
			return Err("Missing gasconsumed for a completed invocation".into());
		}
		result.notifications = notifications;
		result.diagnostics = diagnostics;
		Ok(result)
	}

	// constructor and helper methods
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		script: String,
		state: neo3_vm::VmState,
		gas_consumed: String,
		exception: Option<String>,
		notifications: Vec<Notification>,
		diagnostics: Option<Diagnostics>,
		stack: Vec<StackItem>,
		tx: Option<String>,
		session_id: Option<String>,
	) -> Self {
		Self::from(RpcInvokeResult {
			script,
			state,
			gas_consumed,
			stack,
			notifications,
			diagnostics,
			tx,
			exception,
			session: session_id,
		})
	}

	/// Only a HALT result without an exception is a successful invocation.
	pub fn has_state_fault(&self) -> bool {
		self.state != neo3_vm::VmState::Halt || self.exception.is_some()
	}

	/// Check a single NEP-11 or NEP-17 transfer whose return value is on the stack.
	/// A clean halt alone does not imply that the contract accepted the transfer.
	/// This does not check the recipient or confirm persistence.
	pub fn require_transfer_success(&self) -> Result<(), TypeError> {
		if self.has_state_fault() {
			return Err(TypeError::Transaction(format!(
				"Transfer simulation failed ({:?}): {}",
				self.state,
				self.exception.as_deref().unwrap_or("no VM exception supplied")
			)));
		}
		Self::require_transfer_stack(&self.stack)
	}

	pub(crate) fn require_transfer_stack(stack: &[StackItem]) -> Result<(), TypeError> {
		match stack {
			[StackItem::Boolean(true)] => Ok(()),
			[StackItem::Boolean(false)] => Err(TypeError::Transaction(
				"Transfer rejected by token contract (returned false)".into(),
			)),
			_ => Err(TypeError::UnexpectedReturnType(
				"Expected one Boolean from token transfer".into(),
			)),
		}
	}

	/// The VM state in the SDK's upper-case RPC form.
	#[must_use]
	pub fn vm_state(&self) -> NeoVMStateType {
		self.state
	}

	/// Returns the session iterator id of the top-level stack item at `index`.
	pub fn iterator_id(&self, index: usize) -> Option<&str> {
		match self.stack.get(index)? {
			StackItem::Interop(_) | StackItem::Iterator(_) => {
				self.iterator_ids.get(index)?.as_deref()
			},
			_ => None,
		}
	}

	/// Return preloaded values for this iterator. An empty expansion and
	/// an absent expansion are distinct RPC responses.
	#[must_use]
	pub fn iterator_expansion(&self, index: usize) -> Option<&IteratorExpansion> {
		match self.stack.get(index)? {
			StackItem::Interop(_) | StackItem::Iterator(_) => self.iterator_expansions.get(&index),
			_ => None,
		}
	}

	/// Replaces the per-stack-item session iterator ids.
	#[must_use]
	pub fn with_iterator_ids(mut self, iterator_ids: Vec<Option<String>>) -> Self {
		self.iterator_ids = iterator_ids;
		self
	}

	/// Returns the reported GAS in base units, or `None` when omitted.
	///
	/// Integer text is already in base units. Decimal text is measured in GAS.
	///
	/// # Errors
	///
	/// Returns an error for malformed, negative or out-of-range amounts.
	///
	/// ```
	/// use neo3::InvocationResult;
	/// let result: InvocationResult = serde_json::from_str(r#"{"state":"HALT"}"#)?;
	/// assert_eq!(result.gas_consumed_units()?, None);
	/// assert_eq!(result.clone().with_gas_consumed("0").gas_consumed_units()?, Some(0));
	/// assert_eq!(result.with_gas_consumed("0.00000001").gas_consumed_units()?, Some(1));
	/// # Ok::<(), Box<dyn std::error::Error>>(())
	/// ```
	pub fn gas_consumed_units(&self) -> Result<Option<i64>, crate::neo_builder::TransactionError> {
		if self.gas_consumed.is_empty() {
			Ok(None)
		} else {
			crate::neo_builder::parse_gas_consumed(&self.gas_consumed).map(Some)
		}
	}

	/// Sets the consumed GAS, as the decimal text the node reports.
	#[must_use]
	pub fn with_gas_consumed(mut self, gas_consumed: impl Into<String>) -> Self {
		self.result.gas_consumed = gas_consumed.into();
		self
	}

	/// Replaces the result stack and discards iterator IDs and expansions from the old stack.
	#[must_use]
	pub fn with_stack(mut self, stack: Vec<StackItem>) -> Self {
		self.result.stack = stack;
		self.iterator_ids.clear();
		self.iterator_expansions.clear();
		self
	}

	pub fn get_first_stack_item(&self) -> Result<&StackItem, TypeError> {
		if self.stack.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
                "The stack is empty. This means that no items were left on the NeoVM stack after this invocation."
                    .to_string(),
            ));
		}
		self.get_stack_item(0)
	}

	pub fn get_stack_item(&self, index: usize) -> Result<&StackItem, TypeError> {
		if index >= self.stack.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"There were only {} items left on the NeoVM stack after this invocation",
				self.stack.len()
			)));
		}
		Ok(&self.stack[index])
	}

	pub fn get_first_notification(&self) -> Result<&Notification, TypeError> {
		if self.notifications.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"No notifications have been sent in this invocation.".to_string(),
			));
		}
		self.get_notification(0)
	}

	pub fn get_notification(&self, index: usize) -> Result<&Notification, TypeError> {
		if index >= self.notifications.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"Only {} notifications have been sent in this invocation. Tried to access index {} in the invocation result.",
				self.notifications.len(),
				index
			)));
		}
		Ok(&self.notifications[index])
	}
}

impl Default for InvocationResult {
	fn default() -> Self {
		Self::from(RpcInvokeResult {
			script: "0001020304".to_string(),
			state: neo3_vm::VmState::Halt,
			gas_consumed: "0".to_string(),
			stack: Vec::new(),
			notifications: Vec::new(),
			diagnostics: None,
			tx: None,
			exception: None,
			session: None,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3_primitives::UInt160;

	#[test]
	fn saved_invocations_use_rpc_state_names_and_accept_legacy_case() {
		for name in ["HALT", "FAULT", "BREAK", "NONE"] {
			let legacy = serde_json::json!({"state": name.to_ascii_lowercase()});
			let result: InvocationResult = serde_json::from_value(legacy).unwrap();
			let wire = serde_json::to_value(&result).unwrap();
			assert_eq!(wire["state"], name);
			assert_eq!(
				serde_json::from_value::<InvocationResult>(wire).unwrap().state,
				result.state
			);
		}
	}

	#[test]
	fn deserialize_missing_state_defaults_to_none() {
		let result: InvocationResult =
			serde_json::from_str(r#"{"script":"00","gasconsumed":"1","stack":[]}"#).unwrap();
		assert_eq!(result.state, neo3_vm::VmState::None);
	}

	#[test]
	fn deserialize_empty_state_is_none() {
		let result: InvocationResult =
			serde_json::from_str(r#"{"script":"00","state":"","gasconsumed":"1","stack":[]}"#)
				.unwrap();
		assert_eq!(result.state, neo3_vm::VmState::None);
	}

	#[test]
	fn non_halt_states_are_treated_as_faults() {
		let mut result = InvocationResult::new(
			String::new(),
			neo3_vm::VmState::Halt,
			"0".to_string(),
			None,
			vec![],
			None,
			vec![],
			None,
			None,
		);
		for state in [neo3_vm::VmState::None, neo3_vm::VmState::Break, neo3_vm::VmState::Fault] {
			result.state = state;
			assert!(result.has_state_fault());
		}

		result.state = neo3_vm::VmState::Halt;
		assert!(!result.has_state_fault());
	}

	#[test]
	fn saved_reports_preserve_missing_amounts_and_exact_events() {
		use serde_json::json;
		let raw = json!({"state":"HALT","notifications":[
			{"contract":primitive_types::H160::zero(),"eventname":"Valid","state":{"type":"Integer","value":9007199254740993u64}},
			{"contract":primitive_types::H160::zero(),"eventname":"Invalid","state":{"type":"Integer","value":0.75}}
		]});
		let result: InvocationResult = serde_json::from_value(raw).unwrap();
		assert_eq!(result.gas_consumed_units().unwrap(), None);
		let saved: InvocationResult =
			serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
		assert_eq!(saved, result);
		assert_eq!(saved.clone().with_gas_consumed("0").gas_consumed_units().unwrap(), Some(0));
		assert!(saved.with_gas_consumed("1.000000001").gas_consumed_units().is_err());
		assert_eq!(result.notifications.len(), 1);
		assert_eq!(result.notifications[0].state, StackItem::Integer(9007199254740993));
		for gas in [json!(1.5), json!(false), json!(-1), json!(u64::MAX)] {
			assert!(
				serde_json::from_value::<InvocationResult>(json!({"gasconsumed":gas})).is_err()
			);
		}
	}

	#[test]
	fn exact_rpc_integers_at_deeply_nested_positions() {
		let raw = format!(
			r#"{{"stack":[{}{{"type":"Integer","value":"42"}}{}]}}"#,
			r#"{"type":"Array","value":["#.repeat(60),
			"]}".repeat(60)
		);
		let result =
			InvocationResult::from_rpc_value("invokefunction", serde_json::from_str(&raw).unwrap())
				.unwrap();
		let mut item = &result.stack[0];
		for _ in 0..60 {
			let StackItem::Array(children) = item else { panic!("Missing child") };
			item = &children[0];
		}
		assert_eq!(item, &StackItem::Integer(42));
	}

	#[test]
	fn exact_rpc_integers_reject_lossy_conversion_at_every_position() {
		use serde_json::json;
		let boundary = num_bigint::BigInt::from(1) << 255usize;
		for value in [
			json!(1.75),
			json!(1.0),
			json!(-1.2),
			json!(1e20),
			json!("1_0"),
			json!("+1"),
			json!(boundary.to_string()),
			json!((-&boundary - 1u8).to_string()),
			json!("1".repeat(1024)),
		] {
			let integer = json!({"type":"Integer","value":value});
			let nested = json!({"type":"Struct","value":[{"type":"Map","value":[
				{"key":{"type":"Integer","value":"1"},"value":integer}]}]});
			for raw in [
				json!({"state":"HALT","stack":[integer]}),
				json!({"state":"HALT","stack":[nested]}),
				json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[nested]}]}),
				json!({"state":"HALT","notifications":[{"contract":primitive_types::H160::zero(),
					"eventname":"Transfer","state":nested}]}),
			] {
				let result = InvocationResult::from_rpc_value("invokefunction", raw);
				assert!(result.is_err(), "{value} became {result:?}");
			}
			assert!(decode_iterator_values(json!([nested])).is_err());
		}
	}

	#[test]
	fn exact_rpc_integers_round_trip_both_signed_bounds_and_unsigned_numbers() {
		use serde_json::json;
		let bound = num_bigint::BigInt::from(1) << 255usize;
		for n in [
			json!((-&bound).to_string()),
			json!((&bound - 1u8).to_string()),
			json!(u64::MAX),
			json!(i64::MIN),
			json!(-1),
			json!(0),
		] {
			let text = n.as_str().map(str::to_owned).unwrap_or_else(|| n.to_string());
			let item = json!({"type":"Integer","value":n});
			let wire = json!({"state":"HALT","stack":[item],"gasconsumed":"0",
				"notifications":[{"contract":primitive_types::H160::zero(),"eventname":"Value","state":item}]});
			let result = InvocationResult::from_rpc_value("invokefunction", wire).unwrap();
			assert_eq!(result.stack[0].to_bigint().unwrap().to_string(), text);
			let saved = serde_json::to_value(&result).unwrap();
			assert_eq!(saved["stack"][0]["value"], text);
			assert_eq!(saved["notifications"][0]["state"]["value"], text);
			let parsed = serde_json::from_value::<InvocationResult>(saved).unwrap();
			assert_eq!(result.stack, parsed.stack);
			assert_eq!(result.notifications, parsed.notifications);
		}
	}

	#[test]
	fn exact_rpc_maps_only_accept_distinct_primitive_keys() {
		use serde_json::json;
		let make = |key: Value| json!({"key":key,"value":{"type":"Any"}});
		let decode = |pairs: Value| decode_iterator_values(json!([{"type":"Map","value":pairs}]));
		for key in [
			json!({"type":"Any"}),
			json!({"type":"Pointer","value":1}),
			json!({"type":"Array","value":[]}),
			json!({"type":"Buffer","value":"AA=="}),
			json!({"type":"ByteString","value":"AAAA".repeat(22)}),
		] {
			assert!(decode(json!([make(key)])).is_err());
		}
		let one = make(json!({"type":"Integer","value":"1"}));
		let same = make(json!({"type":"Integer","value":1}));
		assert!(decode(json!([one, same])).is_err());
		let other = make(json!({"type":"Boolean","value":true}));
		let items = decode(json!([other, one])).unwrap();
		assert_eq!(serde_json::to_value(items).unwrap()[0]["value"], json!([other, one]));
	}

	#[test]
	fn rpc_rejects_unknown_types_in_notification_state() {
		let value = serde_json::json!({"state":"HALT","gasconsumed":"0","notifications":[{
			"contract":primitive_types::H160::zero(),"eventname":"Transfer",
			"state":{"type":"Array","value":[{"type":"FutureType","value":"x"}]}
		}]});
		assert!(InvocationResult::from_rpc_value("invokefunction", value).is_err());
	}

	#[test]
	fn rpc_rejects_unknown_types_in_nested_stack_items_and_iterator_values() {
		use serde_json::json;
		let unknown = json!({"type":"FutureType","value":"text"});
		for item in [
			unknown.clone(),
			json!({"type":"Array","value":[{"type":"Struct","value":[unknown]}]}),
			json!({"type":"Map","value":[{"key":unknown,"value":{"type":"Any"}}]}),
			json!({"type":"Map","value":[{"key":{"type":"Integer","value":"2"},"value":unknown}]}),
		] {
			let raw = json!({"state":"HALT","stack":[item]});
			assert!(serde_json::from_value::<InvocationResult>(raw.clone()).is_ok());
			assert!(InvocationResult::from_rpc_value("invokefunction", raw).is_err());
			let expanded = json!({"stack":[{"type":"InteropInterface","iterator":[item]}]});
			assert!(serde_json::from_value::<InvocationResult>(expanded).is_err());
		}
	}

	#[test]
	fn rpc_rejects_misleading_null_and_iterator_metadata() {
		use serde_json::json;
		for item in [
			json!({"type":"Any","value":"not null"}),
			json!({"type":"InteropInterface","id":false,"iterator":[]}),
		] {
			let raw = json!({"state":"HALT","stack":[item]});
			assert!(InvocationResult::from_rpc_value("invokefunction", raw).is_err());
		}
		let valid = json!({"state":"HALT","stack":[{"type":"Any","value":null}]});
		let parsed = InvocationResult::from_rpc_value("invokefunction", valid).unwrap();
		assert_eq!(parsed.stack, [StackItem::Null]);
	}

	#[test]
	fn expanded_iterators_roundtrip_with_their_stack_positions() {
		let stack = serde_json::json!([
			{"type":"Integer","value":"3"},
			{"type":"InteropInterface","iterator":[]},
			{"type":"InteropInterface","iterator":[{"type":"Integer","value":"7"}],"truncated":true},
			{"type":"InteropInterface","interface":"IIterator","id":"it","iterator":[{"type":"Boolean","value":false}]}
		]);
		let wire = serde_json::json!({"state":"HALT","session":"s","stack":stack});
		let result: InvocationResult = serde_json::from_value(wire).unwrap();
		assert_eq!(result.iterator_id(3), Some("it"));
		assert_eq!(serde_json::to_value(&result).unwrap()["stack"], stack);
		let replaced = result.with_stack(vec![StackItem::Interop(0); 4]);
		assert_eq!(
			serde_json::to_value(replaced).unwrap()["stack"][1],
			serde_json::json!({"type":"InteropInterface"})
		);
	}

	#[test]
	fn session_iterator_ids_survive_the_roundtrip() {
		let wire = serde_json::json!({
			"script": "00",
			"state": "HALT",
			"gasconsumed": "1",
			"session": "session-1",
			"stack": [
				{"type": "InteropInterface", "id": "iter-1", "interface": "IIterator"},
				{"type": "Integer", "value": "5"}
			]
		});
		let result: InvocationResult = serde_json::from_value(wire.clone()).unwrap();
		assert_eq!(result.iterator_id(0), Some("iter-1"));
		assert_eq!(result.iterator_id(1), None);
		assert_eq!(result.iterator_id(2), None);
		assert_eq!(result.stack, vec![StackItem::Interop(0), StackItem::Integer(5)]);
		// The VM state is the node's type, read from either letter case.
		assert_eq!(result.state, neo3_vm::VmState::Halt);
		assert_eq!(result.vm_state(), NeoVMStateType::Halt);

		// The ids are not part of the stack values themselves.
		assert_eq!(
			serde_json::to_value(&result.stack).unwrap(),
			serde_json::json!([{"type": "InteropInterface"}, {"type": "Integer", "value": "5"}])
		);
		// Serializing the whole result restores the session envelopes.
		let rendered = serde_json::to_value(&result).unwrap();
		assert_eq!(rendered["stack"], wire["stack"]);
		assert_eq!(rendered["session"], "session-1");
	}

	#[test]
	fn replacing_the_stack_does_not_reuse_old_iterator_ids() {
		let mut result: InvocationResult = serde_json::from_value(serde_json::json!({
			"stack": [{"type": "InteropInterface", "id": "previous"}]
		}))
		.unwrap();
		result.stack[0] = StackItem::Integer(1);
		assert_eq!(result.iterator_id(0), None);
		let result = result.with_stack(vec![StackItem::Interop(0)]);
		assert_eq!(result.iterator_id(0), None);
		let wire = serde_json::to_value(result).unwrap();
		assert!(wire["stack"][0].get("id").is_none());
	}

	#[test]
	fn invalid_result_or_stack_shape_is_not_an_empty_success() {
		for malformed in
			["null", "[]", "42", r#"{"state":"HALT","stack":{}}"#, r#"{"stack":"bad"}"#]
		{
			assert!(serde_json::from_str::<InvocationResult>(malformed).is_err(), "{malformed}");
		}
		for empty in [r#"{}"#, r#"{"stack":null}"#, r#"{"stack":[]}"#] {
			assert!(serde_json::from_str::<InvocationResult>(empty).unwrap().stack.is_empty());
		}
	}

	#[test]
	fn numeric_iterator_ids_are_read_as_text() {
		let result: InvocationResult = serde_json::from_value(serde_json::json!({
			"stack": [{"type": "InteropInterface", "id": 7}]
		}))
		.unwrap();
		assert_eq!(result.iterator_id(0), Some("7"));
	}

	#[test]
	fn non_iterator_stack_items_never_record_an_id() {
		let result: InvocationResult = serde_json::from_value(serde_json::json!({
			"stack": [{"type": "ByteString", "value": "AQ==", "id": "not-an-iterator"}]
		}))
		.unwrap();
		assert_eq!(result.iterator_ids, vec![None]);
	}

	#[test]
	fn neo_go_diagnostics_preserve_nested_calls_and_deletions() {
		let hash = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
		let wire = serde_json::json!({
			"state":"HALT","gasconsumed":"42","script":"EQ==",
			"diagnostics":{
				"invokedcontracts":[{"hash":hash,"call":[{"hash":hash}]}],
				"storagechanges":[
					{"state":"Deleted","key":"AQ=="},
					{"state":"Deleted","key":"Ag==","value":null},
					{"state":"Added","key":"Aw==","value":""},
					{"state":"Changed","key":"BA==","value":"BQ=="}
				]
			}
		});
		let live = InvocationResult::from_rpc_value("invokescript", wire.clone()).unwrap();
		let saved: InvocationResult = serde_json::from_value(wire.clone()).unwrap();
		assert_eq!(live, saved);
		let diag = live.diagnostics.as_ref().unwrap();
		let root = diag.invoked_contracts.as_ref().unwrap();
		assert_eq!(root.call[0].hash, UInt160::parse(hash).unwrap());
		assert_eq!(diag.storage_changes.len(), 4);
		assert_eq!(diag.storage_changes[0].state, "Deleted");
		assert_eq!(diag.storage_changes[0].value, "");
		assert_eq!(diag.storage_changes[3].value, "BQ==");
		let mut empty = wire;
		empty["diagnostics"]["invokedcontracts"] = serde_json::json!([]);
		let result = InvocationResult::from_rpc_value("invokescript", empty).unwrap();
		assert!(result.diagnostics.as_ref().unwrap().invoked_contracts.is_none());
	}

	#[test]
	fn notifications_and_diagnostics_are_the_node_models() {
		let contract = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
		let wire = serde_json::json!({
			"script": "00",
			"state": "HALT",
			"gasconsumed": "0.0984060",
			"notifications": [
				{
					"contract": contract,
					"eventname": "Transfer",
					"state": {"type": "Integer", "value": "1"}
				}
			],
			"diagnostics": {
				"invokedcontracts": {
					"hash": contract,
					"call": []
				},
				"storagechanges": [
					{"state": "Changed", "key": "AQ==", "value": "Ag=="}
				]
			}
		});
		let result: InvocationResult = serde_json::from_value(wire.clone()).unwrap();

		// The decimal gas report is kept as text.
		assert_eq!(result.gas_consumed, "0.0984060");
		assert_eq!(result.notifications.len(), 1);
		assert_eq!(result.notifications[0].contract, UInt160::parse(contract).unwrap());
		assert_eq!(result.notifications[0].event_name, "Transfer");
		let diagnostics = result.diagnostics.as_ref().unwrap();
		assert_eq!(diagnostics.storage_changes[0].state, "Changed");
		assert_eq!(diagnostics.invoked_contracts.as_ref().unwrap().call.len(), 0);

		// The node models render their own wire form (an empty `call` list is omitted).
		let rendered = serde_json::to_value(&result).unwrap();
		assert_eq!(rendered["notifications"], wire["notifications"]);
		assert_eq!(rendered["diagnostics"]["invokedcontracts"]["hash"], contract);
		assert_eq!(
			rendered["diagnostics"]["storagechanges"],
			wire["diagnostics"]["storagechanges"]
		);
		assert_eq!(rendered["gasconsumed"], "0.0984060");
	}

	#[test]
	fn a_malformed_notification_is_skipped_like_the_node_does() {
		let result: InvocationResult = serde_json::from_value(serde_json::json!({
			"notifications": [{"eventname": "Transfer"}]
		}))
		.unwrap();
		assert!(result.notifications.is_empty());
	}
}
