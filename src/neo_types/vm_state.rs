use num_enum::TryFromPrimitive;
use serde::{Deserialize, Deserializer, Serialize};
use strum_macros::{Display, EnumString};

/// Represents the state of a virtual machine.
///
/// This is the SDK's single VM-state type: it doubles as the RPC-facing
/// upper-case string form ("HALT"/"FAULT") and carries the protocol byte
/// tags shared with the node's `neo3_vm::VmState`.
#[derive(
	Display,
	EnumString,
	Debug,
	Clone,
	Copy,
	Hash,
	PartialEq,
	Eq,
	TryFromPrimitive,
	Serialize,
	Default,
)]
#[repr(u8)]
#[serde(rename_all = "UPPERCASE")]
pub enum VMState {
	/// The virtual machine is in the "NONE" state.
	#[strum(serialize = "NONE")]
	#[default]
	None = 0,
	/// The virtual machine is in the "HALT" state.
	#[strum(serialize = "HALT")]
	Halt = 1,
	/// The virtual machine is in the "FAULT" state.
	#[strum(serialize = "FAULT")]
	Fault = 2,
	/// The virtual machine is in the "BREAK" state.
	#[strum(serialize = "BREAK")]
	Break = 4,
}

impl<'de> Deserialize<'de> for VMState {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		let value = String::deserialize(deserializer)?;
		// Some RPC responses report an empty state string for non-executed
		// invocations; treat it as NONE.
		if value.is_empty() {
			return Ok(VMState::None);
		}
		match value.to_ascii_uppercase().as_str() {
			"NONE" => Ok(VMState::None),
			"HALT" => Ok(VMState::Halt),
			"FAULT" => Ok(VMState::Fault),
			"BREAK" => Ok(VMState::Break),
			_ => Err(serde::de::Error::invalid_value(
				serde::de::Unexpected::Str(&value),
				&"a valid VMState string",
			)),
		}
	}
}

impl VMState {
	/// Converts this state to the canonical `neo3_vm::VmState` owned by the
	/// node. Variant names and byte tags match exactly; the SDK keeps its
	/// upper-case RPC serde form, which the canonical type does not provide,
	/// so direct re-export is deferred to v5.
	pub fn into_canonical(self) -> neo3_vm::VmState {
		match self {
			VMState::None => neo3_vm::VmState::None,
			VMState::Halt => neo3_vm::VmState::Halt,
			VMState::Fault => neo3_vm::VmState::Fault,
			VMState::Break => neo3_vm::VmState::Break,
		}
	}
}

impl From<neo3_vm::VmState> for VMState {
	fn from(value: neo3_vm::VmState) -> Self {
		match value {
			neo3_vm::VmState::None => VMState::None,
			neo3_vm::VmState::Halt => VMState::Halt,
			neo3_vm::VmState::Fault => VMState::Fault,
			neo3_vm::VmState::Break => VMState::Break,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_canonical_vm_state_bridge_matches_node() {
		let pairs =
			[(VMState::None, 0u8), (VMState::Halt, 1), (VMState::Fault, 2), (VMState::Break, 4)];
		for (state, byte) in pairs {
			assert_eq!(state as u8, byte);
			assert_eq!(state.into_canonical().to_byte(), byte);
			assert_eq!(VMState::from(state.into_canonical()), state);
		}
		// The SDK wire form stays the RPC-facing upper-case names.
		assert_eq!(serde_json::to_string(&VMState::Halt).unwrap(), "\"HALT\"");
		assert_eq!(serde_json::from_str::<VMState>("\"FAULT\"").unwrap(), VMState::Fault);
		// Merged NeoVMStateType semantics: empty string and any case accepted.
		assert_eq!(serde_json::from_str::<VMState>("\"\"").unwrap(), VMState::None);
		assert_eq!(serde_json::from_str::<VMState>("\"halt\"").unwrap(), VMState::Halt);
	}
}
