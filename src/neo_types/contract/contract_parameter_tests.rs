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

	let param = ContractParameter::map(vec![(ContractParameter::integer(16.into()), inner_map)]);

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
