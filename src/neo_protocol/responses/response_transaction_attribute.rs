pub use neo3_primitives::TransactionAttributeType;

use primitive_types::H256;
use serde::{Deserialize, Deserializer, Serialize};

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
	pub(crate) response_code: crate::builder::OracleResponseCode,
	pub(crate) result: String,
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
	fn test_transaction_attribute_type_is_canonical_node_type() {
		// Byte values are the protocol type bytes emitted on the wire.
		let pairs = [
			(TransactionAttributeType::HighPriority, 0x01u8),
			(TransactionAttributeType::OracleResponse, 0x11),
			(TransactionAttributeType::NotValidBefore, 0x20),
			(TransactionAttributeType::Conflicts, 0x21),
			(TransactionAttributeType::NotaryAssisted, 0x22),
		];
		for (attr_type, byte) in pairs {
			assert_eq!(attr_type.to_byte(), byte);
		}
		// The canonical type serializes the numeric protocol byte, matching
		// what real Neo nodes emit in RPC JSON.
		assert_eq!(serde_json::to_string(&TransactionAttributeType::OracleResponse).unwrap(), "17");
		assert_eq!(
			serde_json::from_str::<TransactionAttributeType>("17").unwrap(),
			TransactionAttributeType::OracleResponse
		);
		// Canonical node semantics: only Conflicts may repeat per transaction.
		assert!(TransactionAttributeType::Conflicts.allows_multiple());
		assert!(!TransactionAttributeType::NotaryAssisted.allows_multiple());
	}
}
