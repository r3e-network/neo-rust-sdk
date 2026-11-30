use num_enum::TryFromPrimitive;
use serde::{Deserialize, Serialize};
use strum_macros::{Display, EnumString};

/// Represents the state of a virtual machine.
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
	Deserialize,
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
	}
}
