//! Compatibility helpers for the canonical [`neo3_vm::VmState`] type.
//!
//! The SDK kept its own `VMState` enum purely for two RPC-facing behaviors
//! that `neo3_vm::VmState` does not provide: parsing an empty string as
//! `None`, and accepting any letter case (not just final-state names). Those
//! two behaviors now live as extension methods on the canonical type so the
//! SDK no longer maintains a duplicate VM-state enum.

use serde::{Deserialize, Deserializer, Serializer};

use neo3_vm::VmState;

/// Extension trait on [`VmState`] providing the SDK's lenient RPC
/// deserialization behavior and upper-case RPC rendering.
pub trait VmStateExt {
	/// Parses an RPC state string into [`VmState`].
	///
	/// An empty string yields [`VmState::None`]; any other value is matched
	/// case-insensitively against `NONE`/`HALT`/`FAULT`/`BREAK`, with anything
	/// else falling back to [`VmState::None`].
	fn from_rpc_str(value: &str) -> VmState;

	/// Serializes this state to its upper-case RPC name ("NONE"/"HALT"/"FAULT"/"BREAK").
	fn to_rpc_string(&self) -> String;
}

impl VmStateExt for VmState {
	fn from_rpc_str(value: &str) -> VmState {
		let name = value.trim();
		if name.eq_ignore_ascii_case("HALT") {
			VmState::Halt
		} else if name.eq_ignore_ascii_case("FAULT") {
			VmState::Fault
		} else if name.eq_ignore_ascii_case("BREAK") {
			VmState::Break
		} else {
			VmState::None
		}
	}

	fn to_rpc_string(&self) -> String {
		rpc_name(self).into()
	}
}

pub(super) fn rpc_name(state: &VmState) -> &'static str {
	match state {
		VmState::None => "NONE",
		VmState::Halt => "HALT",
		VmState::Fault => "FAULT",
		VmState::Break => "BREAK",
	}
}

/// Returns [`VmState::None`] as the default state, mirroring the SDK's
/// previous `VMState::default()` (which was `None`).
pub fn vm_state_default() -> VmState {
	VmState::None
}

/// Serde helper: deserialize an RPC VM-state string case-insensitively
/// (empty string → [`VmState::None`]). Use with
/// `#[serde(deserialize_with = "crate::neo_types::deserialize_vm_state")]`.
pub fn deserialize_vm_state<'de, D>(deserializer: D) -> Result<VmState, D::Error>
where
	D: Deserializer<'de>,
{
	let s = String::deserialize(deserializer)?;
	Ok(VmState::from_rpc_str(&s))
}

/// Serde helper: serialize a VM state as its upper-case RPC name
/// ("NONE"/"HALT"/"FAULT"/"BREAK"). Use with
/// `#[serde(serialize_with = "crate::neo_types::serialize_vm_state")]`.
pub fn serialize_vm_state<S>(state: &VmState, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(rpc_name(state))
}
