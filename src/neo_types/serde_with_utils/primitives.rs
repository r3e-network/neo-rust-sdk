use primitive_types::U256;
use reqwest::Url;
use serde::{
	Deserialize, Deserializer, Serializer,
	de::{self, SeqAccess, Visitor},
	ser::SerializeSeq,
};
use std::fmt;

use crate::{
	builder::WitnessScope,
	neo_types::{encode_string_u256, parse_string_u64, parse_string_u256},
};

/// Serializes a witness scope as the SDK RPC name string
/// (`"CalledByEntry"`, or comma-joined flags for combined scopes).
pub fn serialize_scope<S>(scope: &WitnessScope, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let exact = match *scope {
		WitnessScope::NONE => Some("None"),
		WitnessScope::CALLED_BY_ENTRY => Some("CalledByEntry"),
		WitnessScope::CUSTOM_CONTRACTS => Some("CustomContracts"),
		WitnessScope::CUSTOM_GROUPS => Some("CustomGroups"),
		WitnessScope::WITNESS_RULES => Some("WitnessRules"),
		WitnessScope::GLOBAL => Some("Global"),
		_ => None,
	};
	if let Some(name) = exact {
		return serializer.serialize_str(name);
	}
	let table = [
		(WitnessScope::CALLED_BY_ENTRY, "CalledByEntry"),
		(WitnessScope::CUSTOM_CONTRACTS, "CustomContracts"),
		(WitnessScope::CUSTOM_GROUPS, "CustomGroups"),
		(WitnessScope::WITNESS_RULES, "WitnessRules"),
		(WitnessScope::GLOBAL, "Global"),
	];
	let names = table
		.iter()
		.filter(|(flag, _)| scope.has_flag(*flag))
		.map(|(_, name)| *name)
		.collect::<Vec<&'static str>>()
		.join(",");
	serializer.serialize_str(&names)
}

/// Deserializes a witness scope from the SDK RPC name string; accepts the
/// canonical `|`/`,`-separated flag names for combined scopes.
pub fn deserialize_scope<'de, D>(deserializer: D) -> Result<WitnessScope, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	s.trim().parse::<WitnessScope>().map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse scope '{}': {}", s.trim(), e))
	})
}

pub fn serialize_boolean_expression<S>(value: &bool, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(if *value { "true" } else { "false" })
}

pub fn deserialize_boolean_expression<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
	D: Deserializer<'de>,
{
	let s = String::deserialize(deserializer)?;
	Ok(s == "true")
}

/// Serializes a byte vector to a hex-encoded string with `0x` prefix.
///
/// # Example
///
/// The byte vector `vec![0xAB, 0xCD]` will be serialized as `"0xabcd"`.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_bytes, deserialize_bytes};
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_bytes", deserialize_with = "deserialize_bytes")]
///     data: Vec<u8>,
/// }
/// ```
pub fn serialize_bytes<S>(item: &Vec<u8>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let item_str = format!("0x{}", hex::encode(item));
	serializer.serialize_str(&item_str)
}

/// Deserializes a byte vector from a hex-encoded string.
///
/// Accepts strings with or without the `0x` prefix.
///
/// # Errors
///
/// Returns an error if the string contains invalid hex characters.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_bytes, deserialize_bytes};
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_bytes", deserialize_with = "deserialize_bytes")]
///     data: Vec<u8>,
/// }
/// ```
pub fn deserialize_bytes<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	hex::decode(s.trim_start_matches("0x"))
		.map_err(|e| serde::de::Error::custom(format!("Failed to decode hex string: {}", e)))
}

pub fn serialize_url_option<S>(item: &Option<Url>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(url) => serializer.serialize_str(url.as_str()),
		None => serializer.serialize_none(),
	}
}

pub fn deserialize_url_option<'de, D>(deserializer: D) -> Result<Option<Url>, D::Error>
where
	D: Deserializer<'de>,
{
	let s: Option<String> = Deserialize::deserialize(deserializer)?;
	match s {
		Some(s) => Url::parse(&s)
			.map(Some)
			.map_err(|e| serde::de::Error::custom(format!("Failed to parse URL '{}': {}", s, e))),
		None => Ok(None),
	}
}

/// Serializes a U256 value to its decimal string representation.
///
/// # Example
///
/// A U256 value will be serialized as a decimal string like `"123456789"`.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_u256, deserialize_u256};
/// use primitive_types::U256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_u256", deserialize_with = "deserialize_u256")]
///     amount: U256,
/// }
/// ```
pub fn serialize_u256<S>(item: &U256, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&encode_string_u256(item))
}

/// Deserializes a U256 value from a string.
///
/// Accepts both decimal and hex-encoded (with `0x` prefix) strings.
///
/// # Errors
///
/// Returns an error if the string cannot be parsed as a 256-bit unsigned integer.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_u256, deserialize_u256};
/// use primitive_types::U256;
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_u256", deserialize_with = "deserialize_u256")]
///     amount: U256,
/// }
/// ```
pub fn deserialize_u256<'de, D>(deserializer: D) -> Result<U256, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_string_u256(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse U256 from string '{}': {}", s, e))
	})
}

/// Serializes a u64 value to its decimal string representation.
///
/// # Example
///
/// The value `1000000` will be serialized as `"1000000"`.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_u64, deserialize_u64};
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_u64", deserialize_with = "deserialize_u64")]
///     timestamp: u64,
/// }
/// ```
pub fn serialize_u64<S>(item: &u64, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serializer.serialize_str(&item.to_string())
}

/// Deserializes a u64 value from a string.
///
/// Accepts both decimal and hex-encoded (with `0x` prefix) strings.
///
/// # Errors
///
/// Returns an error if the string cannot be parsed as a 64-bit unsigned integer.
///
/// ```rust
/// use neo3::neo_types::serde_with_utils::{serialize_u64, deserialize_u64};
/// use serde::{Serialize, Deserialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Example {
///     #[serde(serialize_with = "serialize_u64", deserialize_with = "deserialize_u64")]
///     timestamp: u64,
/// }
/// ```
pub fn deserialize_u64<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
	D: Deserializer<'de>,
{
	let s: String = Deserialize::deserialize(deserializer)?;
	parse_string_u64(&s).map_err(|e| {
		serde::de::Error::custom(format!("Failed to parse u64 from string '{}': {}", s, e))
	})
}

pub fn serialize_u64_option<S>(item: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	match item {
		Some(value) => serialize_u64(value, serializer),
		None => serializer.serialize_none(),
	}
}

pub fn deserialize_u64_option<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
	D: Deserializer<'de>,
{
	let opt: Option<String> = Option::deserialize(deserializer)?;
	match opt {
		Some(s) => parse_string_u64(&s).map(Some).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse u64 from '{}': {}", s, e))
		}),
		None => Ok(None),
	}
}

const WILDCARD_CHAR: &str = "*";

pub fn serialize_wildcard<S>(methods: &Vec<String>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	if !methods.is_empty() && methods[0] == WILDCARD_CHAR {
		serializer.serialize_str(WILDCARD_CHAR)
	} else {
		let mut seq = serializer.serialize_seq(Some(methods.len()))?;
		for method in methods {
			seq.serialize_element(method)?;
		}
		seq.end()
	}
}

pub fn deserialize_wildcard<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
	D: Deserializer<'de>,
{
	struct StringOrVec;

	impl<'de> Visitor<'de> for StringOrVec {
		type Value = Vec<String>;

		fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
			formatter.write_str("a string or a sequence of strings")
		}

		fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
		where
			E: de::Error,
		{
			Ok(vec![value.to_owned()])
		}

		fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
		where
			A: SeqAccess<'de>,
		{
			let mut vec = Vec::new();
			while let Some(value) = seq.next_element()? {
				vec.push(value);
			}
			Ok(vec)
		}
	}

	deserializer.deserialize_any(StringOrVec)
}
