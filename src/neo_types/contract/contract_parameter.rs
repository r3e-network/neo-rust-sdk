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
#[cfg(test)]
#[path = "contract_parameter_tests.rs"]
mod tests;
