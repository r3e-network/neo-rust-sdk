use super::*;
use crate::crypto::Secp256r1PublicKeyExt;
use crate::neo_crypto::utils::ToHexString;
use crate::neo_types::{ContractParameter, ContractParameterExt, ScriptHashExtension};
use num_bigint::BigInt;

#[test]
fn test_push_empty_array() {
	let mut builder = ScriptBuilder::new();
	builder.push_array(&[]).unwrap();
	assert_builder(&builder, &[OpCode::NEWARRAY0 as u8]);
}

#[test]
fn test_push_byte_array() {
	let mut builder = ScriptBuilder::new();
	let data = vec![0x01, 0x02, 0x03];
	builder.push_data(data.clone());

	let mut expected = vec![OpCode::PUSHDATA1 as u8, data.len() as u8];
	expected.extend(data);
	assert_builder(&builder, &expected);
}

#[test]
fn test_push_string() {
	let mut builder = ScriptBuilder::new();
	let string_data = "Hello, Neo!";
	builder.push_data(string_data.as_bytes().to_vec());

	let mut expected = vec![OpCode::PUSHDATA1 as u8, string_data.len() as u8];
	expected.extend(string_data.as_bytes());
	assert_builder(&builder, &expected);
}

#[test]
fn test_push_integer() {
	let mut builder = ScriptBuilder::new();

	// Test small integers (-1 to 16)
	builder.push_integer(BigInt::from(0));
	assert_builder(&builder, &[OpCode::PUSH0 as u8]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(16));
	assert_builder(&builder, &[OpCode::PUSH16 as u8]);

	// Test larger positive integers near sign boundaries
	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(127));
	assert_builder(&builder, &[OpCode::PUSHINT8 as u8, 0x7f]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(128));
	assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0x80, 0x00]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(255));
	assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0xff, 0x00]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(256));
	assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0x00, 0x01]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(32767));
	assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0xff, 0x7f]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(32768));
	assert_builder(&builder, &[OpCode::PUSHINT32 as u8, 0x00, 0x80, 0x00, 0x00]);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(65535));
	assert_builder(&builder, &[OpCode::PUSHINT32 as u8, 0xff, 0xff, 0x00, 0x00]);

	// Test negative integers - PUSHINT64 (minimal width) with 0xFF padding
	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(-1000000000000000i64));
	let neg_bytes = BigInt::from(-1000000000000000i64).to_signed_bytes_le();
	let mut expected_neg = vec![OpCode::PUSHINT64 as u8];
	expected_neg.extend_from_slice(&neg_bytes);
	expected_neg.resize(9, 0xFF);
	assert_builder(&builder, &expected_neg);

	let mut builder = ScriptBuilder::new();
	builder.push_integer(BigInt::from(1000000000000000i64));
	let pos_bytes = BigInt::from(1000000000000000i64).to_signed_bytes_le();
	let mut expected_pos = vec![OpCode::PUSHINT64 as u8];
	expected_pos.extend_from_slice(&pos_bytes);
	expected_pos.resize(9, 0x00);
	assert_builder(&builder, &expected_pos);
}

#[test]
fn test_try_push_integer_rejects_values_larger_than_32_bytes() {
	let mut builder = ScriptBuilder::new();
	let too_large = BigInt::from(1u8) << 256;

	let result = builder.try_push_integer(too_large);
	assert!(result.is_err());
}

#[test]
#[should_panic(expected = "integer exceeds Neo VM 32-byte limit")]
fn test_push_integer_panics_on_values_larger_than_32_bytes() {
	let mut builder = ScriptBuilder::new();
	let too_large = BigInt::from(1u8) << 256;

	builder.push_integer(too_large);
}

#[test]
fn test_try_push_integer_matches_legacy_encoding_for_supported_values() {
	let value = BigInt::from(255);

	let mut legacy = ScriptBuilder::new();
	legacy.push_integer(value.clone());

	let mut fallible = ScriptBuilder::new();
	fallible
		.try_push_integer(value)
		.expect("supported integer should encode successfully");

	assert_eq!(legacy.to_bytes().to_vec(), fallible.to_bytes().to_vec());
}

#[test]
fn test_verification_script() {
	let public_key = Secp256r1PublicKeyExt::from_bytes(
		&hex::decode("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50").unwrap(),
	)
	.unwrap();

	let script = ScriptBuilder::build_verification_script(&public_key);

	// The script should be: PushData1 (0x0c) + length (33/0x21) + public key (33 bytes) + Syscall (0x41) + SystemCryptoCheckSig hash
	let mut expected = vec![0x0c, 0x21]; // PushData1 + length 33
	expected.extend_from_slice(
		&hex::decode("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50").unwrap(),
	);
	expected.push(0x41); // Syscall opcode
	expected.extend_from_slice(&hex::decode(&InteropService::SystemCryptoCheckSig.hash()).unwrap());

	assert_eq!(script.to_vec(), expected);
}

#[test]
fn test_contract_call_pushes_the_hash_in_node_wire_order() {
	// `System.Contract.Call` pops the contract hash as `UInt160` bytes, the
	// node's little-endian form, however the hash reached the SDK (display
	// text, address, derived script or stack item).
	let hash = H160::from_hex("0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5").unwrap();
	let mut builder = ScriptBuilder::new();
	builder.contract_call(&hash, "symbol", &[], None).unwrap();
	let script = builder.to_bytes();

	let mut expected = vec![OpCode::NEWARRAY0 as u8];
	// `CallFlags::ALL` is 15, which the canonical builder emits as `PUSH15`.
	expected.push(OpCode::PUSH15 as u8);
	expected.extend_from_slice(&[OpCode::PUSHDATA1 as u8, 6]);
	expected.extend_from_slice(b"symbol");
	expected.extend_from_slice(&[OpCode::PUSHDATA1 as u8, 20]);
	expected.extend_from_slice(&hash.to_le_vec());
	expected.push(OpCode::SYSCALL as u8);
	expected.extend_from_slice(&hex::decode(&InteropService::SystemContractCall.hash()).unwrap());
	assert_eq!(script.to_vec(), expected);

	// The pushed bytes parse back into the same `UInt160`.
	let pushed = &script[script.len() - 25..script.len() - 5];
	assert_eq!(
		neo3_primitives::UInt160::from_bytes(pushed).unwrap().to_string(),
		hash.to_hex_big_endian()
	);
}

#[test]
fn failed_composite_parameters_leave_existing_scripts_intact() {
	let mut builder = ScriptBuilder::new();
	builder.push_bool(true);
	let before = builder.to_bytes();
	let valid = ContractParameter::integer(7.into());
	let invalid = ContractParameter::integer(BigInt::from(1) << 255usize);
	let args = [invalid.clone(), valid.clone()];
	assert!(builder.push_params(&args).is_err());
	assert_eq!(builder.to_bytes(), before);
	assert!(builder.push_array(&args).is_err());
	assert_eq!(builder.to_bytes(), before);
	let array = ContractParameter::array(args.to_vec());
	assert!(builder.push_param(&array).is_err());
	assert_eq!(builder.to_bytes(), before);
	let entries = [(invalid, valid)];
	assert!(builder.push_map(&entries).is_err());
	assert_eq!(builder.to_bytes(), before);
	assert!(builder.contract_call(&H160::zero(), "test", &args, None).is_err());
	assert_eq!(builder.to_bytes(), before);
}

// NeoGo v0.123.0, params.ExpandArrayIntoScript and
// params.CreateFunctionInvocationScript with method "run" and zero hash.
#[test]
fn map_order_matches_neogo_for_calls_and_contract_witnesses() {
	use crate::builder::{Witness, WitnessExt};
	let pair = |k: &str, n: i64| {
		(ContractParameter::string(k.into()), ContractParameter::integer(n.into()))
	};
	let flat = vec![pair("z", 1), pair("a", 2)];
	let nested = vec![
		(ContractParameter::string("outer".into()), ContractParameter::map(flat.clone())),
		(
			ContractParameter::boolean(true),
			ContractParameter::array(vec![
				ContractParameter::integer(BigInt::from(1) << 64usize),
				ContractParameter::h160(&H160::from_slice(&(0..20).collect::<Vec<u8>>())),
				ContractParameter::byte_array(vec![0, 1, 255]),
			]),
		),
	];
	for (pairs, expected) in [
		(vec![], "c8"),
		(flat, "120c0161110c017a12be"),
		(
			nested,
			concat!(
				"0c030001ff0c14131211100f0e0d0c0b0a09080706050403020100",
				"040000000000000000010000000000000013c008120c0161110c017a12be0c056f7574657212be"
			),
		),
	] {
		let mut b = ScriptBuilder::new();
		b.push_map(&pairs).unwrap();
		assert_eq!(hex::encode(b.to_bytes()), expected);
		let args = vec![ContractParameter::map(pairs)];
		let mut call = ScriptBuilder::new();
		call.contract_call(&H160::zero(), "run", &args, None).unwrap();
		assert_eq!(
			hex::encode(call.to_bytes()),
			format!(
				"{expected}11c01f0c0372756e0c14000000000000000000000000000000000000000041627d5b52"
			)
		);
		let witness = Witness::create_contract_witness(args).unwrap();
		assert_eq!(hex::encode(witness.invocation_script()), expected);
	}
}

#[test]
fn duplicate_map_keys_are_rejected_before_modifying_scripts() {
	use ContractParameter as P;
	let hash = H160::from_slice(&(0..20).collect::<Vec<u8>>());
	let mut b = ScriptBuilder::new();
	b.push_bool(true);
	let initial = b.to_bytes();
	for (first, second) in [
		(P::h160(&hash), P::byte_array(hash.as_bytes().iter().rev().copied().collect())),
		(P::string("é".into()), P::byte_array("é".as_bytes().to_vec())),
		(P::integer(1.into()), P::integer(1.into())),
	] {
		let pairs = vec![(first, P::any()), (second, P::boolean(true))];
		assert!(b.push_map(&pairs).is_err());
		let nested = P::array(vec![P::map(pairs)]);
		assert!(b.contract_call(&hash, "run", &[nested], None).is_err());
		assert_eq!(b.to_bytes(), initial);
	}
}

#[test]
fn map_keys_follow_vm_byte_limits_and_fail_atomically() {
	let mut b = ScriptBuilder::new();
	b.push_bool(true);
	let initial = b.to_bytes();
	for key in [
		ContractParameter::any(),
		ContractParameter::array(vec![]),
		ContractParameter::map(vec![]),
		ContractParameter::byte_array(vec![0; 65]),
		ContractParameter::string("é".repeat(33)),
	] {
		let pairs = vec![(key, ContractParameter::any())];
		assert!(b.push_map(&pairs).is_err());
		assert!(
			b.push_param(&ContractParameter::array(vec![ContractParameter::map(pairs)]))
				.is_err()
		);
		assert_eq!(b.to_bytes(), initial);
	}
	b.push_map(&[(
		ContractParameter::string("é".repeat(32)),
		ContractParameter::byte_array(vec![0; 65]),
	)])
	.unwrap();
}

#[test]
fn test_map() {
	let entries = vec![(
		ContractParameter::string("first".to_string()),
		ContractParameter::byte_array(hex::decode("7365636f6e64").unwrap()),
	)];

	let mut builder = ScriptBuilder::new();
	builder.push_map(&entries).unwrap();

	let expected = builder.to_bytes().to_hex_string();

	let mut builder2 = ScriptBuilder::new();
	builder2
		.push_data(hex::decode("7365636f6e64").unwrap())
		.push_data("first".as_bytes().to_vec())
		.push_integer(BigInt::from(1))
		.op_code(&[OpCode::PACKMAP]);

	let expected2 = builder2.to_bytes().to_hex_string();

	let builder3 = ScriptBuilder::new().push_map(&entries).unwrap().to_bytes().to_hex_string();

	assert_eq!(expected, expected2);
	assert_eq!(expected, builder3);
}

#[test]
fn test_map_nested() {
	let inner = vec![(
		ContractParameter::string("inner_key".to_string()),
		ContractParameter::integer(42.into()),
	)];
	let outer =
		vec![(ContractParameter::string("outer_key".to_string()), ContractParameter::map(inner))];

	let expected = ScriptBuilder::new().push_map(&outer).unwrap().to_bytes().to_hex_string();

	// Manually build the expected script
	let mut manual_builder = ScriptBuilder::new();
	manual_builder
		.push_integer(BigInt::from(42))
		.push_data("inner_key".as_bytes().to_vec())
		.push_integer(BigInt::from(1))
		.op_code(&[OpCode::PACKMAP])
		.push_data("outer_key".as_bytes().to_vec())
		.push_integer(BigInt::from(1))
		.op_code(&[OpCode::PACKMAP]);

	let manual_expected = manual_builder.to_bytes().to_hex_string();

	assert_eq!(expected, manual_expected);
}

#[test]
fn test_contract_call_pushes_params_in_canonical_order() {
	let hash = H160::from_hex("0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5").unwrap();
	let params = vec![
		ContractParameter::integer(1.into()),
		ContractParameter::integer(2.into()),
		ContractParameter::integer(3.into()),
	];
	let mut builder = ScriptBuilder::new();
	builder.contract_call(&hash, "testMethod", &params, None).unwrap();
	let script = builder.to_bytes();

	// Elements must be pushed in reverse order so PACK pops param[0] first.
	let expected_prefix = [
		OpCode::PUSH3 as u8,
		OpCode::PUSH2 as u8,
		OpCode::PUSH1 as u8,
		OpCode::PUSH3 as u8,
		OpCode::PACK as u8,
	];
	assert!(
		script.starts_with(&expected_prefix),
		"expected script to start with {:?}, got {:?}",
		expected_prefix,
		&script[..expected_prefix.len().min(script.len())]
	);
}

#[test]
fn zero_iterator_limit_emits_only_an_empty_array() {
	let script = ScriptBuilder::build_contract_call_and_unwrap_iterator(
		&H160::zero(),
		"tokens",
		&[],
		0,
		None,
	)
	.unwrap();
	assert_eq!(script, [OpCode::NEWARRAY0 as u8]);
}

#[test]
fn test_build_contract_call_and_unwrap_iterator_uses_newarray0_and_jmpifnot() {
	let hash = H160::from_hex("0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5").unwrap();
	let script =
		ScriptBuilder::build_contract_call_and_unwrap_iterator(&hash, "tokens", &[], 10, None)
			.unwrap();

	assert!(script.contains(&(OpCode::NEWARRAY0 as u8)));
	assert!(!script.contains(&(OpCode::NEWARRAY as u8)));
	assert!(script.contains(&(OpCode::JMPIFNOT as u8)));
}

#[test]
fn typed_null_contract_parameter_emits_pushnull() {
	use crate::neo_types::contract::{ContractParameterType, ContractParameterValue};
	let mut builder = ScriptBuilder::new();
	let param = ContractParameter::new(ContractParameterValue::Null(ContractParameterType::String));
	builder.push_param(&param).unwrap();
	assert_eq!(builder.to_bytes(), [OpCode::PUSHNULL as u8]);
}

fn assert_builder(builder: &ScriptBuilder, expected: &[u8]) {
	assert_eq!(builder.to_bytes().to_vec(), expected);
}
