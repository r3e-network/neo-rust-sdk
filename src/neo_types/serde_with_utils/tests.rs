use super::*;
use crate::crypto::Secp256r1PublicKey;
use crate::neo_types::parse_string_h256;
use primitive_types::{H256, U256};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
struct TestStruct {
	#[serde(serialize_with = "serialize_hashset_u256")]
	#[serde(deserialize_with = "deserialize_hashset_u256")]
	value: HashSet<U256>,
}

#[derive(Clone, Default, Debug, Serialize)]
struct TestStruct2 {
	#[serde(serialize_with = "serialize_hashmap_u256_hashset_u256")]
	value2: HashMap<U256, HashSet<U256>>,
}

#[test]
fn test_serialize_hashset_u256() {
	let mut v: HashSet<U256> = HashSet::new();
	v.insert(10.into());
	v.insert(0x10000.into());
	let _copy = v.clone();
	let test_struct = TestStruct { value: v };
	let json_string = serde_json::to_string_pretty(&test_struct).unwrap();
	println!("{json_string}");
	let v_copy: TestStruct = serde_json::from_str(&json_string).unwrap();
	assert_eq!(test_struct.value, v_copy.value);
}

#[test]
fn test_serialize_hashmap_u256_hashset_u256() {
	let mut v: HashMap<U256, HashSet<U256>> = HashMap::new();
	let mut v2: HashSet<U256> = HashSet::new();
	v2.insert(10.into());
	v2.insert(0x10000.into());
	v.insert(20.into(), v2);
	let test_struct = TestStruct2 { value2: v };
	let json_string = serde_json::to_string_pretty(&test_struct).unwrap();
	println!("{json_string}");
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct OptionalHeights {
	#[serde(serialize_with = "serialize_u64", deserialize_with = "deserialize_u64")]
	current: u64,
	#[serde(
		serialize_with = "serialize_u64_option",
		deserialize_with = "deserialize_u64_option",
		default,
		skip_serializing_if = "Option::is_none"
	)]
	highest: Option<u64>,
}

#[test]
fn test_u64_hex_and_option_roundtrip() {
	let payload = OptionalHeights { current: 0x10, highest: Some(0x20) };
	let json = serde_json::to_string(&payload).unwrap();
	assert!(json.contains("16")); // decimal output

	let parsed: OptionalHeights = serde_json::from_str(&json).unwrap();
	assert_eq!(parsed, payload);

	// hex inputs should also deserialize
	let hex_json = r#"{"current":"0x10","highest":"0x20"}"#;
	let parsed_hex: OptionalHeights = serde_json::from_str(hex_json).unwrap();
	assert_eq!(parsed_hex.current, 16);
	assert_eq!(parsed_hex.highest, Some(32));
}

#[test]
fn test_serialize_bytes() {
	#[derive(Clone, Default, Debug, Serialize, Deserialize)]
	struct TestStruct {
		#[serde(serialize_with = "serialize_bytes")]
		#[serde(deserialize_with = "deserialize_bytes")]
		value: Vec<u8>,
	}

	let v = TestStruct { value: vec![23, 253, 255, 255, 0, 123] };
	let json_string = serde_json::to_string_pretty(&v).unwrap();
	println!("{json_string}");
	let v_copy: TestStruct = serde_json::from_str(&json_string).unwrap();
	assert_eq!(v.value, v_copy.value);
}

#[test]
fn test_serialize_vec_h256() {
	#[derive(Clone, Default, Debug, Serialize, Deserialize)]
	struct TestStruct {
		#[serde(serialize_with = "serialize_vec_h256")]
		#[serde(deserialize_with = "deserialize_vec_h256")]
		value: Vec<H256>,
	}

	let v = TestStruct {
		value: vec![
			parse_string_h256("0x95ff99bcdac06fad4a141f06c5f9f1c65e71b188ff5978116a110c4170fd7355")
				.expect("Failed to parse H256 string"),
		],
	};
	let json_string = serde_json::to_string_pretty(&v).unwrap();
	println!("{json_string}");
	let v_copy: TestStruct = serde_json::from_str(&json_string).unwrap();
	assert_eq!(v.value, v_copy.value);
}

#[test]
fn test_serialize_and_deserialize_public_key_round_trip() {
	use crate::neo_crypto::{KeyPair, KeyPairExt};

	#[derive(Debug, Serialize, Deserialize)]
	struct PubKeyStruct {
		#[serde(
			serialize_with = "serialize_public_key",
			deserialize_with = "deserialize_public_key"
		)]
		single: Secp256r1PublicKey,
		#[serde(
			serialize_with = "serialize_public_key_option",
			deserialize_with = "deserialize_public_key_option"
		)]
		opt_some: Option<Secp256r1PublicKey>,
		#[serde(
			serialize_with = "serialize_public_key_option",
			deserialize_with = "deserialize_public_key_option",
			default
		)]
		opt_none: Option<Secp256r1PublicKey>,
		#[serde(
			serialize_with = "serialize_vec_public_key",
			deserialize_with = "deserialize_vec_public_key"
		)]
		list: Vec<Secp256r1PublicKey>,
		#[serde(
			serialize_with = "serialize_vec_public_key_option",
			deserialize_with = "deserialize_vec_public_key_option",
			default
		)]
		opt_list_none: Option<Vec<Secp256r1PublicKey>>,
	}

	let kp = KeyPair::generate().unwrap();
	let pk = kp.public_key_ref();
	let sample = PubKeyStruct {
		single: pk.clone(),
		opt_some: Some(pk.clone()),
		opt_none: None,
		list: vec![pk],
		opt_list_none: None,
	};
	let json = serde_json::to_string(&sample).unwrap();
	let round_trip: PubKeyStruct = serde_json::from_str(&json).unwrap();
	assert_eq!(round_trip.single, sample.single);
	assert_eq!(round_trip.opt_some, sample.opt_some);
	assert_eq!(round_trip.opt_none, None);
	assert_eq!(round_trip.list, sample.list);
	assert_eq!(round_trip.opt_list_none, None);
}
