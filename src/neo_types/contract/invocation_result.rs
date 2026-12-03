use std::hash::Hash;
use std::ops::{Deref, DerefMut};

use neo3_json::JToken;
use neo3_rpc_client::models::RpcInvokeResult;
use serde::ser::{SerializeSeq, SerializeStruct};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::TypeError;
use crate::neo_types::VmStateExt;
use neo3::prelude::StackItem;

/// The result of a contract invocation as reported by `invokefunction`.
///
/// The wire fields are the node's [`RpcInvokeResult`], reached through
/// `Deref`. Session iterators are the one value the node's [`StackItem`]
/// cannot carry: an `InteropInterface` stack item has no payload, while the
/// session needs its `id`. Those ids are kept in
/// [`iterator_ids`](Self::iterator_ids), aligned with `stack`, and are restored
/// onto the wire form on serialization.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct InvocationResult {
	/// The invocation result as the node's RPC client models it.
	pub result: RpcInvokeResult,
	/// Session iterator id per stack item, aligned with `stack`.
	pub iterator_ids: Vec<Option<String>>,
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
		Self { result, iterator_ids: Vec::new() }
	}
}

/// The VM state reported by `invokefunction` responses is the canonical
/// node type `neo3_vm::VmState`; the name `NeoVMStateType` is kept as a
/// facade alias so existing imports keep working.
pub use neo3_vm::VmState as NeoVMStateType;

/// Reads the node's invocation result from a buffered wire value.
///
/// The node's own codec refuses a response without `script`, `state` and
/// `gasconsumed`; an invocation that was never executed may omit them, so
/// they default here as they always did in the SDK.
fn decode_result(value: serde_json::Value) -> Result<RpcInvokeResult, String> {
	let script = string_field(&value, "script").unwrap_or_default();
	let state = value
		.get("state")
		.cloned()
		.and_then(|state| serde_json::from_value::<String>(state).ok())
		.map(|s| NeoVMStateType::from_rpc_str(&s))
		.unwrap_or(neo3_vm::VmState::None);
	let gas_consumed = match value.get("gasconsumed") {
		Some(serde_json::Value::String(text)) => text.clone(),
		Some(serde_json::Value::Number(number)) => number.to_string(),
		_ => "0".to_string(),
	};
	let exception = string_field(&value, "exception");
	let tx = string_field(&value, "tx");
	let session = string_field(&value, "session");

	let stack = match value.get("stack") {
		Some(serde_json::Value::Array(_)) => {
			serde_json::from_value::<Vec<StackItem>>(value["stack"].clone())
				.map_err(|err| format!("Invalid 'stack' field: {err}"))?
		},
		_ => Vec::new(),
	};

	// Notifications and diagnostics are decoded by the node models, through
	// the same lossy object parsing the node applies to its own responses.
	let mut notifications = Vec::new();
	if let Some(items) = value.get("notifications").and_then(serde_json::Value::as_array) {
		for item in items {
			let decoded = JToken::deserialize(item.clone())
				.ok()
				.as_ref()
				.and_then(JToken::as_object)
				.and_then(|obj| Notification::from_json(obj, &settings()).ok());
			notifications.extend(decoded);
		}
	}

	let diagnostics = value
		.get("diagnostics")
		.filter(|diagnostics| diagnostics.is_object())
		.and_then(|diagnostics| JToken::deserialize(diagnostics.clone()).ok())
		.as_ref()
		.and_then(JToken::as_object)
		.and_then(|obj| Diagnostics::from_json(obj).ok());

	Ok(RpcInvokeResult {
		script,
		state,
		gas_consumed,
		stack,
		notifications,
		diagnostics,
		tx,
		exception,
		session,
	})
}

fn settings() -> neo3_protocol::ProtocolSettings {
	neo3_protocol::ProtocolSettings::default_settings()
}

fn string_field(value: &serde_json::Value, field: &str) -> Option<String> {
	value.get(field)?.as_str().map(str::to_string)
}

impl<'de> Deserialize<'de> for InvocationResult {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		// Iterator ids only exist on the wire; buffer the response so they can be
		// lifted out of `stack` before the stack items are decoded.
		let value = serde_json::Value::deserialize(deserializer)?;
		let iterator_ids = iterator_ids_from_value(&value);
		let result = decode_result(value).map_err(serde::de::Error::custom)?;
		Ok(Self { result, iterator_ids })
	}
}

/// Returns the session iterator id carried by each top-level stack item.
fn iterator_ids_from_value(value: &serde_json::Value) -> Vec<Option<String>> {
	value
		.get("stack")
		.and_then(serde_json::Value::as_array)
		.map(|stack| stack.iter().map(iterator_id_from_value).collect())
		.unwrap_or_default()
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
		let stack = StackWithIteratorIds { items: &self.stack, iterator_ids: &self.iterator_ids };
		let mut state = serializer.serialize_struct("InvocationResult", 9)?;
		state.serialize_field("script", &self.script)?;
		state.serialize_field("state", &self.state)?;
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

/// A stack rendered with the session iterator ids restored.
struct StackWithIteratorIds<'a> {
	items: &'a [StackItem],
	iterator_ids: &'a [Option<String>],
}

impl Serialize for StackWithIteratorIds<'_> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let mut sequence = serializer.serialize_seq(Some(self.items.len()))?;
		for (item, id) in self.items.iter().zip(self.iterator_ids.iter()) {
			let item = SessionStackItem { item, id: id.as_deref() };
			sequence.serialize_element(&item)?;
		}
		// Extra items without a recorded id keep the plain stack item form.
		for item in self.items.iter().skip(self.iterator_ids.len()) {
			sequence.serialize_element(item)?;
		}
		sequence.end()
	}
}

/// The `InteropInterface` envelope of a session iterator.
struct InteropWireItem<'a> {
	id: &'a str,
}

impl Serialize for InteropWireItem<'_> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let mut state = serializer.serialize_struct("InteropInterface", 3)?;
		state.serialize_field("type", "InteropInterface")?;
		state.serialize_field("id", self.id)?;
		state.serialize_field("interface", "IIterator")?;
		state.end()
	}
}

/// One stack item, with its session id when it is an iterator handle.
struct SessionStackItem<'a> {
	item: &'a StackItem,
	id: Option<&'a str>,
}

impl Serialize for SessionStackItem<'_> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		match (self.item, self.id) {
			(StackItem::Interop(_) | StackItem::Iterator(_), Some(id)) => {
				InteropWireItem { id }.serialize(serializer)
			},
			_ => self.item.serialize(serializer),
		}
	}
}

impl InvocationResult {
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

	pub fn has_state_fault(&self) -> bool {
		self.state != neo3_vm::VmState::Halt
	}

	/// The VM state in the SDK's upper-case RPC form.
	#[must_use]
	pub fn vm_state(&self) -> NeoVMStateType {
		self.state
	}

	/// Returns the session iterator id of the top-level stack item at `index`.
	pub fn iterator_id(&self, index: usize) -> Option<&str> {
		self.iterator_ids.get(index).and_then(Option::as_deref)
	}

	/// Replaces the per-stack-item session iterator ids.
	#[must_use]
	pub fn with_iterator_ids(mut self, iterator_ids: Vec<Option<String>>) -> Self {
		self.iterator_ids = iterator_ids;
		self
	}

	/// Sets the consumed GAS, as the decimal text the node reports.
	#[must_use]
	pub fn with_gas_consumed(mut self, gas_consumed: impl Into<String>) -> Self {
		self.result.gas_consumed = gas_consumed.into();
		self
	}

	/// Replaces the result stack.
	#[must_use]
	pub fn with_stack(mut self, stack: Vec<StackItem>) -> Self {
		self.result.stack = stack;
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
