use std::{
	collections::HashMap,
	hash::{Hash, Hasher},
};

use primitive_types::H160;
use serde::ser::{SerializeSeq, SerializeStruct};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::TypeError;
use neo3::prelude::{ContractParameter, StackItem, deserialize_script_hash, serialize_script_hash};

/// The result of a contract invocation as reported by `invokefunction`.
///
/// Every field is the JSON-RPC wire form. Session iterators are the one value
/// the node's [`StackItem`] cannot carry: an `InteropInterface` stack item has
/// no payload, while the session needs its `id`. Those ids are kept in
/// [`iterator_ids`](Self::iterator_ids), aligned with `stack`, and are restored
/// onto the wire form on serialization.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct InvocationResult {
	pub script: String,
	pub state: NeoVMStateType,
	pub gas_consumed: String,
	pub exception: Option<String>,
	pub notifications: Option<Vec<Notification>>,
	pub diagnostics: Option<Diagnostics>,
	pub stack: Vec<StackItem>,
	pub tx: Option<String>,
	pub pending_signature: Option<PendingSignature>,
	pub session_id: Option<String>,
	/// Session iterator id per stack item, aligned with `stack`.
	pub iterator_ids: Vec<Option<String>>,
}

/// The wire fields of [`InvocationResult`]; the reading half of its serde form.
#[derive(Deserialize)]
struct InvocationResultWire {
	#[serde(default)]
	pub script: String,
	#[serde(default)]
	pub state: NeoVMStateType,
	#[serde(rename = "gasconsumed", default = "default_gas_consumed")]
	pub gas_consumed: String,
	#[serde(default)]
	pub exception: Option<String>,
	#[serde(default)]
	pub notifications: Option<Vec<Notification>>,
	#[serde(default)]
	pub diagnostics: Option<Diagnostics>,
	#[serde(default)]
	pub stack: Vec<StackItem>,
	#[serde(default)]
	pub tx: Option<String>,
	#[serde(rename = "pendingsignature", default)]
	pub pending_signature: Option<PendingSignature>,
	#[serde(rename = "session", default)]
	pub session_id: Option<String>,
}

fn default_gas_consumed() -> String {
	"0".to_string()
}

impl<'de> Deserialize<'de> for InvocationResult {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		// Iterator ids only exist on the wire; buffer the response so they can be
		// lifted out of `stack` before the stack items are decoded.
		let value = serde_json::Value::deserialize(deserializer)?;
		let iterator_ids = iterator_ids_from_value(&value);
		let InvocationResultWire {
			script,
			state,
			gas_consumed,
			exception,
			notifications,
			diagnostics,
			stack,
			tx,
			pending_signature,
			session_id,
		} = InvocationResultWire::deserialize(value).map_err(serde::de::Error::custom)?;
		Ok(Self {
			script,
			state,
			gas_consumed,
			exception,
			notifications,
			diagnostics,
			stack,
			tx,
			pending_signature,
			session_id,
			iterator_ids,
		})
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
		let mut state = serializer.serialize_struct("InvocationResult", 10)?;
		state.serialize_field("script", &self.script)?;
		state.serialize_field("state", &self.state)?;
		state.serialize_field("gasconsumed", &self.gas_consumed)?;
		state.serialize_field("exception", &self.exception)?;
		state.serialize_field("notifications", &self.notifications)?;
		state.serialize_field("diagnostics", &self.diagnostics)?;
		state.serialize_field("stack", &stack)?;
		state.serialize_field("tx", &self.tx)?;
		state.serialize_field("pendingsignature", &self.pending_signature)?;
		state.serialize_field("session", &self.session_id)?;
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

/// The VM state reported by `invokefunction` responses is the SDK's shared
/// [`VMState`] type; the name `NeoVMStateType` is kept as a facade alias so
/// existing imports keep working.
pub use crate::neo_types::VMState as NeoVMStateType;

impl InvocationResult {
	// constructor and helper methods
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		script: String,
		state: NeoVMStateType,
		gas_consumed: String,
		exception: Option<String>,
		notifications: Option<Vec<Notification>>,
		diagnostics: Option<Diagnostics>,
		stack: Vec<StackItem>,
		tx: Option<String>,
		pending_signature: Option<PendingSignature>,
		session_id: Option<String>,
	) -> Self {
		Self {
			script,
			state,
			gas_consumed,
			exception,
			notifications,
			diagnostics,
			stack,
			tx,
			pending_signature,
			session_id,
			iterator_ids: Vec::new(),
		}
	}

	pub fn has_state_fault(&self) -> bool {
		!matches!(self.state, NeoVMStateType::Halt)
	}

	/// Returns the session iterator id of the top-level stack item at `index`.
	pub fn iterator_id(&self, index: usize) -> Option<&str> {
		self.iterator_ids.get(index).and_then(Option::as_deref)
	}

	/// Replaces the per-stack-item session iterator ids.
	pub fn with_iterator_ids(mut self, iterator_ids: Vec<Option<String>>) -> Self {
		self.iterator_ids = iterator_ids;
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
		let notifications = self
			.notifications
			.as_ref()
			.ok_or_else(|| TypeError::InvalidFormat("Notifications field is None".to_string()))?;

		if notifications.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"No notifications have been sent in this invocation.".to_string(),
			));
		}
		self.get_notification(0)
	}

	pub fn get_notification(&self, index: usize) -> Result<&Notification, TypeError> {
		let notifications = self
			.notifications
			.as_ref()
			.ok_or_else(|| TypeError::InvalidFormat("Notifications field is None".to_string()))?;

		if index >= notifications.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"Only {} notifications have been sent in this invocation. Tried to access index {} in the invocation result.",
				notifications.len(),
				index
			)));
		}
		Ok(&notifications[index])
	}
}

impl Default for InvocationResult {
	fn default() -> Self {
		Self {
			script: "0001020304".to_string(),
			state: NeoVMStateType::Halt,
			gas_consumed: default_gas_consumed(),
			exception: None,
			notifications: None,
			diagnostics: None,
			stack: vec![],
			tx: None,
			pending_signature: None,
			session_id: None,
			iterator_ids: Vec::new(),
		}
	}
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct PendingSignature {
	#[serde(rename = "type")]
	pub typ: String,
	pub data: String,
	pub items: HashMap<String, Item>,
	pub network: u32,
}

impl Hash for PendingSignature {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.typ.hash(state);
		self.data.hash(state);
		// self.items.hash(state);
		self.network.hash(state);
	}
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct Item {
	pub script: String,
	#[serde(default)]
	pub parameters: Vec<ContractParameter>,
	pub signatures: HashMap<String, String>,
}

impl Hash for Item {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.script.hash(state);
		self.parameters.hash(state);
		// self.signatures.hash(state);
	}
}

// Other structs like Diagnostics, Notification

// Diagnostics
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostics {
	#[serde(rename = "invokedcontracts")]
	pub invoked_contracts: InvokedContract,
	#[serde(rename = "storagechanges", default)]
	pub storage_changes: Vec<StorageChange>,
}

impl Diagnostics {
	pub fn new(invoked_contracts: InvokedContract, storage_changes: Vec<StorageChange>) -> Self {
		Self { invoked_contracts, storage_changes }
	}
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Hash, Clone)]
pub struct InvokedContract {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	pub hash: H160,
	#[serde(rename = "call", default)]
	pub invoked_contracts: Vec<InvokedContract>,
}

impl InvokedContract {
	pub fn new(hash: H160, invoked_contracts: Vec<InvokedContract>) -> Self {
		Self { hash, invoked_contracts }
	}

	pub fn new_hash(hash: H160) -> Self {
		Self { hash, invoked_contracts: vec![] }
	}
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct StorageChange {
	pub state: String,
	pub key: String,
	pub value: String,
}

impl StorageChange {
	pub fn new(state: String, key: String, value: String) -> Self {
		Self { state, key, value }
	}
}

// Notification
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Notification {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	pub contract: H160,
	#[serde(rename = "eventname")]
	pub event_name: String,
	pub state: StackItem,
	// pub payload: Vec<u8>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Hash)]
pub enum NotificationState {
	Failure,
	Success,
	Halt,
	Fault,
	Break,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn deserialize_missing_state_defaults_to_none() {
		let result: InvocationResult =
			serde_json::from_str(r#"{"script":"00","gasconsumed":"1","stack":[]}"#).unwrap();
		assert_eq!(result.state, NeoVMStateType::None);
	}

	#[test]
	fn deserialize_empty_state_is_none() {
		let result: InvocationResult =
			serde_json::from_str(r#"{"script":"00","state":"","gasconsumed":"1","stack":[]}"#)
				.unwrap();
		assert_eq!(result.state, NeoVMStateType::None);
	}

	#[test]
	fn non_halt_states_are_treated_as_faults() {
		let mut result = InvocationResult { state: NeoVMStateType::None, ..Default::default() };
		assert!(result.has_state_fault());

		result.state = NeoVMStateType::Break;
		assert!(result.has_state_fault());

		result.state = NeoVMStateType::Fault;
		assert!(result.has_state_fault());

		result.state = NeoVMStateType::Halt;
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
}
