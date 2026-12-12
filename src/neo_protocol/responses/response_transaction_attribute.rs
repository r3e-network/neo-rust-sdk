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
	#[serde(rename = "hash", deserialize_with = "super::deserialize_rpc_hash")]
	pub hash: H256,
}

#[derive(Debug, Serialize, Deserialize, Hash, Clone, PartialEq)]
pub struct NotaryAssistedAttribute {
	#[serde(rename = "nkeys")]
	pub nkeys: u8,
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

	#[serde(rename = "NotaryAssisted")]
	NotaryAssisted(NotaryAssistedAttribute),
}

#[derive(Serialize, Deserialize, PartialEq, Hash, Debug, Clone)]
pub struct OracleResponse {
	pub(crate) id: u64,
	#[serde(rename = "code", deserialize_with = "deserialize_oracle_response_code")]
	pub(crate) response_code: crate::builder::OracleResponseCode,
	pub(crate) result: String,
}

fn deserialize_oracle_response_code<'de, D>(
	deserializer: D,
) -> Result<crate::builder::OracleResponseCode, D::Error>
where
	D: Deserializer<'de>,
{
	use crate::builder::OracleResponseCode;

	let value: serde_json::Value = Deserialize::deserialize(deserializer)?;
	match value {
		serde_json::Value::Number(num) => {
			let raw = num
				.as_u64()
				.and_then(|v| u8::try_from(v).ok())
				.ok_or_else(|| serde::de::Error::custom(format!("invalid oracle code: {num}")))?;
			OracleResponseCode::from_byte(raw).ok_or_else(|| {
				serde::de::Error::custom(format!("unknown oracle response code byte: {raw}"))
			})
		},
		serde_json::Value::String(s) => {
			let trimmed = s.trim();
			match trimmed.to_ascii_lowercase().as_str() {
				"success" => Ok(OracleResponseCode::Success),
				"protocolnotsupported" => Ok(OracleResponseCode::ProtocolNotSupported),
				"consensusunreachable" => Ok(OracleResponseCode::ConsensusUnreachable),
				"notfound" => Ok(OracleResponseCode::NotFound),
				"timeout" => Ok(OracleResponseCode::Timeout),
				"forbidden" => Ok(OracleResponseCode::Forbidden),
				"responsetoolarge" => Ok(OracleResponseCode::ResponseTooLarge),
				"insufficientfunds" => Ok(OracleResponseCode::InsufficientFunds),
				"contenttypenotsupported" => Ok(OracleResponseCode::ContentTypeNotSupported),
				"error" => Ok(OracleResponseCode::Error),
				_ => {
					let byte = if let Some(hex) =
						trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
					{
						u8::from_str_radix(hex, 16)
					} else {
						trimmed.parse::<u8>()
					}
					.map_err(|_| {
						serde::de::Error::custom(format!(
							"invalid oracle response code string: '{s}'"
						))
					})?;
					OracleResponseCode::from_byte(byte).ok_or_else(|| {
						serde::de::Error::custom(format!(
							"unknown oracle response code byte: {byte}"
						))
					})
				},
			}
		},
		other => Err(serde::de::Error::custom(format!(
			"expected string or number for oracle response code, got {other}"
		))),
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

	#[test]
	fn transaction_attribute_enum_deserializes_notary_assisted_and_string_oracle_codes() {
		let notary: TransactionAttributeEnum =
			serde_json::from_value(serde_json::json!({ "type": "NotaryAssisted", "nkeys": 4 }))
				.unwrap();
		assert_eq!(
			notary,
			TransactionAttributeEnum::NotaryAssisted(NotaryAssistedAttribute { nkeys: 4 })
		);

		let oracle_str: TransactionAttributeEnum = serde_json::from_value(serde_json::json!({
			"type": "OracleResponse",
			"id": 9,
			"code": "NotFound",
			"result": "AQ=="
		}))
		.unwrap();
		assert_eq!(
			oracle_str,
			TransactionAttributeEnum::OracleResponse(OracleResponseAttribute {
				oracle_response: OracleResponse {
					id: 9,
					response_code: crate::builder::OracleResponseCode::NotFound,
					result: "AQ==".to_string(),
				}
			})
		);

		let oracle_num: TransactionAttributeEnum = serde_json::from_value(serde_json::json!({
			"type": "OracleResponse",
			"id": 10,
			"code": 0,
			"result": ""
		}))
		.unwrap();
		assert_eq!(
			oracle_num,
			TransactionAttributeEnum::OracleResponse(OracleResponseAttribute {
				oracle_response: OracleResponse {
					id: 10,
					response_code: crate::builder::OracleResponseCode::Success,
					result: String::new(),
				}
			})
		);
	}
}
