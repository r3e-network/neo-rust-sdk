use crate::builder::OracleResponseCode;
use primitive_types::H256;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Hash, Clone)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TransactionAttributeType {
	HighPriority,
	OracleResponse,
	NotValidBefore,
	Conflicts,
}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
pub struct HighPriorityAttribute {}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
pub struct OracleResponseAttribute {
	#[serde(flatten)]
	pub oracle_response: OracleResponse,
}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
pub struct NotValidBeforeAttribute {
	#[serde(rename = "height", deserialize_with = "deserialize_height")]
	pub height: i64,
}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
pub struct ConflictsAttribute {
	#[serde(rename = "hash")]
	pub hash: H256,
}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
#[serde(tag = "type")]
pub enum TransactionAttributeEnum {
	#[serde(rename = "HighPriority")]
	HighPriority(HighPriorityAttribute),

	#[serde(rename = "OracleResponse")]
	OracleResponse(OracleResponseAttribute),

	#[serde(rename = "NotValidBefore")]
	NotValidBefore(NotValidBeforeAttribute),

	#[serde(rename = "Conflicts")]
	Conflicts(ConflictsAttribute),
}

#[derive(Serialize, Deserialize, PartialEq, Hash, Debug, Clone)]
pub struct OracleResponse {
	pub(crate) id: u64,
	#[serde(rename = "code")]
	pub(crate) response_code: OracleResponseCode,
	pub(crate) result: String,
}

impl TransactionAttributeType {
	/// Converts this attribute type to the canonical
	/// `neo3_primitives::TransactionAttributeType` owned by the node. The
	/// canonical type carries the protocol byte values and additionally
	/// defines `NotaryAssisted`, which the SDK response type does not
	/// model; direct re-export is deferred to v5.
	pub fn into_canonical(self) -> neo3_primitives::TransactionAttributeType {
		match self {
			TransactionAttributeType::HighPriority => {
				neo3_primitives::TransactionAttributeType::HighPriority
			},
			TransactionAttributeType::OracleResponse => {
				neo3_primitives::TransactionAttributeType::OracleResponse
			},
			TransactionAttributeType::NotValidBefore => {
				neo3_primitives::TransactionAttributeType::NotValidBefore
			},
			TransactionAttributeType::Conflicts => {
				neo3_primitives::TransactionAttributeType::Conflicts
			},
		}
	}

	/// Maps a canonical node attribute type back onto the SDK enum. Returns
	/// `None` for types without an SDK variant (`NotaryAssisted`).
	pub fn try_from_canonical(value: neo3_primitives::TransactionAttributeType) -> Option<Self> {
		match value {
			neo3_primitives::TransactionAttributeType::HighPriority => {
				Some(TransactionAttributeType::HighPriority)
			},
			neo3_primitives::TransactionAttributeType::OracleResponse => {
				Some(TransactionAttributeType::OracleResponse)
			},
			neo3_primitives::TransactionAttributeType::NotValidBefore => {
				Some(TransactionAttributeType::NotValidBefore)
			},
			neo3_primitives::TransactionAttributeType::Conflicts => {
				Some(TransactionAttributeType::Conflicts)
			},
			neo3_primitives::TransactionAttributeType::NotaryAssisted => None,
		}
	}
}

/// Custom deserialization function for height that handles both number and string JSON values.
fn deserialize_height<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
	D: Deserializer<'de>,
{
	let value: serde_json::Value = Deserialize::deserialize(deserializer)?;
	match value {
		serde_json::Value::Number(num) => {
			num.as_i64().ok_or_else(|| serde::de::Error::custom("invalid number"))
		},
		serde_json::Value::String(s) => s.parse::<i64>().map_err(serde::de::Error::custom),
		_ => Err(serde::de::Error::custom("invalid type for height")),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_canonical_transaction_attribute_type_bridge_matches_node() {
		let pairs = [
			(TransactionAttributeType::HighPriority, 0x01u8),
			(TransactionAttributeType::OracleResponse, 0x11),
			(TransactionAttributeType::NotValidBefore, 0x20),
			(TransactionAttributeType::Conflicts, 0x21),
		];
		for (attr_type, byte) in pairs {
			let canonical = attr_type.clone().into_canonical();
			assert_eq!(canonical.to_byte(), byte);
			assert_eq!(TransactionAttributeType::try_from_canonical(canonical), Some(attr_type));
		}
		assert_eq!(
			TransactionAttributeType::try_from_canonical(
				neo3_primitives::TransactionAttributeType::NotaryAssisted
			),
			None
		);
	}
}
