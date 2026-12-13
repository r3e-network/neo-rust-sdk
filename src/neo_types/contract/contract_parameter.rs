//! The RPC-facing contract parameter.
//!
//! This module re-exports the canonical [`ContractParameter`] from the node
//! workspace. The canonical type stores a single [`ContractParameterValue`]
//! and its serde form IS the C# wire form: the `"type"` tag is the C# enum
//! name, byte arrays and signatures are Base64 strings, integers are decimal
//! strings of any magnitude and hashes are `"0x"`-prefixed display hex. A
//! null value (`Any`/`Void`/`InteropInterface`) omits the `"value"` key.
//!
//! The SDK ergonomics — SDK hash types ([`primitive_types::H160`]), typed
//! extractors and the lossy `serde_json::Value` converter — live in the
//! [`ContractParameterExt`] extension trait.

pub use neo3_smart_contract::{ContractParameter, ContractParameterValue};

use crate::{
	ContractParameterType, NNSName, NefFile, NefFileExt, ValueExtension,
	crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
	neo_contract::Role,
	neo_crypto::utils::FromHexString,
	neo_types::{
		TypeError, h256_from_uint256, script_hash_from_uint160, uint160_from_script_hash,
		uint256_from_h256,
	},
};
use num_traits::ToPrimitive;
use primitive_types::{H160, H256};
use serde_json::Value;

pub(super) const MAX_MAP_KEY_BYTES: usize = 64;

pub(super) const MAX_PARAMETER_DEPTH: usize = 32;

// Signed 256-bit integers have one extra negative value, -2^255.
pub(crate) fn fits_vm_integer(n: &num_bigint::BigInt) -> bool {
	n.bits() <= 255
		|| (n.bits() == 256
			&& n.sign() == num_bigint::Sign::Minus
			&& n.trailing_zeros() == Some(255))
}

// Use the value the VM sees. Text, hashes, signatures and public keys
// all become ByteString keys, regardless of their ABI type.
#[derive(PartialEq, Eq, Hash)]
enum MapKey<'a> {
	Boolean(bool),
	Integer(&'a num_bigint::BigInt),
	Bytes(std::borrow::Cow<'a, [u8]>),
}

fn map_key(key: &ContractParameter) -> Result<MapKey<'_>, String> {
	use ContractParameterValue as V;
	use std::borrow::Cow;
	let bytes = match &key.value {
		V::Boolean(flag) => return Ok(MapKey::Boolean(*flag)),
		V::Integer(n) if fits_vm_integer(n) => return Ok(MapKey::Integer(n)),
		V::Integer(_) => return Err("Integer is outside the signed 256-bit VM range".into()),
		V::Hash160(h) => Cow::Owned(h.to_bytes()),
		V::Hash256(h) => Cow::Owned(h.to_bytes()),
		V::ByteArray(bytes) | V::PublicKey(bytes) | V::Signature(bytes) => {
			Cow::Borrowed(bytes.as_slice())
		},
		V::String(text) => Cow::Borrowed(text.as_bytes()),
		_ => return Err("VM map keys must be booleans, integers or byte strings".into()),
	};
	if bytes.len() > MAX_MAP_KEY_BYTES {
		return Err(format!(
			"VM map key has {} bytes, maximum is {MAX_MAP_KEY_BYTES}",
			bytes.len()
		));
	}
	Ok(MapKey::Bytes(bytes))
}

pub(crate) fn validate_map_keys(
	entries: &[(ContractParameter, ContractParameter)],
) -> Result<(), String> {
	let mut seen =
		std::collections::HashSet::with_capacity(if entries.len() > 1 { entries.len() } else { 0 });
	for (i, (key, _)) in entries.iter().enumerate() {
		let key = map_key(key).map_err(|e| format!("Map[{i}].key {e}"))?;
		if entries.len() > 1 && !seen.insert(key) {
			return Err(format!("Map[{i}].key Duplicate VM map key"));
		}
	}
	Ok(())
}

// Validate programmatically built arguments before the RPC serializer
// recursively materializes the parameter tree.
pub(crate) fn validate_rpc_parameter(
	param: &ContractParameter,
	depth: usize,
) -> Result<(), String> {
	use ContractParameterValue as V;
	match &param.value {
		V::Array(_) | V::Map(_) if depth >= MAX_PARAMETER_DEPTH => {
			return Err(format!("Contract parameter nesting exceeds {MAX_PARAMETER_DEPTH} levels"));
		},
		V::Array(items) => {
			for (i, child) in items.iter().enumerate() {
				validate_rpc_parameter(child, depth + 1).map_err(|e| format!("[{i}] {e}"))?;
			}
		},
		V::Map(entries) => {
			validate_map_keys(entries)?;
			for (i, (_, value)) in entries.iter().enumerate() {
				validate_rpc_parameter(value, depth + 1)
					.map_err(|e| format!("Map[{i}].value {e}"))?;
			}
		},
		V::Integer(n) if !fits_vm_integer(n) => {
			return Err("Integer is outside the signed 256-bit VM range".into());
		},
		V::Void | V::InteropInterface => {
			return Err("Cannot pass Void or InteropInterface as a contract argument".into());
		},
		_ => {},
	}
	Ok(())
}

/// Ergonomic helpers for the canonical [`ContractParameter`].
///
/// The canonical constructors cover the node's own types
/// (`integer(BigInt)`, `hash160(UInt160)`, ...) and intentionally shadow any
/// extension methods of the same name, so this trait only carries the SDK
/// flavored surface: `bool`, `h160(&H160)`, `h256(&H256)`, `public_key`,
/// `signature(&str)`, `any()` plus the typed extractors.
pub trait ContractParameterExt: Sized {
	/// Creates a boolean parameter.
	fn bool(value: bool) -> Self;

	/// Creates a `Hash160` parameter from the SDK script-hash type.
	fn h160(value: &H160) -> Self;

	/// Creates a `Hash256` parameter from the SDK hash type.
	fn h256(value: &H256) -> Self;

	/// Creates a `PublicKey` parameter (33-byte compressed form).
	fn public_key(value: &Secp256r1PublicKey) -> Self;

	/// Creates a `Signature` parameter from 64-byte hex text (C# `SetValue`).
	fn signature(value: &str) -> Result<Self, String>;

	/// Creates the dynamic `Any` parameter.
	fn any() -> Self;

	/// Creates a `ByteArray` parameter from a NEF file after checksum repair.
	fn try_from_nef_file(value: &NefFile) -> Result<Self, TypeError>;

	/// Like [`Self::try_from_nef_file`], but repairs any NEF and never fails.
	fn from_nef_file(value: &NefFile) -> Self;

	/// Lossy conversion of an arbitrary JSON value into a parameter.
	/// Integers that fit i64 or u64 are exact. For larger integers use
	/// [crate::neo_types::parse_contract_data] on the original JSON input.
	fn from_json_value(value: Value) -> Self;

	/// The `ContractParameterType` this value represents.
	fn get_type(&self) -> ContractParameterType;

	/// Extracts the boolean value.
	fn to_bool(&self) -> Result<bool, String>;

	/// Extracts the integer value in `i64` range.
	fn to_integer(&self) -> Result<i64, String>;

	/// Extracts the raw bytes of a `ByteArray` value.
	fn to_byte_array(&self) -> Result<Vec<u8>, String>;

	/// Extracts the string value.
	fn to_string(&self) -> Result<String, String>;

	/// Extracts the hash160 value as the SDK script-hash type.
	fn to_h160(&self) -> Result<H160, String>;

	/// Extracts the hash256 value as the SDK hash type.
	fn to_h256(&self) -> Result<H256, String>;

	/// Extracts the public key value.
	fn to_public_key(&self) -> Result<Secp256r1PublicKey, String>;

	/// Extracts the raw signature bytes.
	fn to_signature(&self) -> Result<Vec<u8>, String>;

	/// Extracts the array items.
	fn to_array(&self) -> Result<Vec<ContractParameter>, String>;

	/// Extracts the map entries in wire order.
	fn to_map(&self) -> Result<Vec<(ContractParameter, ContractParameter)>, String>;

	/// Extracts bytes from a `ByteArray` value.
	fn as_bytes(&self) -> Result<Vec<u8>, String>;

	/// Extracts a string value.
	fn as_string(&self) -> Result<String, String>;

	/// Extracts a public key from a `PublicKey` or `ByteArray` value.
	fn as_public_key(&self) -> Result<Secp256r1PublicKey, String>;

	/// Extracts signature bytes from a `Signature` or `ByteArray` value.
	fn as_signature(&self) -> Result<Vec<u8>, String>;
}

impl ContractParameterExt for ContractParameter {
	fn bool(value: bool) -> Self {
		Self::boolean(value)
	}

	fn h160(value: &H160) -> Self {
		Self::hash160(uint160_from_script_hash(value))
	}

	fn h256(value: &H256) -> Self {
		Self::hash256(uint256_from_h256(value))
	}

	fn public_key(value: &Secp256r1PublicKey) -> Self {
		Self::new(ContractParameterValue::PublicKey(value.get_encoded(true)))
	}

	fn signature(value: &str) -> Result<Self, String> {
		// C# `SetValue`: hex-decode the text and require exactly 64 bytes.
		let bytes = value
			.to_string()
			.from_hex_string()
			.map_err(|e| format!("Failed to decode hex: {e}"))?;
		if bytes.len() != 64 {
			return Err(format!("Signature length({}) is not 64", bytes.len()));
		}
		Ok(Self::new(ContractParameterValue::Signature(bytes)))
	}

	fn any() -> Self {
		Self::new(ContractParameterValue::Any)
	}

	fn try_from_nef_file(value: &NefFile) -> Result<Self, TypeError> {
		Ok(Self::byte_array(value.try_to_array()?))
	}

	fn from_nef_file(value: &NefFile) -> Self {
		Self::try_from_nef_file(value).unwrap_or_else(|err| {
			tracing::warn!(
				error = %err,
				"Failed to convert NEF file to contract parameter via safe path; falling back to legacy serializer"
			);
			Self::byte_array(value.to_array())
		})
	}

	fn from_json_value(value: Value) -> Self {
		match value {
			Value::Null => Self::any(),
			Value::Bool(b) => Self::bool(b),
			Value::Number(n) => {
				if let Some(i) = n.as_i64() {
					Self::integer(i.into())
				} else if let Some(u) = n.as_u64() {
					Self::integer(u.into())
				} else {
					Self::string(n.to_string())
				}
			},
			Value::String(s) => Self::string(s),
			Value::Array(a) => Self::array(a.into_iter().map(Self::from_json_value).collect()),
			Value::Object(o) => Self::map(
				o.into_iter()
					.map(|(k, v)| (Self::string(k), Self::from_json_value(v)))
					.collect(),
			),
		}
	}

	fn get_type(&self) -> ContractParameterType {
		match &self.value {
			ContractParameterValue::Boolean(_) => ContractParameterType::Boolean,
			ContractParameterValue::Integer(_) => ContractParameterType::Integer,
			ContractParameterValue::ByteArray(_) => ContractParameterType::ByteArray,
			ContractParameterValue::String(_) => ContractParameterType::String,
			ContractParameterValue::Hash160(_) => ContractParameterType::Hash160,
			ContractParameterValue::Hash256(_) => ContractParameterType::Hash256,
			ContractParameterValue::PublicKey(_) => ContractParameterType::PublicKey,
			ContractParameterValue::Signature(_) => ContractParameterType::Signature,
			ContractParameterValue::Array(_) => ContractParameterType::Array,
			ContractParameterValue::Map(_) => ContractParameterType::Map,
			ContractParameterValue::Null(param_type) => *param_type,
			ContractParameterValue::Void => ContractParameterType::Void,
			ContractParameterValue::InteropInterface => ContractParameterType::InteropInterface,
			ContractParameterValue::Any => ContractParameterType::Any,
		}
	}

	fn to_bool(&self) -> Result<bool, String> {
		match &self.value {
			ContractParameterValue::Boolean(value) => Ok(*value),
			other => Err(format!("Cannot convert {other:?} to bool")),
		}
	}

	fn to_integer(&self) -> Result<i64, String> {
		match &self.value {
			ContractParameterValue::Integer(value) => {
				value.to_i64().ok_or_else(|| format!("Integer {value} exceeds the i64 range"))
			},
			other => Err(format!("Cannot convert {other:?} to i64")),
		}
	}

	fn to_byte_array(&self) -> Result<Vec<u8>, String> {
		match &self.value {
			ContractParameterValue::ByteArray(value) => Ok(value.clone()),
			other => Err(format!("Cannot convert {other:?} to Vec<u8>")),
		}
	}

	fn to_string(&self) -> Result<String, String> {
		match &self.value {
			ContractParameterValue::String(value) => Ok(value.clone()),
			other => Err(format!("Cannot convert {other:?} to String")),
		}
	}

	fn to_h160(&self) -> Result<H160, String> {
		match &self.value {
			ContractParameterValue::Hash160(hash) => Ok(script_hash_from_uint160(hash)),
			other => Err(format!("Cannot convert {other:?} to H160")),
		}
	}

	fn to_h256(&self) -> Result<H256, String> {
		match &self.value {
			ContractParameterValue::Hash256(hash) => Ok(h256_from_uint256(hash)),
			other => Err(format!("Cannot convert {other:?} to H256")),
		}
	}

	fn to_public_key(&self) -> Result<Secp256r1PublicKey, String> {
		match &self.value {
			ContractParameterValue::PublicKey(bytes) => Secp256r1PublicKey::from_bytes(bytes)
				.map_err(|e| format!("Failed to create public key: {e}")),
			other => Err(format!("Cannot convert {other:?} to PublicKey")),
		}
	}

	fn to_signature(&self) -> Result<Vec<u8>, String> {
		match &self.value {
			ContractParameterValue::Signature(bytes) => Ok(bytes.clone()),
			other => Err(format!("Cannot convert {other:?} to Signature")),
		}
	}

	fn to_array(&self) -> Result<Vec<ContractParameter>, String> {
		match &self.value {
			ContractParameterValue::Array(items) => Ok(items.clone()),
			other => Err(format!("Cannot convert {other:?} to Vec<ContractParameter>")),
		}
	}

	fn to_map(&self) -> Result<Vec<(ContractParameter, ContractParameter)>, String> {
		match &self.value {
			ContractParameterValue::Map(entries) => Ok(entries.clone()),
			other => Err(format!("Cannot convert {other:?} to map entries")),
		}
	}

	fn as_bytes(&self) -> Result<Vec<u8>, String> {
		match &self.value {
			ContractParameterValue::ByteArray(bytes) => Ok(bytes.clone()),
			_ => Err(format!(
				"Cannot convert parameter of type {:?} to Vec<u8>. Expected ByteArray.",
				self.get_type()
			)),
		}
	}

	fn as_string(&self) -> Result<String, String> {
		match &self.value {
			ContractParameterValue::String(value) => Ok(value.clone()),
			_ => Err(format!(
				"Cannot convert parameter of type {:?} to String. Expected String.",
				self.get_type()
			)),
		}
	}

	fn as_public_key(&self) -> Result<Secp256r1PublicKey, String> {
		match &self.value {
			ContractParameterValue::PublicKey(bytes) | ContractParameterValue::ByteArray(bytes) => {
				Secp256r1PublicKey::from_bytes(bytes)
					.map_err(|_| "Invalid public key bytes".to_string())
			},
			_ => Err(format!(
				"Invalid type for public key conversion. Expected PublicKey or ByteArray, got {:?}",
				self.get_type()
			)),
		}
	}

	fn as_signature(&self) -> Result<Vec<u8>, String> {
		match &self.value {
			ContractParameterValue::Signature(bytes) | ContractParameterValue::ByteArray(bytes) => {
				Ok(bytes.clone())
			},
			_ => Err(format!(
				"Invalid type for signature conversion. Expected Signature or ByteArray, got {:?}",
				self.get_type()
			)),
		}
	}
}

impl From<NNSName> for ContractParameter {
	fn from(value: NNSName) -> Self {
		Self::string(value.to_string())
	}
}

impl From<&Role> for ContractParameter {
	fn from(value: &Role) -> Self {
		Self::integer((*value as i64).into())
	}
}

impl ValueExtension for ContractParameter {
	fn to_value(&self) -> Value {
		match serde_json::to_value(self) {
			Ok(value) => value,
			Err(e) => {
				tracing::warn!(error = %e, "Error serializing ContractParameter");
				Value::Null
			},
		}
	}
}

impl ValueExtension for Vec<ContractParameter> {
	fn to_value(&self) -> Value {
		self.iter().map(|x| x.to_value()).collect()
	}
}

#[cfg(test)]
mod tests {
	use super::{ContractParameter, ContractParameterExt, ContractParameterValue};
	use crate::{
		ContractParameterType, NefFile, NefFileExt, ValueExtension, crypto::Secp256r1PublicKey,
		neo_types::script_hash::ScriptHashExtension,
	};
	use num_bigint::BigInt;
	use primitive_types::{H160, H256};

	#[test]
	fn test_try_from_nef_file_ref_rejects_invalid_nef() {
		// The canonical codec rejects compilers longer than the 64-byte fixed
		// field at serialization time (the constructor does not validate).
		let mut nef = NefFile::new("x".repeat(65), vec![1, 2, 3]);
		nef.update_checksum();

		assert!(matches!(
			ContractParameter::try_from_nef_file(&nef),
			Err(crate::neo_types::TypeError::InvalidEncoding(message))
				if message.contains("Compiler")
		));
	}

	#[test]
	fn test_from_nef_file_ref_repairs_checksum_via_legacy_wrapper() {
		let mut stale = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);
		stale.checksum = 0;

		let repaired = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);

		assert_eq!(
			ContractParameter::from_nef_file(&stale),
			ContractParameter::byte_array(repaired.try_to_array().unwrap())
		);
	}

	#[test]
	fn test_try_from_nef_file_owned_matches_legacy_for_valid_nef() {
		let nef = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);

		assert_eq!(
			ContractParameter::try_from_nef_file(&nef).unwrap(),
			ContractParameter::from_nef_file(&nef)
		);
	}

	#[test]
	fn test_string_from_string() {
		let param = ContractParameter::string("value".to_string());
		assert_eq!(param.get_type(), ContractParameterType::String);
		assert!(matches!(&param.value, ContractParameterValue::String(value) if value == "value"));
	}

	#[test]
	fn test_bytes_from_bytes() {
		let bytes = vec![0x01, 0x01];
		let param = ContractParameter::byte_array(bytes.clone());
		assert_eq!(param.get_type(), ContractParameterType::ByteArray);
		assert_eq!(param.to_byte_array().expect("Should decode bytes"), bytes);
	}

	#[test]
	fn test_bytes_from_hex_string() {
		let param = ContractParameter::byte_array(
			hex::decode("a602").expect("Should be able to decode valid hex string in test"),
		);
		assert_eq!(param.get_type(), ContractParameterType::ByteArray);
		assert_eq!(
			param.to_byte_array().expect("Should be able to convert to byte array"),
			vec![0xa6, 0x02]
		);
	}

	#[test]
	fn test_array_from_array() {
		let params = vec![
			ContractParameter::string("value".to_string()),
			ContractParameter::byte_array(
				hex::decode("0101").expect("Should be able to decode valid hex string in test"),
			),
		];

		let param = ContractParameter::array(params.clone());
		assert_eq!(param.get_type(), ContractParameterType::Array);
		assert_eq!(param.to_array().expect("Should be able to convert to array"), params);
	}

	#[test]
	fn test_array_from_empty() {
		let param = ContractParameter::array(Vec::new());
		assert!(param.to_array().expect("Should be able to convert to array").is_empty());
	}

	#[test]
	fn test_nested_array() {
		let nested_params = vec![
			ContractParameter::integer(420.into()),
			ContractParameter::integer(1024.into()),
			ContractParameter::string("neow3j:)".to_string()),
			ContractParameter::integer(10.into()),
		];

		let params = vec![
			ContractParameter::string("value".to_string()),
			ContractParameter::byte_array(
				hex::decode("0101").expect("Should be able to decode valid hex string in test"),
			),
			ContractParameter::array(nested_params),
			ContractParameter::integer(55.into()),
		];

		let param = ContractParameter::array(params);

		assert_eq!(param.get_type(), ContractParameterType::Array);
		assert_eq!(
			param.to_array().expect("Should be able to convert to array")[2].get_type(),
			ContractParameterType::Array
		);
	}

	#[test]
	fn test_map() {
		let param = ContractParameter::map(vec![(
			ContractParameter::integer(1.into()),
			ContractParameter::string("first".to_string()),
		)]);

		assert_eq!(param.get_type(), ContractParameterType::Map);
		let entries = param.to_map().expect("Should be able to convert to map");
		let (key, value) = entries.first().expect("Map should not be empty in test");
		assert_eq!(*key, ContractParameter::integer(1.into()));
		assert_eq!(*value, ContractParameter::string("first".to_string()));
	}

	#[test]
	fn test_nested_map() {
		let inner_map = ContractParameter::map(vec![(
			ContractParameter::string("halo".to_string()),
			ContractParameter::integer(1234.into()),
		)]);

		let param =
			ContractParameter::map(vec![(ContractParameter::integer(16.into()), inner_map)]);

		let entries = param.to_map().expect("Should be able to convert to map");
		assert_eq!(entries.len(), 1);

		let inner_param = &entries
			.iter()
			.find(|(key, _)| *key == ContractParameter::integer(16.into()))
			.expect("Map should contain key 16 in test")
			.1;
		let inner_entries = inner_param.to_map().expect("Should be able to convert to map");
		let (key, value) = inner_entries.first().expect("Inner map should not be empty in test");
		assert_eq!(*key, ContractParameter::string("halo".to_string()));
		assert_eq!(*value, ContractParameter::integer(1234.into()));
	}

	#[test]
	fn test_serialize_deserialize() {
		let inner_map_param = ContractParameter::map(vec![
			(ContractParameter::integer(5.into()), ContractParameter::string("value".to_string())),
			(
				ContractParameter::byte_array(vec![0x01, 0x02, 0x03]),
				ContractParameter::integer(5.into()),
			),
		]);

		let param = ContractParameter::array(vec![
			ContractParameter::integer(1000.into()),
			ContractParameter::integer(2000.into()),
			inner_map_param,
		]);

		// Serialize
		let json = serde_json::to_string(&param)
			.expect("Should be able to serialize ContractParameter to JSON in test");

		// Deserialize
		let deserialized: ContractParameter = serde_json::from_str(&json)
			.expect("Should be able to deserialize ContractParameter from JSON in test");

		// Assert
		assert_eq!(deserialized, param);

		// Round trip
		let roundtrip_json = serde_json::to_string(&deserialized)
			.expect("Should be able to serialize ContractParameter to JSON in test");
		let roundtrip = serde_json::from_str::<ContractParameter>(&roundtrip_json)
			.expect("Should be able to deserialize ContractParameter from JSON in test");

		assert_eq!(roundtrip, param);
	}

	#[test]
	fn test_bytes_equals() {
		let param1 = ContractParameter::byte_array(
			hex::decode("796573").expect("Should be able to decode valid hex string in test"),
		);
		let param2 = ContractParameter::byte_array(vec![0x79, 0x65, 0x73]);
		assert_eq!(param1, param2);
	}

	#[test]
	fn test_bytes_from_string() {
		let param = ContractParameter::byte_array("Neo".as_bytes().to_vec());
		assert_eq!(param.get_type(), ContractParameterType::ByteArray);
		assert_eq!(param.to_byte_array().expect("Should be able to convert to byte array"), b"Neo");
	}

	#[test]
	fn test_bool() {
		let param = ContractParameter::bool(false);
		assert_eq!(param.get_type(), ContractParameterType::Boolean);
		assert!(!param.to_bool().expect("Should be able to convert to bool"));
	}

	#[test]
	fn test_int() {
		let param = ContractParameter::integer(10.into());
		assert_eq!(param.get_type(), ContractParameterType::Integer);
		assert_eq!(param.to_integer().expect("Should be able to convert to integer"), 10);
	}

	#[test]
	fn test_h160() {
		let hash = H160::from([0u8; 20]);
		let param = ContractParameter::h160(&hash);
		assert_eq!(param.get_type(), ContractParameterType::Hash160);
		assert_eq!(param.to_h160().expect("Should be able to convert to H160"), hash);
	}

	#[test]
	fn test_h256() {
		let hash = H256::from([0u8; 32]);
		let param = ContractParameter::h256(&hash);
		assert_eq!(param.get_type(), ContractParameterType::Hash256);
		assert_eq!(param.to_h256().expect("Should be able to convert to H256"), hash);
	}

	#[test]
	fn test_public_key() {
		let key = hex::decode("03b4af8efe55d98b44eedfcfaa39642fd5d53ad543d18d3cc2db5880970a4654f6")
			.expect("Should be able to decode valid hex string in test");
		let key = Secp256r1PublicKey::from_bytes(&key)
			.expect("Should be able to create public key from valid bytes in test");
		let param = ContractParameter::public_key(&key);
		assert_eq!(param.get_type(), ContractParameterType::PublicKey);
		assert_eq!(param.to_public_key().expect("Should be able to convert to public key"), key);
	}

	#[test]
	fn test_signature() {
		let hex_text = "ab".repeat(64); // 64-byte signature
		let param = ContractParameter::signature(&hex_text).expect("Valid 64-byte signature");
		assert_eq!(param.get_type(), ContractParameterType::Signature);
		assert_eq!(
			param.to_signature().expect("Should be able to convert to signature"),
			vec![0xab; 64]
		);
	}

	#[test]
	fn test_signature_rejects_wrong_length() {
		// C# `SetValue` throws a FormatException for non-64-byte signatures.
		assert!(ContractParameter::signature("0102").is_err());
	}

	#[test]
	fn create_from_various_types() {
		let string_param = ContractParameter::string("hello".into());
		assert_eq!(string_param.get_type(), ContractParameterType::String);
		assert_eq!(string_param.to_string().expect("Should be able to convert"), "hello");

		let bool_param = ContractParameter::bool(true);
		assert_eq!(bool_param.get_type(), ContractParameterType::Boolean);
		assert!(bool_param.to_bool().expect("Should be able to convert"));

		let int_param = ContractParameter::integer(10.into());
		assert_eq!(int_param.get_type(), ContractParameterType::Integer);
		assert_eq!(int_param.to_integer().expect("Should be able to convert"), 10);
	}

	#[test]
	fn create_array_from_vec() {
		let items =
			vec![ContractParameter::integer(1.into()), ContractParameter::string("test".into())];

		let param = ContractParameter::array(items);

		assert_eq!(param.get_type(), ContractParameterType::Array);

		let array = param.to_array().expect("Should be able to convert to array");
		assert_eq!(array.len(), 2);
		assert_eq!(array[0].get_type(), ContractParameterType::Integer);
		assert_eq!(array[0].to_integer().expect("Should be able to convert"), 1);
		assert_eq!(array[1].get_type(), ContractParameterType::String);
		assert_eq!(array[1].to_string().expect("Should be able to convert"), "test");
	}

	#[test]
	fn create_map_from_pairs() {
		let param = ContractParameter::map(vec![(
			ContractParameter::string("key".to_string()),
			ContractParameter::integer(1.into()),
		)]);

		assert_eq!(param.get_type(), ContractParameterType::Map);

		let entries = param.to_map().expect("Should be able to convert to map");
		let (key, _value) = entries.first().expect("Map should not be empty in test");
		assert_eq!(key.get_type(), ContractParameterType::String);
		assert_eq!(key.to_string().expect("Should be able to convert"), "key");
	}

	#[test]
	fn contract_parameter_to_value_is_structured_json() {
		let parameter = ContractParameter::string("neo".to_string());
		assert_eq!(parameter.to_value(), serde_json::to_value(&parameter).unwrap());
	}

	#[test]
	fn equality_operator() {
		let p1 = ContractParameter::integer(1.into());
		let p2 = ContractParameter::integer(1.into());
		assert_eq!(p1, p2);

		let p3 = ContractParameter::string("test".into());
		assert_ne!(p1, p3);
	}

	#[test]
	fn serde_and_json_use_the_csharp_wire_form() {
		// The canonical type IS the RPC type: serde delegates to
		// to_json/from_json, so the wire form matches C# exactly.
		assert_eq!(
			serde_json::to_value(ContractParameter::integer(BigInt::from(-25))).unwrap(),
			serde_json::json!({"type": "Integer", "value": "-25"})
		);
		assert_eq!(
			serde_json::to_value(ContractParameter::byte_array(b"hi".to_vec())).unwrap(),
			serde_json::json!({"type": "ByteArray", "value": "aGk="})
		);
		assert_eq!(
			serde_json::to_value(ContractParameter::any()).unwrap(),
			serde_json::json!({"type": "Any"})
		);

		// Hashes round-trip through the 0x-prefixed display form.
		let hash = H160::from([1u8; 20]);
		let param = ContractParameter::h160(&hash);
		let json = serde_json::to_value(&param).unwrap();
		let reparsed = ContractParameter::from_json(&json).unwrap();
		assert_eq!(reparsed, param);
		assert_eq!(reparsed.to_h160().unwrap(), hash);
	}

	#[test]
	fn parses_the_csharp_wire_form() {
		let param = ContractParameter::from_json(&serde_json::json!(
			{"type": "Hash160", "value": "0x0bf916d727c75f2e51e1ab2c476304513da59701"}
		))
		.expect("Valid wire-form parameter");
		assert_eq!(
			param.to_h160().expect("Hash160 parameter").to_hex(),
			"0bf916d727c75f2e51e1ab2c476304513da59701"
		);

		// Null-valued types omit the "value" key.
		assert!(matches!(
			ContractParameter::from_json(&serde_json::json!({"type": "Void"}))
				.expect("Void parameter")
				.value,
			ContractParameterValue::Void
		));
	}

	#[test]
	fn unsigned_json_numbers_remain_integer_parameters() {
		let value = ContractParameter::from_json_value(serde_json::json!(u64::MAX));
		assert_eq!(value, ContractParameter::integer(BigInt::from(u64::MAX)));
	}

	#[test]
	fn from_json_value_maps_plain_json() {
		let param = ContractParameter::from_json_value(serde_json::json!([1, "two", true]));
		assert_eq!(param.get_type(), ContractParameterType::Array);
		let items = param.to_array().expect("Array parameter");
		assert_eq!(items[0].to_integer().expect("integer"), 1);
		assert_eq!(items[1].to_string().expect("string"), "two");
		assert!(items[2].to_bool().expect("bool"));
	}

	#[test]
	fn typed_null_parameter_preserves_parameter_type() {
		let param =
			ContractParameter::new(ContractParameterValue::Null(ContractParameterType::Hash160));
		assert_eq!(param.get_type(), ContractParameterType::Hash160);
	}
}
