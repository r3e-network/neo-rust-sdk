use num_enum::TryFromPrimitive;
use serde::{Deserialize, Serialize};
use strum_macros::{Display, EnumString};

#[derive(
	Display,
	EnumString,
	Debug,
	Clone,
	Hash,
	Copy,
	PartialEq,
	Eq,
	TryFromPrimitive,
	Serialize,
	Deserialize,
)]
#[repr(u8)]
#[serde(rename_all = "PascalCase")]
pub enum ContractParameterType {
	#[strum(serialize = "Any")]
	Any = 0x00,
	#[strum(serialize = "Boolean")]
	Boolean = 0x10,
	#[strum(serialize = "Integer")]
	Integer = 0x11,
	#[strum(serialize = "ByteArray")]
	ByteArray = 0x12,
	#[strum(serialize = "String")]
	String = 0x13,
	#[strum(serialize = "Hash160")]
	#[serde(rename = "Hash160")]
	H160 = 0x14,
	#[strum(serialize = "Hash256")]
	#[serde(rename = "Hash256")]
	H256 = 0x15,
	#[strum(serialize = "PublicKey")]
	PublicKey = 0x16,
	#[strum(serialize = "Signature")]
	Signature = 0x17,
	#[strum(serialize = "Array")]
	Array = 0x20,
	#[strum(serialize = "Map")]
	Map = 0x22,
	#[strum(serialize = "InteropInterface")]
	InteropInterface = 0x30,
	#[strum(serialize = "Void")]
	Void = 0xff,
}

impl ContractParameterType {
	/// Converts this parameter type to the canonical
	/// `neo3_primitives::ContractParameterType` owned by the node. Byte
	/// values and JSON wire forms are identical; direct re-export is
	/// deferred to v5 because the canonical variant names are `Hash160`/
	/// `Hash256` while the SDK keeps `H160`/`H256`.
	pub fn into_canonical(self) -> neo3_primitives::ContractParameterType {
		match self {
			ContractParameterType::Any => neo3_primitives::ContractParameterType::Any,
			ContractParameterType::Boolean => neo3_primitives::ContractParameterType::Boolean,
			ContractParameterType::Integer => neo3_primitives::ContractParameterType::Integer,
			ContractParameterType::ByteArray => neo3_primitives::ContractParameterType::ByteArray,
			ContractParameterType::String => neo3_primitives::ContractParameterType::String,
			ContractParameterType::H160 => neo3_primitives::ContractParameterType::Hash160,
			ContractParameterType::H256 => neo3_primitives::ContractParameterType::Hash256,
			ContractParameterType::PublicKey => neo3_primitives::ContractParameterType::PublicKey,
			ContractParameterType::Signature => neo3_primitives::ContractParameterType::Signature,
			ContractParameterType::Array => neo3_primitives::ContractParameterType::Array,
			ContractParameterType::Map => neo3_primitives::ContractParameterType::Map,
			ContractParameterType::InteropInterface => {
				neo3_primitives::ContractParameterType::InteropInterface
			},
			ContractParameterType::Void => neo3_primitives::ContractParameterType::Void,
		}
	}
}

impl From<neo3_primitives::ContractParameterType> for ContractParameterType {
	fn from(value: neo3_primitives::ContractParameterType) -> Self {
		match value {
			neo3_primitives::ContractParameterType::Any => ContractParameterType::Any,
			neo3_primitives::ContractParameterType::Boolean => ContractParameterType::Boolean,
			neo3_primitives::ContractParameterType::Integer => ContractParameterType::Integer,
			neo3_primitives::ContractParameterType::ByteArray => ContractParameterType::ByteArray,
			neo3_primitives::ContractParameterType::String => ContractParameterType::String,
			neo3_primitives::ContractParameterType::Hash160 => ContractParameterType::H160,
			neo3_primitives::ContractParameterType::Hash256 => ContractParameterType::H256,
			neo3_primitives::ContractParameterType::PublicKey => ContractParameterType::PublicKey,
			neo3_primitives::ContractParameterType::Signature => ContractParameterType::Signature,
			neo3_primitives::ContractParameterType::Array => ContractParameterType::Array,
			neo3_primitives::ContractParameterType::Map => ContractParameterType::Map,
			neo3_primitives::ContractParameterType::InteropInterface => {
				ContractParameterType::InteropInterface
			},
			neo3_primitives::ContractParameterType::Void => ContractParameterType::Void,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_contract_parameter_type_deserialization() {
		let json = r#"
        {
            "type": "Boolean"
        }
        "#;

		#[derive(Deserialize)]
		struct Test {
			#[serde(rename = "type")]
			param_type: ContractParameterType,
		}

		let result: Test = serde_json::from_str(json).unwrap();
		assert_eq!(result.param_type, ContractParameterType::Boolean);
	}

	#[test]
	fn test_contract_parameter_type_serialization() {
		assert_eq!(serde_json::to_string(&ContractParameterType::Boolean).unwrap(), "\"Boolean\"");
		assert_eq!(serde_json::to_string(&ContractParameterType::Integer).unwrap(), "\"Integer\"");
		assert_eq!(serde_json::to_string(&ContractParameterType::String).unwrap(), "\"String\"");

		assert_eq!(serde_json::to_string(&ContractParameterType::H160).unwrap(), "\"Hash160\"");
		assert_eq!(serde_json::to_string(&ContractParameterType::H256).unwrap(), "\"Hash256\"");

		#[derive(Serialize)]
		struct Test {
			#[serde(rename = "type")]
			param_type: ContractParameterType,
		}

		let test = Test { param_type: ContractParameterType::Array };
		let json = serde_json::to_string(&test).unwrap();
		assert_eq!(json, r#"{"type":"Array"}"#);
	}

	#[test]
	fn test_canonical_contract_parameter_type_bridge_matches_node() {
		let pairs = [
			(ContractParameterType::Any, neo3_primitives::ContractParameterType::Any),
			(ContractParameterType::Boolean, neo3_primitives::ContractParameterType::Boolean),
			(ContractParameterType::Integer, neo3_primitives::ContractParameterType::Integer),
			(ContractParameterType::ByteArray, neo3_primitives::ContractParameterType::ByteArray),
			(ContractParameterType::String, neo3_primitives::ContractParameterType::String),
			(ContractParameterType::H160, neo3_primitives::ContractParameterType::Hash160),
			(ContractParameterType::H256, neo3_primitives::ContractParameterType::Hash256),
			(ContractParameterType::PublicKey, neo3_primitives::ContractParameterType::PublicKey),
			(ContractParameterType::Signature, neo3_primitives::ContractParameterType::Signature),
			(ContractParameterType::Array, neo3_primitives::ContractParameterType::Array),
			(ContractParameterType::Map, neo3_primitives::ContractParameterType::Map),
			(
				ContractParameterType::InteropInterface,
				neo3_primitives::ContractParameterType::InteropInterface,
			),
			(ContractParameterType::Void, neo3_primitives::ContractParameterType::Void),
		];
		for (sdk_type, canonical) in pairs {
			assert_eq!(sdk_type.into_canonical(), canonical);
			assert_eq!(ContractParameterType::from(canonical), sdk_type);
			assert_eq!(
				serde_json::to_string(&sdk_type).unwrap(),
				serde_json::to_string(&canonical).unwrap(),
				"wire form diverged for {sdk_type:?}"
			);
		}
	}
}
