use num_enum::{IntoPrimitive, TryFromPrimitive};
use serde::{Deserialize, Serialize};
use strum_macros::{Display, EnumString};

#[derive(
	Display,
	EnumString,
	TryFromPrimitive,
	IntoPrimitive,
	Serialize,
	Deserialize,
	PartialEq,
	Eq,
	Copy,
	Clone,
	Hash,
	Debug,
)]
#[repr(u8)]
pub enum OracleResponseCode {
	#[strum(serialize = "Success")]
	Success = 0x00,
	#[strum(serialize = "ProtocolNotSupported")]
	ProtocolNotSupported = 0x10,
	#[strum(serialize = "ConsensusUnreachable")]
	ConsensusUnreachable = 0x12,
	#[strum(serialize = "NotFound")]
	NotFound = 0x14,
	#[strum(serialize = "Timeout")]
	Timeout = 0x16,
	#[strum(serialize = "Forbidden")]
	Forbidden = 0x18,
	#[strum(serialize = "ResponseTooLarge")]
	ResponseTooLarge = 0x1A,
	#[strum(serialize = "InsufficientFunds")]
	InsufficientFunds = 0x1C,
	#[strum(serialize = "ContentTypeNotSupported")]
	ContentTypeNotSupported = 0x1F,
	#[strum(serialize = "Error")]
	Error = 0xFF,
}

impl OracleResponseCode {
	/// Converts this code to the canonical `neo3_primitives::OracleResponseCode`
	/// owned by the node. Variant names and byte values match exactly; the
	/// SDK keeps its name-based serde form while the canonical type
	/// serializes the numeric byte, so direct re-export is deferred to v5.
	pub fn into_canonical(self) -> neo3_primitives::OracleResponseCode {
		match self {
			OracleResponseCode::Success => neo3_primitives::OracleResponseCode::Success,
			OracleResponseCode::ProtocolNotSupported => {
				neo3_primitives::OracleResponseCode::ProtocolNotSupported
			},
			OracleResponseCode::ConsensusUnreachable => {
				neo3_primitives::OracleResponseCode::ConsensusUnreachable
			},
			OracleResponseCode::NotFound => neo3_primitives::OracleResponseCode::NotFound,
			OracleResponseCode::Timeout => neo3_primitives::OracleResponseCode::Timeout,
			OracleResponseCode::Forbidden => neo3_primitives::OracleResponseCode::Forbidden,
			OracleResponseCode::ResponseTooLarge => {
				neo3_primitives::OracleResponseCode::ResponseTooLarge
			},
			OracleResponseCode::InsufficientFunds => {
				neo3_primitives::OracleResponseCode::InsufficientFunds
			},
			OracleResponseCode::ContentTypeNotSupported => {
				neo3_primitives::OracleResponseCode::ContentTypeNotSupported
			},
			OracleResponseCode::Error => neo3_primitives::OracleResponseCode::Error,
		}
	}
}

impl From<neo3_primitives::OracleResponseCode> for OracleResponseCode {
	fn from(value: neo3_primitives::OracleResponseCode) -> Self {
		match value {
			neo3_primitives::OracleResponseCode::Success => OracleResponseCode::Success,
			neo3_primitives::OracleResponseCode::ProtocolNotSupported => {
				OracleResponseCode::ProtocolNotSupported
			},
			neo3_primitives::OracleResponseCode::ConsensusUnreachable => {
				OracleResponseCode::ConsensusUnreachable
			},
			neo3_primitives::OracleResponseCode::NotFound => OracleResponseCode::NotFound,
			neo3_primitives::OracleResponseCode::Timeout => OracleResponseCode::Timeout,
			neo3_primitives::OracleResponseCode::Forbidden => OracleResponseCode::Forbidden,
			neo3_primitives::OracleResponseCode::ResponseTooLarge => {
				OracleResponseCode::ResponseTooLarge
			},
			neo3_primitives::OracleResponseCode::InsufficientFunds => {
				OracleResponseCode::InsufficientFunds
			},
			neo3_primitives::OracleResponseCode::ContentTypeNotSupported => {
				OracleResponseCode::ContentTypeNotSupported
			},
			neo3_primitives::OracleResponseCode::Error => OracleResponseCode::Error,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_canonical_oracle_response_code_bridge_matches_node() {
		let pairs = [
			(OracleResponseCode::Success, 0x00u8),
			(OracleResponseCode::ProtocolNotSupported, 0x10),
			(OracleResponseCode::ConsensusUnreachable, 0x12),
			(OracleResponseCode::NotFound, 0x14),
			(OracleResponseCode::Timeout, 0x16),
			(OracleResponseCode::Forbidden, 0x18),
			(OracleResponseCode::ResponseTooLarge, 0x1A),
			(OracleResponseCode::InsufficientFunds, 0x1C),
			(OracleResponseCode::ContentTypeNotSupported, 0x1F),
			(OracleResponseCode::Error, 0xFF),
		];
		for (code, byte) in pairs {
			assert_eq!(code as u8, byte);
			assert_eq!(code.into_canonical().to_byte(), byte);
			assert_eq!(OracleResponseCode::from(code.into_canonical()), code);
		}
	}
}
