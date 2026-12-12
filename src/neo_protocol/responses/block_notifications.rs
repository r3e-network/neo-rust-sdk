//! Notifications grouped by N3 execution trigger.
use super::{deserialize_rpc_hash, deserialize_rpc_script_hash};
use crate::neo_types::StackItem;
use neo3_primitives::TriggerType;
use primitive_types::{H160, H256};
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

/// An event emitted by a transaction or a block's persistence hooks.
/// All hashes are in RPC display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainedNotification {
	/// Block hash for persistence hooks and transaction ID for application events.
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	pub container: H256,
	/// Emitting contract.
	#[serde(deserialize_with = "deserialize_rpc_script_hash")]
	pub contract: H160,
	/// Exact event name.
	#[serde(rename = "eventname", alias = "name")]
	pub event_name: String,
	/// Typed notification payload.
	#[serde(deserialize_with = "crate::neo_types::deserialize_event_state")]
	pub state: StackItem,
}

/// Optional exact matches for block notifications. Both conditions must hold.
#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotificationFilter {
	/// Contract script hash in RPC display order.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub contract: Option<H160>,
	/// Case-sensitive event name of 1 to 32 UTF-8 bytes.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
}

impl NotificationFilter {
	pub(crate) fn validate(&self) -> Result<(), &'static str> {
		if self.name.as_ref().is_some_and(|name| name.is_empty() || name.len() > 32) {
			return Err("Event names must contain 1 to 32 UTF-8 bytes");
		}
		Ok(())
	}

	/// Whether an event matches both supplied conditions.
	#[must_use]
	pub fn matches(&self, event: &ContainedNotification) -> bool {
		self.contract.is_none_or(|c| c == event.contract)
			&& self.name.as_ref().is_none_or(|s| s == &event.event_name)
	}
}

/// Notifications from halted executions, in the groups returned by NeoGo.
/// Empty groups are omitted on the wire. No matches serialize as `{}`.
#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockNotifications {
	/// Notifications before transaction execution.
	#[serde(rename = "onpersist", skip_serializing_if = "Vec::is_empty")]
	pub on_persist: Vec<ContainedNotification>,
	/// Notifications in block transaction order.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub application: Vec<ContainedNotification>,
	/// Notifications after transaction execution.
	#[serde(rename = "postpersist", skip_serializing_if = "Vec::is_empty")]
	pub post_persist: Vec<ContainedNotification>,
}

// Require an object and a single array per trigger. Deriving Deserialize with
// three defaulted fields would also accept [] as a successful empty response.
impl<'de> Deserialize<'de> for BlockNotifications {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		struct Groups;
		impl<'de> Visitor<'de> for Groups {
			type Value = BlockNotifications;

			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("a notification object grouped by execution trigger")
			}

			fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
				let mut before = None;
				let mut transactions = None;
				let mut after = None;
				while let Some(key) = map.next_key::<String>()? {
					let (slot, name) = match key.as_str() {
						"onpersist" => (&mut before, "onpersist"),
						"application" => (&mut transactions, "application"),
						"postpersist" => (&mut after, "postpersist"),
						_ => {
							return Err(A::Error::unknown_field(
								&key,
								&["onpersist", "application", "postpersist"],
							));
						},
					};
					if slot.is_some() {
						return Err(A::Error::duplicate_field(name));
					}
					*slot = Some(map.next_value()?);
				}
				Ok(BlockNotifications {
					on_persist: before.unwrap_or_default(),
					application: transactions.unwrap_or_default(),
					post_persist: after.unwrap_or_default(),
				})
			}
		}
		deserializer.deserialize_map(Groups)
	}
}

impl BlockNotifications {
	/// Number of notifications across all triggers.
	#[must_use]
	pub fn len(&self) -> usize {
		self.on_persist.len() + self.application.len() + self.post_persist.len()
	}

	/// Whether all three groups are empty.
	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// Visit each notification with its trigger in execution order.
	pub fn iter(&self) -> impl Iterator<Item = (TriggerType, &ContainedNotification)> {
		self.on_persist
			.iter()
			.map(|n| (TriggerType::OnPersist, n))
			.chain(self.application.iter().map(|n| (TriggerType::Application, n)))
			.chain(self.post_persist.iter().map(|n| (TriggerType::PostPersist, n)))
	}
}
