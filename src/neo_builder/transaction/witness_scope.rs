use crate::builder::BuilderError;
use num_enum::TryFromPrimitive;
use serde::{Deserialize, Serialize};
use strum_macros::{Display, EnumString};

#[derive(
	Display, EnumString, TryFromPrimitive, Debug, Hash, PartialEq, Eq, Clone, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum WitnessScope {
	#[strum(serialize = "None")]
	None = 0x00,
	#[strum(serialize = "CalledByEntry")]
	CalledByEntry = 0x01,
	#[strum(serialize = "CustomContracts")]
	CustomContracts = 0x10,
	#[strum(serialize = "CustomGroups")]
	CustomGroups = 0x20,
	#[strum(serialize = "WitnessRules")]
	WitnessRules = 0x40,
	#[strum(serialize = "Global")]
	Global = 0x80,
}

impl WitnessScope {
	pub fn byte_repr(&self) -> u8 {
		match self {
			WitnessScope::None => 0x00,
			WitnessScope::CalledByEntry => 0x01,
			WitnessScope::CustomContracts => 0x10,
			WitnessScope::CustomGroups => 0x20,
			WitnessScope::WitnessRules => 0x40,
			WitnessScope::Global => 0x80,
		}
	}

	/// Validates that scope combinations are legal per Neo N3 protocol.
	/// Global and None scopes must not be combined with any other scope.
	pub fn validate(scopes: &[WitnessScope]) -> Result<(), BuilderError> {
		if scopes.len() > 1 {
			if scopes.contains(&WitnessScope::Global) {
				return Err(BuilderError::SignerConfiguration(
					"Global scope cannot be combined with other scopes".to_string(),
				));
			}
			if scopes.contains(&WitnessScope::None) {
				return Err(BuilderError::SignerConfiguration(
					"None scope cannot be combined with other scopes".to_string(),
				));
			}
		}
		Ok(())
	}

	pub fn combine(scopes: &[Self]) -> u8 {
		let mut flags = 0;
		for scope in scopes {
			flags |= scope.byte_repr();
		}
		flags
	}

	// Split bit flags
	pub fn split(flags: u8) -> Vec<Self> {
		let mut scopes = Vec::new();

		if flags == 0x00 {
			scopes.push(Self::None);
			return scopes;
		}
		if flags & Self::CalledByEntry.byte_repr() != 0 {
			scopes.push(Self::CalledByEntry);
		}
		if flags & Self::CustomContracts.byte_repr() != 0 {
			scopes.push(Self::CustomContracts);
		}
		if flags & Self::CustomGroups.byte_repr() != 0 {
			scopes.push(Self::CustomGroups);
		}
		if flags & Self::WitnessRules.byte_repr() != 0 {
			scopes.push(Self::WitnessRules);
		}
		if flags & Self::Global.byte_repr() != 0 {
			scopes.push(Self::Global);
		}

		scopes
	}
}

impl WitnessScope {
	/// Converts this scope to the canonical `neo3_primitives::WitnessScope`
	/// bitflags owned by the node. Single scopes map one-to-one; the SDK
	/// keeps its name-based serde form while the canonical type serializes
	/// the numeric flags byte, so direct re-export is deferred to v5.
	pub fn into_canonical(self) -> neo3_primitives::WitnessScope {
		match self {
			WitnessScope::None => neo3_primitives::WitnessScope::NONE,
			WitnessScope::CalledByEntry => neo3_primitives::WitnessScope::CALLED_BY_ENTRY,
			WitnessScope::CustomContracts => neo3_primitives::WitnessScope::CUSTOM_CONTRACTS,
			WitnessScope::CustomGroups => neo3_primitives::WitnessScope::CUSTOM_GROUPS,
			WitnessScope::WitnessRules => neo3_primitives::WitnessScope::WITNESS_RULES,
			WitnessScope::Global => neo3_primitives::WitnessScope::GLOBAL,
		}
	}

	/// Maps a canonical node scope back onto the SDK enum. Returns `None`
	/// for combined scopes the SDK enum cannot represent.
	pub fn try_from_canonical(value: neo3_primitives::WitnessScope) -> Option<Self> {
		match value.bits() {
			0x00 => Some(WitnessScope::None),
			0x01 => Some(WitnessScope::CalledByEntry),
			0x10 => Some(WitnessScope::CustomContracts),
			0x20 => Some(WitnessScope::CustomGroups),
			0x40 => Some(WitnessScope::WitnessRules),
			0x80 => Some(WitnessScope::Global),
			_ => None,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_canonical_witness_scope_bridge_matches_node() {
		let pairs = [
			(WitnessScope::None, 0x00u8),
			(WitnessScope::CalledByEntry, 0x01),
			(WitnessScope::CustomContracts, 0x10),
			(WitnessScope::CustomGroups, 0x20),
			(WitnessScope::WitnessRules, 0x40),
			(WitnessScope::Global, 0x80),
		];
		for (scope, byte) in pairs {
			assert_eq!(scope.byte_repr(), byte);
			let canonical = scope.clone().into_canonical();
			assert_eq!(canonical.bits(), byte);
			assert_eq!(WitnessScope::try_from_canonical(canonical), Some(scope));
		}
		// Combined canonical scopes have no single SDK variant.
		let combined = neo3_primitives::WitnessScope::CALLED_BY_ENTRY
			| neo3_primitives::WitnessScope::CUSTOM_CONTRACTS;
		assert_eq!(combined.bits(), 0x11);
		assert_eq!(WitnessScope::try_from_canonical(combined), None);
	}
}
