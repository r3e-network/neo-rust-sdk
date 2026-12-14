use primitive_types::{H160, H256, U256};
use serde::{
	Deserialize, Deserializer, Serialize, Serializer,
	ser::{SerializeMap, SerializeSeq},
};
use std::collections::{HashMap, HashSet};

use crate::{
	Address,
	neo_types::{
		encode_string_h160, encode_string_h256, encode_string_u256, parse_address,
		parse_string_h256, parse_string_u256,
	},
};

fn serialize_map_entries<S, K, V, FK, FV, SV>(
	item: &HashMap<K, V>,
	serializer: S,
	encode_key: FK,
	encode_val: FV,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
	FK: Fn(&K) -> String,
	FV: Fn(&V) -> SV,
	SV: Serialize,
{
	let mut map = serializer.serialize_map(Some(item.len()))?;
	for (k, v) in item {
		map.serialize_entry(&encode_key(k), &encode_val(v))?;
	}
	map.end()
}

pub fn serialize_hash_map_h160_account<S, Account>(
	item: &HashMap<H160, Account>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
	Account: Serialize,
{
	let mut map = serializer.serialize_map(Some(item.len()))?;
	for (k, v) in item {
		map.serialize_entry(&encode_string_h160(k), v)?;
	}
	map.end()
}

pub fn deserialize_hash_map_h160_account<'de, D, Account>(
	deserializer: D,
) -> Result<HashMap<H160, Account>, D::Error>
where
	D: Deserializer<'de>,
	Account: Deserialize<'de>,
{
	let map = <HashMap<String, Account>>::deserialize(deserializer)?;
	let mut hashmap = HashMap::with_capacity(map.len());
	for (k, v) in map {
		let k_h160 = parse_address(&k).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse address from string '{}': {}", k, e))
		})?;
		hashmap.insert(k_h160, v);
	}
	Ok(hashmap)
}

pub fn serialize_hashset_u256<S>(item: &HashSet<U256>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let mut seq = serializer.serialize_seq(Some(item.len()))?;
	for i in item {
		seq.serialize_element(&encode_string_u256(i))?;
	}
	seq.end()
}

pub fn deserialize_hashset_u256<'de, D>(deserializer: D) -> Result<HashSet<U256>, D::Error>
where
	D: Deserializer<'de>,
{
	let string_seq = <HashSet<String>>::deserialize(deserializer)?;
	let mut hashset = HashSet::with_capacity(string_seq.len());
	for v_str in string_seq {
		let v = parse_string_u256(&v_str).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse U256 from string '{}': {}", v_str, e))
		})?;
		hashset.insert(v);
	}
	Ok(hashset)
}

pub fn serialize_vec_u256<S>(item: &Vec<U256>, serializer: S) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	let mut seq = serializer.serialize_seq(Some(item.len()))?;
	for i in item {
		seq.serialize_element(&encode_string_u256(i))?;
	}
	seq.end()
}

pub fn deserialize_vec_u256<'de, D>(deserializer: D) -> Result<Vec<U256>, D::Error>
where
	D: Deserializer<'de>,
{
	let string_seq = <Vec<String>>::deserialize(deserializer)?;
	let mut vec = Vec::with_capacity(string_seq.len());
	for v_str in string_seq {
		let v = parse_string_u256(&v_str).map_err(|e| {
			serde::de::Error::custom(format!("Failed to parse U256 from string '{}': {}", v_str, e))
		})?;
		vec.push(v);
	}
	Ok(vec)
}

fn parse_u256_str<E: serde::de::Error>(s: &str) -> Result<U256, E> {
	parse_string_u256(s)
		.map_err(|e| E::custom(format!("Failed to parse U256 from string '{s}': {e}")))
}

fn parse_h256_str<E: serde::de::Error>(s: &str) -> Result<H256, E> {
	parse_string_h256(s)
		.map_err(|e| E::custom(format!("Failed to parse H256 from string '{s}': {e}")))
}

fn deserialize_u256_keyed_seq_map<'de, D, InCol, OutCol, OutItem, F>(
	deserializer: D,
	parse_item: F,
) -> Result<HashMap<U256, OutCol>, D::Error>
where
	D: Deserializer<'de>,
	InCol: IntoIterator<Item = String>,
	HashMap<String, InCol>: Deserialize<'de>,
	OutCol: FromIterator<OutItem>,
	F: Fn(&str) -> Result<OutItem, D::Error>,
{
	let map = <HashMap<String, InCol>>::deserialize(deserializer)?;
	let mut out = HashMap::with_capacity(map.len());
	for (k, v) in map {
		let key = parse_u256_str(&k)?;
		let values = v.into_iter().map(|s| parse_item(&s)).collect::<Result<OutCol, _>>()?;
		out.insert(key, values);
	}
	Ok(out)
}

pub fn serialize_hashmap_u256_hashset_u256<S>(
	item: &HashMap<U256, HashSet<U256>>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serialize_map_entries(item, serializer, encode_string_u256, |v| {
		v.iter().map(encode_string_u256).collect::<HashSet<_>>()
	})
}

pub fn deserialize_hashmap_u256_hashset_u256<'de, D>(
	deserializer: D,
) -> Result<HashMap<U256, HashSet<U256>>, D::Error>
where
	D: Deserializer<'de>,
{
	deserialize_u256_keyed_seq_map::<_, HashSet<String>, HashSet<U256>, U256, _>(
		deserializer,
		parse_u256_str,
	)
}

pub fn serialize_hashmap_address_u256<S>(
	item: &HashMap<Address, U256>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serialize_map_entries(item, serializer, |k| k.clone(), encode_string_u256)
}

pub fn deserialize_hashmap_address_u256<'de, D>(
	deserializer: D,
) -> Result<HashMap<Address, U256>, D::Error>
where
	D: Deserializer<'de>,
{
	let map = <HashMap<String, String>>::deserialize(deserializer)?;
	let mut hashmap = HashMap::with_capacity(map.len());
	for (k, v) in map {
		hashmap.insert(k, parse_u256_str(&v)?);
	}
	Ok(hashmap)
}

pub fn serialize_hashmap_u256_hashset_h256<S>(
	item: &HashMap<U256, HashSet<H256>>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serialize_map_entries(item, serializer, encode_string_u256, |v| {
		v.iter().map(encode_string_h256).collect::<HashSet<_>>()
	})
}

pub fn deserialize_hashmap_u256_hashset_h256<'de, D>(
	deserializer: D,
) -> Result<HashMap<U256, HashSet<H256>>, D::Error>
where
	D: Deserializer<'de>,
{
	deserialize_u256_keyed_seq_map::<_, HashSet<String>, HashSet<H256>, H256, _>(
		deserializer,
		parse_h256_str,
	)
}

pub fn serialize_hashmap_u256_vec_u256<S>(
	item: &HashMap<U256, Vec<U256>>,
	serializer: S,
) -> Result<S::Ok, S::Error>
where
	S: Serializer,
{
	serialize_map_entries(item, serializer, encode_string_u256, |v| {
		v.iter().map(encode_string_u256).collect::<Vec<_>>()
	})
}

pub fn deserialize_hashmap_u256_vec_u256<'de, D>(
	deserializer: D,
) -> Result<HashMap<U256, Vec<U256>>, D::Error>
where
	D: Deserializer<'de>,
{
	deserialize_u256_keyed_seq_map::<_, Vec<String>, Vec<U256>, U256, _>(
		deserializer,
		parse_u256_str,
	)
}
