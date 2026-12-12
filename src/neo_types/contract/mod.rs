pub use contract_manifest::*;
pub use contract_method_token::*;
pub use contract_nef::*;
pub use contract_parameter::*;
pub use contract_state::*;
pub use invocation_result::*;
pub use native_contract_state::*;
pub use nef_file::*;
pub use neo3_primitives::ContractParameterType;
pub use parameter_input::{parse_contract_arguments, parse_contract_data};
pub use stack_wire::parse_rpc_stack_item;

mod contract_manifest;
mod contract_method_token;
mod contract_nef;
mod contract_parameter;
mod contract_state;
mod invocation_result;
mod native_contract_state;
mod nef_file;
mod parameter_input;
mod stack_wire;

#[cfg(test)]
mod contract_parameter_type_tests {
	use super::*;

	#[test]
	fn test_wire_form_matches_node() {
		// Byte values are fixed by the C# reference implementation and must
		// match the node's canonical table.
		assert_eq!(ContractParameterType::Any as u8, 0x00);
		assert_eq!(ContractParameterType::Boolean as u8, 0x10);
		assert_eq!(ContractParameterType::Integer as u8, 0x11);
		assert_eq!(ContractParameterType::ByteArray as u8, 0x12);
		assert_eq!(ContractParameterType::String as u8, 0x13);
		assert_eq!(ContractParameterType::Hash160 as u8, 0x14);
		assert_eq!(ContractParameterType::Hash256 as u8, 0x15);
		assert_eq!(ContractParameterType::PublicKey as u8, 0x16);
		assert_eq!(ContractParameterType::Signature as u8, 0x17);
		assert_eq!(ContractParameterType::Array as u8, 0x20);
		assert_eq!(ContractParameterType::Map as u8, 0x22);
		assert_eq!(ContractParameterType::InteropInterface as u8, 0x30);
		assert_eq!(ContractParameterType::Void as u8, 0xff);
	}

	#[test]
	fn test_contract_parameter_type_serialization() {
		assert_eq!(serde_json::to_string(&ContractParameterType::Boolean).unwrap(), "\"Boolean\"");
		assert_eq!(serde_json::to_string(&ContractParameterType::Hash160).unwrap(), "\"Hash160\"");
		assert_eq!(serde_json::to_string(&ContractParameterType::Hash256).unwrap(), "\"Hash256\"");

		#[derive(serde::Serialize)]
		struct Test {
			#[serde(rename = "type")]
			param_type: ContractParameterType,
		}

		let test = Test { param_type: ContractParameterType::Array };
		let json = serde_json::to_string(&test).unwrap();
		assert_eq!(json, r#"{"type":"Array"}"#);
	}

	#[test]
	fn test_contract_parameter_type_deserialization() {
		let json = r#"
        {
            "type": "Boolean"
        }
        "#;

		#[derive(serde::Deserialize)]
		struct Test {
			#[serde(rename = "type")]
			param_type: ContractParameterType,
		}

		let result: Test = serde_json::from_str(json).unwrap();
		assert_eq!(result.param_type, ContractParameterType::Boolean);
	}
}
