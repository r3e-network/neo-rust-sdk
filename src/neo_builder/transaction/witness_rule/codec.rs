//! SDK binary codec for the canonical witness-rule types.
//!
//! `WitnessCondition` and `WitnessRule` are owned by the node crate
//! (`neo3-primitives`) and deliberately know nothing about the SDK codec
//! layer, so this module supplies the local `NeoSerializable`
//! implementations. The byte layout mirrors the node's `neo-io` serializer
//! and C# `WitnessCondition` exactly: a `WitnessConditionType` byte,
//! C# `MaxSubitems` (16) / `MaxNestingDepth` (3) bounds, `UInt160` in wire
//! (little-endian) order and fixed 33-byte compressed ECPoint groups.

use crate::{
	builder::TransactionError,
	codec::{Decoder, Encoder, NeoSerializable},
};
use neo3_primitives::{
	UInt160, WitnessCondition, WitnessConditionType, WitnessRule, WitnessRuleAction,
};
use primitive_types::H160;
use std::hash::{Hash, Hasher};

/// Size of a compressed ECPoint group on the wire (canonical
/// `ECPOINT_COMPRESSED_SIZE`).
const ECPOINT_SIZE: usize = 33;

/// Converts the SDK big-endian [`H160`] into the canonical [`UInt160`]
/// representing the same script hash.
///
/// The SDK stores `H160` in big-endian display order while the canonical
/// `UInt160` stores the little-endian wire form, so the bytes are reversed.
#[must_use]
pub fn uint160_from_script_hash(hash: &H160) -> UInt160 {
	let mut wire = *hash.as_fixed_bytes();
	wire.reverse();
	UInt160::from(wire)
}

/// Converts a canonical [`UInt160`] into the SDK big-endian [`H160`]
/// representing the same script hash (the inverse of
/// [`uint160_from_script_hash`]).
#[must_use]
pub fn script_hash_from_uint160(hash: &UInt160) -> H160 {
	let mut display = hash.to_array();
	display.reverse();
	H160(display)
}

/// Hashes witness rules through their canonical binary encoding, so SDK
/// containers can hash rules without requiring `Hash` on the node-owned
/// types (the dependency pin may predate the `Hash` derives there).
pub fn hash_rules<H: Hasher>(rules: &[WitnessRule], state: &mut H) {
	rules.len().hash(state);
	for rule in rules {
		rule.to_array().hash(state);
	}
}

impl NeoSerializable for WitnessCondition {
	type Error = TransactionError;

	fn size(&self) -> usize {
		// The canonical model already implements the exact protocol size
		// (type byte included).
		WitnessCondition::size(self)
	}

	fn encode(&self, writer: &mut Encoder) {
		writer.write_u8(self.condition_type().to_byte());
		match self {
			WitnessCondition::Boolean { value } => writer.write_bool(*value),
			WitnessCondition::Not { condition } => condition.encode(writer),
			WitnessCondition::And { conditions } | WitnessCondition::Or { conditions } => {
				if let Err(e) = writer.write_var_int(conditions.len() as i64) {
					tracing::warn!(error = %e, "Failed to encode witness condition list length");
				}
				for condition in conditions {
					condition.encode(writer);
				}
			},
			WitnessCondition::ScriptHash { hash } | WitnessCondition::CalledByContract { hash } => {
				writer.write_bytes(&hash.to_array());
			},
			WitnessCondition::Group { group } | WitnessCondition::CalledByGroup { group } => {
				writer.write_bytes(group);
			},
			WitnessCondition::CalledByEntry => {},
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		decode_condition(reader, WitnessCondition::MAX_NESTING_DEPTH)
	}

	fn to_array(&self) -> Vec<u8> {
		let mut writer = Encoder::new();
		self.encode(&mut writer);
		writer.to_bytes()
	}
}

impl NeoSerializable for WitnessRule {
	type Error = TransactionError;

	fn size(&self) -> usize {
		// action byte + condition (canonical size includes the type byte).
		WitnessRule::size(self)
	}

	fn encode(&self, writer: &mut Encoder) {
		writer.write_u8(self.action.to_byte());
		self.condition.encode(writer);
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		let action = WitnessRuleAction::from_byte(reader.read_u8_safe()?)
			.ok_or(TransactionError::InvalidTransaction)?;
		let condition = decode_condition(reader, WitnessCondition::MAX_NESTING_DEPTH)?;
		Ok(WitnessRule { action, condition })
	}

	fn to_array(&self) -> Vec<u8> {
		let mut writer = Encoder::new();
		self.encode(&mut writer);
		writer.to_bytes()
	}
}

/// Decodes a condition, enforcing the C# nesting-depth budget.
fn decode_condition(
	reader: &mut Decoder,
	depth: usize,
) -> Result<WitnessCondition, TransactionError> {
	if depth == 0 {
		return Err(TransactionError::InvalidWitnessCondition);
	}
	let condition_type = WitnessConditionType::from_byte(reader.read_u8_safe()?)
		.ok_or(TransactionError::InvalidTransaction)?;
	match condition_type {
		WitnessConditionType::Boolean => {
			Ok(WitnessCondition::Boolean { value: reader.read_bool_safe()? })
		},
		WitnessConditionType::Not => {
			Ok(WitnessCondition::Not { condition: Box::new(decode_condition(reader, depth - 1)?) })
		},
		WitnessConditionType::And | WitnessConditionType::Or => {
			let len = read_bounded_len(reader, WitnessCondition::MAX_SUBITEMS)?;
			let mut conditions = Vec::with_capacity(len);
			for _ in 0..len {
				conditions.push(decode_condition(reader, depth - 1)?);
			}
			if condition_type == WitnessConditionType::And {
				Ok(WitnessCondition::And { conditions })
			} else {
				Ok(WitnessCondition::Or { conditions })
			}
		},
		WitnessConditionType::ScriptHash => {
			Ok(WitnessCondition::ScriptHash { hash: read_uint160(reader)? })
		},
		WitnessConditionType::CalledByContract => {
			Ok(WitnessCondition::CalledByContract { hash: read_uint160(reader)? })
		},
		WitnessConditionType::Group => {
			Ok(WitnessCondition::Group { group: reader.read_bytes(ECPOINT_SIZE)? })
		},
		WitnessConditionType::CalledByGroup => {
			Ok(WitnessCondition::CalledByGroup { group: reader.read_bytes(ECPOINT_SIZE)? })
		},
		WitnessConditionType::CalledByEntry => Ok(WitnessCondition::CalledByEntry),
	}
}

fn read_bounded_len(reader: &mut Decoder, max_len: usize) -> Result<usize, TransactionError> {
	let len: usize = reader
		.read_var_int()?
		.try_into()
		.map_err(|_| TransactionError::InvalidWitnessCondition)?;
	if len > max_len {
		return Err(TransactionError::InvalidWitnessCondition);
	}
	Ok(len)
}

fn read_uint160(reader: &mut Decoder) -> Result<UInt160, TransactionError> {
	let bytes = reader.read_bytes(UInt160::LENGTH)?;
	UInt160::from_bytes(&bytes).map_err(|_| TransactionError::InvalidTransaction)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		codec::Decoder,
		config::{NeoConstants, TestConstants},
		crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
		neo_types::ScriptHashExtension,
	};
	use primitive_types::H160;

	fn group() -> Vec<u8> {
		let mut bytes = vec![0x02];
		bytes.extend_from_slice(&[0x11; ECPOINT_SIZE - 1]);
		bytes
	}

	#[test]
	fn test_decode_boolean_condition() {
		let json = r#"{"action": "Allow","condition": {"type": "Boolean","expression": false}}"#;
		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with Boolean condition");
		assert_eq!(rule.action, WitnessRuleAction::Allow);
		assert!(matches!(rule.condition, WitnessCondition::Boolean { value: false }));
	}

	#[test]
	fn test_rejects_legacy_string_boolean() {
		// The pre-convergence SDK codec accepted `"expression": "false"`
		// strings; the canonical node JSON uses real booleans only.
		let json = r#"{"action": "Allow","condition": {"type": "Boolean","expression": "false"}}"#;
		assert!(serde_json::from_str::<WitnessRule>(json).is_err());
	}

	#[test]
	fn test_script_hash_condition_serialize_deserialize() {
		let hash_hex = TestConstants::DEFAULT_ACCOUNT_SCRIPT_HASH;
		let sdk_hash =
			H160::from_hex(hash_hex).expect("Failed to decode DEFAULT_ACCOUNT_SCRIPT_HASH hex");
		let condition = WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&sdk_hash) };

		// Wire bytes: type byte + UInt160 little-endian (the reverse of the
		// SDK big-endian display form).
		let mut expected = vec![0x18];
		expected.extend_from_slice(&uint160_from_script_hash(&sdk_hash).to_array());

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(writer.to_bytes(), expected);
		assert_eq!(condition.to_array(), expected);

		let mut reader = Decoder::new(&expected);
		assert_eq!(WitnessCondition::decode(&mut reader).unwrap(), condition);
	}

	#[test]
	fn test_decode_not_condition() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "Not",
            "expression": {
                "type": "Not",
                "expression": {
                    "type": "CalledByEntry"
                }
            }
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with nested Not condition");

		assert!(matches!(
			rule.condition,
			WitnessCondition::Not { condition: boxed } if matches!(*boxed, WitnessCondition::Not { .. })
		));
	}

	#[test]
	fn test_and_condition_serialize_deserialize() {
		let condition = WitnessCondition::And {
			conditions: vec![
				WitnessCondition::Boolean { value: true },
				WitnessCondition::Boolean { value: false },
			],
		};

		let bytes =
			hex::decode("020200010000").expect("Failed to decode hex bytes for And condition");

		let deserialized = {
			let mut reader = Decoder::new(&bytes);
			WitnessCondition::decode(&mut reader).unwrap()
		};
		assert_eq!(condition, deserialized);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(bytes, writer.to_bytes());
	}

	#[test]
	fn test_not_condition_serialize_deserialize() {
		let condition =
			WitnessCondition::Not { condition: Box::new(WitnessCondition::CalledByEntry) };

		let bytes = hex::decode("0120").expect("Failed to decode hex bytes for Not condition");

		let deserialized = {
			let mut reader = Decoder::new(&bytes);
			WitnessCondition::decode(&mut reader).unwrap()
		};
		assert_eq!(condition, deserialized);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(bytes, writer.to_bytes());
	}

	#[test]
	fn test_called_by_group_json_parses_group_bytes() {
		let json = r#"{
        "action": "Deny",
        "condition": {
            "type": "CalledByGroup",
            "group": "035a1ced7ae274a881c3f479452c8bca774c89f653d54c5c5959a01371a8c696fd"
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with CalledByGroup condition");

		let WitnessCondition::CalledByGroup { group } = rule.condition else {
			panic!("expected CalledByGroup condition");
		};
		assert_eq!(group.len(), ECPOINT_SIZE);
	}

	#[test]
	fn test_group_condition_invalid_key_rejected() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "Group",
            "group": "deadbeef"
        }
    }"#;

		let result: Result<WitnessRule, _> = serde_json::from_str(json);
		assert!(result.is_err());
	}

	#[test]
	fn test_decode_or_condition() {
		let json = r#"{
        "action": "Deny",
        "condition": {
            "type": "Or",
            "expressions": [
                {"type": "Group", "group": "023be7b6742268f4faca4835718f3232ddc976855d5ef273524cea36f0e8d102f3"},
                {"type": "CalledByEntry"}
            ]
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with Or condition");

		assert!(matches!(
			rule.condition,
			WitnessCondition::Or { conditions } if conditions.len() == 2
		));
	}

	#[test]
	fn test_called_by_group_condition_serialize_deserialize() {
		let key: &str = TestConstants::DEFAULT_ACCOUNT_PUBLIC_KEY;
		let encoded = Secp256r1PublicKey::from_encoded(key)
			.expect("Failed to decode DEFAULT_ACCOUNT_PUBLIC_KEY")
			.get_encoded(true);
		let condition = WitnessCondition::CalledByGroup { group: encoded.clone() };

		let bytes = hex::decode(format!("29{}", key))
			.expect("Failed to decode hex bytes for CalledByGroup condition");

		let deserialized = {
			let mut reader = Decoder::new(&bytes);
			WitnessCondition::decode(&mut reader).unwrap()
		};
		assert_eq!(condition, deserialized);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(bytes, writer.to_bytes());
	}

	#[test]
	fn test_group_condition_serialize_deserialize() {
		let condition = WitnessCondition::Group { group: group() };

		let mut expected = vec![0x19];
		expected.extend_from_slice(&group());

		let mut reader = Decoder::new(&expected);
		assert_eq!(WitnessCondition::decode(&mut reader).unwrap(), condition);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(writer.to_bytes(), expected);
	}

	#[test]
	fn test_called_by_entry_serialize_deserialize() {
		let condition = WitnessCondition::CalledByEntry;

		let bytes =
			hex::decode("20").expect("Failed to decode hex bytes for CalledByEntry condition");

		let deserialized = {
			let mut reader = Decoder::new(&bytes);
			WitnessCondition::decode(&mut reader).unwrap()
		};
		assert_eq!(condition, deserialized);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(bytes, writer.to_bytes());
	}

	#[test]
	fn test_called_by_contract_serialize_deserialize() {
		let hash_hex = TestConstants::DEFAULT_ACCOUNT_SCRIPT_HASH;
		let sdk_hash =
			H160::from_hex(hash_hex).expect("Failed to decode DEFAULT_ACCOUNT_SCRIPT_HASH hex");
		let condition =
			WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&sdk_hash) };

		let mut expected = vec![0x28];
		expected.extend_from_slice(&uint160_from_script_hash(&sdk_hash).to_array());

		let mut reader = Decoder::new(&expected);
		assert_eq!(WitnessCondition::decode(&mut reader).unwrap(), condition);

		let mut writer = Encoder::new();
		condition.encode(&mut writer);
		assert_eq!(writer.to_bytes(), expected);
	}

	#[test]
	fn test_decode_script_hash_condition() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "ScriptHash",
            "hash": "ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5"
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with ScriptHash condition");

		assert!(matches!(rule.condition, WitnessCondition::ScriptHash { .. }));
	}

	#[test]
	fn test_decode_group_condition() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "Group",
            "group": "0352321377ac7b4e1c4c2ebfe28f4d82fa3c213f7ccfcc9dac62da37fb9b433f0c"
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with Group condition");

		assert!(matches!(rule.condition, WitnessCondition::Group { .. }));
	}

	#[test]
	fn test_decode_called_by_entry_condition() {
		let json = r#"{
        "action": "Deny",
        "condition": {
            "type": "CalledByEntry"
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with CalledByEntry condition");

		assert_eq!(rule.condition, WitnessCondition::CalledByEntry);
	}

	#[test]
	fn test_decode_called_by_contract_condition() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "CalledByContract",
            "hash": "ef4073a0f2b305a38ec4050e4d3d28bc40ea63e4"
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with CalledByContract condition");

		assert!(matches!(rule.condition, WitnessCondition::CalledByContract { .. }));
	}

	#[test]
	fn test_and_condition_decode() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "And",
            "expressions": [
                {"type": "CalledByEntry"},
                {"type": "Group", "group": "021821807f923a3da004fb73871509d7635bcc05f41edef2a3ca5c941d8bbc1231"},
                {"type": "Boolean", "expression": true}
            ]
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json).expect(
			"Failed to decode WitnessRule JSON with And condition containing multiple expressions",
		);

		assert!(matches!(
			rule.condition,
			WitnessCondition::And { conditions } if conditions.len() == 3
		));
	}

	#[test]
	fn test_not_condition_decode() {
		let json = r#"{
        "action": "Allow",
        "condition": {
            "type": "Not",
            "expression": {
                "type": "CalledByEntry"
            }
        }
    }"#;

		let rule: WitnessRule = serde_json::from_str(json)
			.expect("Failed to decode WitnessRule JSON with Not condition");

		assert!(matches!(rule.condition, WitnessCondition::Not { .. }));
	}

	#[test]
	fn test_validation_rejects_too_many_expressions() {
		let condition = WitnessCondition::And {
			conditions: (0..=NeoConstants::MAX_SIGNER_SUBITEMS)
				.map(|_| WitnessCondition::Boolean { value: true })
				.collect(),
		};
		assert!(!condition.is_valid(WitnessCondition::MAX_NESTING_DEPTH));
		assert!(
			!WitnessRule::new(WitnessRuleAction::Allow, condition).is_valid(),
			"rules with too many expressions must be invalid"
		);
	}

	#[test]
	fn test_validation_depth_matches_node() {
		let deep = WitnessCondition::Not {
			condition: Box::new(WitnessCondition::Not {
				condition: Box::new(WitnessCondition::Not {
					condition: Box::new(WitnessCondition::CalledByEntry),
				}),
			}),
		};
		// Three nested `Not`s need a depth budget of four and exceed the
		// protocol default of three (canonical `MAX_NESTING_DEPTH`).
		assert!(!deep.is_valid(3));
		assert!(deep.is_valid(4));
		assert!(!WitnessRule::new(WitnessRuleAction::Allow, deep).is_valid());

		let nested_and = WitnessCondition::And {
			conditions: vec![WitnessCondition::And {
				conditions: vec![WitnessCondition::Boolean { value: true }],
			}],
		};
		assert!(nested_and.is_valid(WitnessCondition::MAX_NESTING_DEPTH));
	}

	#[test]
	fn test_json_round_trips_nested_conditions() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::Or {
				conditions: vec![
					WitnessCondition::CalledByGroup { group: group() },
					WitnessCondition::Not { condition: Box::new(WitnessCondition::CalledByEntry) },
				],
			},
		);

		let json = rule.to_json();
		assert_eq!(WitnessRule::from_json(&json).unwrap(), rule);
	}

	#[test]
	fn test_rule_size_matches_binary_layout() {
		let rule = WitnessRule::new(
			WitnessRuleAction::Allow,
			WitnessCondition::And {
				conditions: vec![
					WitnessCondition::CalledByEntry,
					WitnessCondition::ScriptHash { hash: UInt160::zero() },
				],
			},
		);

		// action(1) + type(1) + array var-int(1) + entry(1) + scripthash(1 + 20)
		assert_eq!(rule.size(), 1 + 1 + 1 + 1 + 21);
		assert_eq!(rule.to_array().len(), rule.size());
	}
}
