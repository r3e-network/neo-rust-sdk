use primitive_types::{H160, H256};
use serde::{Deserialize, Deserializer, Serializer, ser::SerializeSeq};

use crate::{
	AddressOrScriptHash, ScriptHash, ScriptHashExtension,
	neo_types::{
		encode_string_h160, encode_string_h256, parse_address, parse_string_h160, parse_string_h256,
	},
};

/// Serializes an H160 hash to a hex string with `0x` prefix.
///
/// # Example
///
/// An H160 value will be serialized as `"0x1234..."`.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_h160, deserialize_h160};
/// use primitive_types::H160;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_h160", deserialize_with = "deserialize_h160")]
///     address: H160,
/// }
/// ```
pub fn serialize_h160<S>(item: &H160, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&encode_string_h160(item))
}

/// Deserializes an H160 hash from a hex string.
///
/// Accepts strings with or without the `0x` prefix.
///
/// # Errors
///
/// Returns an error if the string is not a valid 40-character hex string
/// representing 20 bytes.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{deserialize_h160};
/// use primitive_types::H160;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(deserialize_with = "deserialize_h160")]
///     address: H160,
/// }
/// ```
pub fn deserialize_h160<'de, D>(deserializer: D) -> Result<H160, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_string_h160(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse H160 from string '{}': {}", s, e))
	})
}

/// Deserializes a ScriptHash from the `0x`-prefixed display text the node
/// prints for a `UInt160`.
///
/// # Errors
///
/// Returns an error if the string is not hex or longer than 20 bytes.
pub fn deserialize_script_hash<'de, D>(deserializer: D) -> Result<ScriptHash, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_address(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse script hash from string '{}': {}", s, e))
	})
}

/// Serializes a ScriptHash to the `0x`-prefixed display text the node prints
/// for a `UInt160`, the exact inverse of [`deserialize_script_hash`].
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_script_hash, deserialize_script_hash};
/// use neo3::neo_types::ScriptHash;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_script_hash", deserialize_with = "deserialize_script_hash")]
///     script_hash: ScriptHash,
/// }
/// ```
pub fn serialize_script_hash<S>(item: &ScriptHash, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	// The stored order is the display order; the node reads the text back into
	// the same UInt160.
	serializer.serialize_str(&item.to_hex_big_endian())
}

pub fn deserialize_address_or_script_hash<'de, D>(
	deserializer: D,
) -> Result<AddressOrScriptHash, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	let addr = parse_address(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse address from string '{}': {}", s, e))
	})?;
	Ok(AddressOrScriptHash::ScriptHash(addr))
}

pub fn serialize_address_or_script_hash<S>(
	item: &AddressOrScriptHash,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&encode_string_h160(&item.script_hash()))
}

pub fn deserialize_vec_script_hash<'de, D>(deserializer: D) -> Result<Vec<ScriptHash>, D::Error>
where
	D: Deserializer<'de>,
{
	<Vec<ScriptHash>>::deserialize(deserializer)
}

pub fn serialize_vec_script_hash<S>(
	item: &Vec<ScriptHash>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let mut seq = serializer.serialize_seq(Some(item.len()))?;
	for i in item {
		seq.serialize_element(&i.to_hex())?;
	}
	seq.end()
}

pub fn deserialize_vec_script_hash_option<'de, D>(
	deserializer: D,
) -> Result<Option<Vec<ScriptHash>>, D::Error>
where
	D: Deserializer<'de>,
{
	<Option<Vec<ScriptHash>>>::deserialize(deserializer)
}

pub fn serialize_vec_script_hash_option<S>(
	item: &Option<Vec<ScriptHash>>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(addr) => {
			let mut seq = serializer.serialize_seq(Some(addr.len()))?;
			for i in addr {
				seq.serialize_element(i.to_hex().trim_start_matches("0x"))?;
			}
			seq.end()
		},
		None => serializer.serialize_none(),
	}
}

pub fn serialize_script_hash_option<S>(
	item: &Option<ScriptHash>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(addr) => serializer.serialize_str(&encode_string_h160(addr)),
		None => serializer.serialize_none(),
	}
}

pub fn deserialize_script_hash_option<'de, D>(
	deserializer: D,
) -> Result<Option<ScriptHash>, D::Error>
where
	D: Deserializer<'de>,
{
	let s: Option<String> = Deserialize::deserialize(deserializer)?;
	match s {
		Some(s) => parse_address(&s).map(Some).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse address from string '{}': {}", s, e))
		}),
		None => Ok(None),
	}
}

/// Serializes an H256 hash to a hex string with `0x` prefix.
///
/// # Example
///
/// An H256 value will be serialized as `"0x95ff99bcdac06fad4a141f06c5f9f1c65e71b188ff5978116a110c4170fd7355"`.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_h256, deserialize_h256};
/// use primitive_types::H256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_h256", deserialize_with = "deserialize_h256")]
///     tx_hash: H256,
/// }
/// ```
pub fn serialize_h256<S>(item: &H256, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&encode_string_h256(item))
}

/// Deserializes an H256 hash from a hex string.
///
/// Accepts strings with or without the `0x` prefix.
///
/// # Errors
///
/// Returns an error if the string is not a valid 64-character hex string
/// representing 32 bytes.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_h256, deserialize_h256};
/// use primitive_types::H256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_h256", deserialize_with = "deserialize_h256")]
///     tx_hash: H256,
/// }
/// ```
pub fn deserialize_h256<'de, D>(deserializer: D) -> Result<H256, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_string_h256(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse H256 from string '{}': {}", s, e))
	})
}

/// Serializes a vector of H256 hashes.
///
/// Each hash is serialized as a hex string with `0x` prefix.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_vec_h256, deserialize_vec_h256};
/// use primitive_types::H256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_vec_h256", deserialize_with = "deserialize_vec_h256")]
///     tx_hashes: Vec<H256>,
/// }
/// ```
pub fn serialize_vec_h256<S>(item: &Vec<H256>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let mut seq = serializer.serialize_seq(Some(item.len()))?;
	for i in item {
		seq.serialize_element(&encode_string_h256(i))?;
	}
	seq.end()
}

/// Deserializes a vector of H256 hashes.
///
/// Each hash should be a hex string (with or without `0x` prefix).
///
/// # Errors
///
/// Returns an error if any element cannot be parsed as an H256 hash.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_vec_h256, deserialize_vec_h256};
/// use primitive_types::H256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_vec_h256", deserialize_with = "deserialize_vec_h256")]
///     tx_hashes: Vec<H256>,
/// }
/// ```
pub fn deserialize_vec_h256<'de, D>(deserializer: D) -> Result<Vec<H256>, D::Error>
where
	D: Deserializer<'de>,
{
	let string_seq = <Vec<String>>::deserialize(deserializer)?;
	let mut vec: Vec<H256> = Vec::with_capacity(string_seq.len());
	for v_str in string_seq {
		let v = parse_string_h256(&v_str).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse H256 from string '{}': {}", v_str, e))
		})?;
		vec.push(v);
	}
	Ok(vec)
}

pub fn serialize_h256_option<S>(item: &Option<H256>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(h256) => serializer.serialize_str(&encode_string_h256(h256)),
		None => serializer.serialize_none(),
	}
}

pub fn deserialize_h256_option<'de, D>(deserializer: D) -> Result<Option<H256>, D::Error>
where
	D: Deserializer<'de>,
{
	let s: Option<String> = Deserialize::deserialize(deserializer)?;
	match s {
		Some(s) => parse_string_h256(&s).map(Some).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse H256 from string '{}': {}", s, e))
		}),
		None => Ok(None),
	}
}
