use primitive_types::H256;
use serde::{Deserialize, Deserializer, Serializer, ser::SerializeSeq};

use crate::{
	crypto::{Secp256r1PrivateKey, Secp256r1PublicKey, Secp256r1PublicKeyExt},
	neo_types::{encode_string_h256, parse_string_h256},
};

/// Deserializes a Secp256r1PrivateKey from a hex string.
///
/// The hex string should represent 32 bytes of the private key.
///
/// # Errors
///
/// Returns an error if the string is not a valid 64-character hex string
/// or if the bytes cannot be used to create a valid private key.
pub fn deserialize_private_key<'de, D>(deserializer: D) -> Result<Secp256r1PrivateKey, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	let h256 = parse_string_h256(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse H256 from string '{}': {}", s, e))
	})?;

	Secp256r1PrivateKey::from_bytes(h256.as_bytes()).map_err(|e| {
		serde::de::Error::custom(format!("Failed to create private key from bytes: {}", e))
	})
}

/// Serializes a Secp256r1PrivateKey to a hex string with `0x` prefix.
///
/// ```rust,no_run
/// use neo3::neo_types::serde_with_utils::serialize_private_key;
/// use neo3::neo_crypto::Secp256r1PrivateKey;
/// use serde::Serialize;
///
/// #[derive(Serialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_private_key")]
///     private_key: Secp256r1PrivateKey,
/// }
/// ```
pub fn serialize_private_key<S>(
	item: &Secp256r1PrivateKey,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let item_str = encode_string_h256(&H256::from_slice(item.to_raw_bytes().as_ref()));
	serializer.serialize_str(&item_str)
}

fn parse_public_key_str<E: serde::de::Error>(s: &str) -> Result<Secp256r1PublicKey, E> {
	let hex_str = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
	Secp256r1PublicKeyExt::from_encoded(hex_str)
		.ok_or_else(|| E::custom(format!("Failed to parse public key from hex string '{}'", s)))
}

/// Deserializes a Secp256r1PublicKey from a hex string.
///
/// The hex string should represent the compressed or uncompressed public key bytes.
///
/// # Errors
///
/// Returns an error if the string is not valid hex or if the bytes cannot
/// be used to create a valid public key.
///
/// ```rust,no_run
/// use neo3::neo_types::serde_with_utils::deserialize_public_key;
/// use neo3::neo_crypto::Secp256r1PublicKey;
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Example {
///     #[serde(deserialize_with = "deserialize_public_key")]
///     public_key: Secp256r1PublicKey,
/// }
/// ```
pub fn deserialize_public_key<'de, D>(deserializer: D) -> Result<Secp256r1PublicKey, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_public_key_str(&s)
}

/// Serializes a Secp256r1PublicKey to a compressed hex string.
///
/// ```rust,no_run
/// use neo3::neo_types::serde_with_utils::serialize_public_key;
/// use neo3::neo_crypto::Secp256r1PublicKey;
/// use serde::Serialize;
///
/// #[derive(Serialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_public_key")]
///     public_key: Secp256r1PublicKey,
/// }
/// ```
pub fn serialize_public_key<S>(item: &Secp256r1PublicKey, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&item.get_encoded_compressed_hex())
}

pub fn deserialize_vec_public_key<'de, D>(
	deserializer: D,
) -> Result<Vec<Secp256r1PublicKey>, D::Error>
where
	D: Deserializer<'de>,
{
	let string_seq = <Vec<String>>::deserialize(deserializer)?;
	let mut vec = Vec::with_capacity(string_seq.len());
	for v_str in string_seq {
		vec.push(parse_public_key_str(&v_str)?);
	}
	Ok(vec)
}

pub fn deserialize_vec_public_key_option<'de, D>(
	deserializer: D,
) -> Result<Option<Vec<Secp256r1PublicKey>>, D::Error>
where
	D: Deserializer<'de>,
{
	let Some(string_seq) = <Option<Vec<String>>>::deserialize(deserializer)? else {
		return Ok(None);
	};
	let mut vec = Vec::with_capacity(string_seq.len());
	for v_str in string_seq {
		vec.push(parse_public_key_str(&v_str)?);
	}
	Ok(Some(vec))
}

pub fn serialize_vec_public_key<S>(
	item: &Vec<Secp256r1PublicKey>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let mut seq = serializer.serialize_seq(Some(item.len()))?;
	for i in item {
		seq.serialize_element(&i.get_encoded_compressed_hex())?;
	}
	seq.end()
}

pub fn serialize_vec_public_key_option<S>(
	item: &Option<Vec<Secp256r1PublicKey>>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(keys) => serialize_vec_public_key(keys, serializer),
		None => serializer.serialize_none(),
	}
}

pub fn serialize_public_key_option<S>(
	item: &Option<Secp256r1PublicKey>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(key) => serializer.serialize_str(&key.get_encoded_compressed_hex()),
		None => serializer.serialize_none(),
	}
}

pub fn deserialize_public_key_option<'de, D>(
	deserializer: D,
) -> Result<Option<Secp256r1PublicKey>, D::Error>
where
	D: Deserializer<'de>,
{
	let s: Option<String> = Deserialize::deserialize(deserializer)?;
	s.as_deref().map(parse_public_key_str).transpose()
}
