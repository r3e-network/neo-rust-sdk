#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy)]
pub enum CallFlags {
	None,
	ReadStates,
	WriteStates,
	AllowCall,
	AllowNotify,
	States,
	ReadOnly,
	All,
}

impl CallFlags {
	pub fn value(&self) -> u8 {
		match self {
			Self::None => 0,
			Self::ReadStates => 0b00000001,
			Self::WriteStates => 0b00000010,
			Self::AllowCall => 0b00000100,
			Self::AllowNotify => 0b00001000,
			Self::States => Self::ReadStates.value() | Self::WriteStates.value(),
			Self::ReadOnly => Self::ReadStates.value() | Self::AllowCall.value(),
			Self::All => Self::States.value() | Self::AllowCall.value() | Self::AllowNotify.value(),
		}
	}

	pub fn from_value(value: u8) -> Result<Self, &'static str> {
		match value {
			0 => Ok(Self::None),
			0b00000001 => Ok(Self::ReadStates),
			0b00000010 => Ok(Self::WriteStates),
			0b00000100 => Ok(Self::AllowCall),
			0b00001000 => Ok(Self::AllowNotify),
			0b00000011 => Ok(Self::States),
			0b00000101 => Ok(Self::ReadOnly),
			0b00001111 => Ok(Self::All),
			_ => Err("Invalid value"),
		}
	}

	/// Converts these flags to the canonical `neo3_primitives::CallFlags`
	/// bitflags owned by the node. Every SDK combination maps to the same
	/// bit value; direct re-export is deferred to v5 because the canonical
	/// type is a bitflags struct with SCREAMING constants.
	pub fn into_canonical(self) -> neo3_primitives::CallFlags {
		neo3_primitives::CallFlags::from_bits_truncate(self.value())
	}

	/// Maps canonical node flags back onto the SDK enum. Returns `None` for
	/// bit subsets the SDK enum cannot represent.
	pub fn try_from_canonical(value: neo3_primitives::CallFlags) -> Option<Self> {
		Self::from_value(value.bits()).ok()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_canonical_call_flags_bridge_matches_node() {
		let pairs = [
			(CallFlags::None, 0u8),
			(CallFlags::ReadStates, 0b00000001),
			(CallFlags::WriteStates, 0b00000010),
			(CallFlags::AllowCall, 0b00000100),
			(CallFlags::AllowNotify, 0b00001000),
			(CallFlags::States, 0b00000011),
			(CallFlags::ReadOnly, 0b00000101),
			(CallFlags::All, 0b00001111),
		];
		for (flags, bits) in pairs {
			assert_eq!(flags.value(), bits);
			assert_eq!(flags.into_canonical().bits(), bits);
			assert_eq!(CallFlags::try_from_canonical(flags.into_canonical()), Some(flags));
		}
		assert_eq!(CallFlags::All.into_canonical(), neo3_primitives::CallFlags::ALL);
		assert_eq!(
			CallFlags::try_from_canonical(neo3_primitives::CallFlags::READ_STATES),
			Some(CallFlags::ReadStates)
		);
		// Custom bit subsets have no SDK representation.
		let mixed = neo3_primitives::CallFlags::WRITE_STATES
			.union(neo3_primitives::CallFlags::ALLOW_NOTIFY);
		assert_eq!(CallFlags::try_from_canonical(mixed), None);
	}
}
