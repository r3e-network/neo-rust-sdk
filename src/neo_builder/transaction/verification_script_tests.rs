use hex_literal::hex;

use super::*;
use crate::neo_crypto::utils::{FromHexString, ToHexString};

#[test]
fn test_from_public_key() {
	let key = "035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50";
	let pubkey = Secp256r1PublicKey::from_encoded(key).unwrap();
	let script = VerificationScript::from_public_key(&pubkey);
	let expected = format!(
		"{}21{}{}{}",
		OpCode::PUSHDATA1.to_hex_string(),
		key,
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckSig.hash()
	)
	.from_hex_string()
	.unwrap();

	assert_eq!(script.script(), &expected);
}

#[test]
fn test_from_public_keys() {
	let key1 = hex!("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50").to_vec();
	let key2 = hex!("03eda286d19f7ee0b472afd1163d803d620a961e1581a8f2704b52c0285f6e022d").to_vec();
	let key3 = hex!("03ac81ec17f2f15fd6d193182f927c5971559c2a32b9408a06fec9e711fb7ca02e").to_vec();

	let mut pubkeys = vec![
		Secp256r1PublicKeyExt::from_bytes(&key1).unwrap(),
		Secp256r1PublicKeyExt::from_bytes(&key2).unwrap(),
		Secp256r1PublicKeyExt::from_bytes(&key3).unwrap(),
	];

	let script = VerificationScript::from_multi_sig(&mut pubkeys, 2);

	let expected = format!(
		"{}{}21{}{}21{}{}21{}{}{}{}",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		key1.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		key3.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		key2.to_hex_string(),
		OpCode::PUSH3.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckMultiSig.hash()
	)
	.from_hex_string()
	.unwrap();

	assert_eq!(script.script(), &expected);
}

#[test]
fn test_serialize_deserialize() {
	let key = "035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50";
	let pubkey = Secp256r1PublicKey::from_encoded(key).unwrap();

	let script = VerificationScript::from_public_key(&pubkey);

	let expected = format!(
		"{}21{}{}{}",
		OpCode::PUSHDATA1.to_hex_string(),
		key,
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckSig.hash()
	);

	let serialized = script.to_array();

	let deserialized = VerificationScript::try_from_serialized_script(&serialized).unwrap();

	// Check deserialized script matches
	assert_eq!(deserialized.script(), &expected.from_hex_string().unwrap());
}

#[test]
fn test_get_signing_threshold() {
	// let key = hex!("...").to_vec();
	//
	// let script = VerificationScript::from(key);
	// assert_eq!(script.get_signing_threshold(), 2);
	//
	// let script = VerificationScript::from(long_script);
	// assert_eq!(script.get_signing_threshold(), 127);
}

#[test]
fn test_invalid_script() {
	let script = VerificationScript::from(hex!("0123456789abcdef").to_vec());

	assert!(script.get_signing_threshold().is_err());
	assert!(script.get_public_keys().is_err());
	assert!(script.get_nr_of_accounts().is_err());
}

#[test]
fn test_is_single_sig_script() -> Result<(), BuilderError> {
	let script = format!(
		"{}2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef{}{}",
		OpCode::PUSHDATA1.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckSig.hash()
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);
	assert!(verification.is_single_sig());

	Ok(())
}

#[test]
fn test_is_multi_sig() -> Result<(), BuilderError> {
	let script = format!(
		"{}{}{}{}{}{}{}{}{}{}",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSHDATA1.to_hex_string(),
		"2103f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b",
		OpCode::PUSH3.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckMultiSig.hash()
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);
	assert!(verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_too_short() -> Result<(), BuilderError> {
	let script = hex::decode("a89429c3be9f")
		.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;
	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_n_less_than_one() -> Result<(), BuilderError> {
	let script = format!(
		"{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH0.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSH1.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_abrupt_end() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_wrong_push_data() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"43031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_n_greater_than_m() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH3.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string(),
		OpCode::SYSCALL.to_hex_string()
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_m_incorrect() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH3.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string(),
		OpCode::SYSCALL.to_hex_string()
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_missing_push_null() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH2.to_hex_string(),
		OpCode::SYSCALL.to_hex_string()
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_missing_syscall() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}3073b3bb",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string()
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_fail_is_multi_sig_wrong_interop_service() -> Result<(), BuilderError> {
	let script = hex::decode(format!(
		"{}{}{}{}{}{}{}{}103ab300",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSH3.to_hex_string(),
		OpCode::PUSHNULL.to_hex_string(),
		OpCode::SYSCALL.to_hex_string()
	))
	.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?;

	let verification = VerificationScript::from(script);
	assert!(!verification.is_multi_sig());

	Ok(())
}

#[test]
fn test_public_keys_from_single_sig() -> Result<(), BuilderError> {
	let script = format!(
		"{}{}{}{}",
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckSig.hash()
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);

	let keys = verification.get_public_keys().unwrap();

	assert_eq!(keys.len(), 1);

	let encoded = keys[0].get_encoded(true);

	assert_eq!(
		hex::encode(&encoded),
		"02028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef"
	);

	Ok(())
}

#[test]
fn test_get_signatures_returns_empty_for_verification_script() -> Result<(), BuilderError> {
	let script = format!(
		"{}{}{}{}",
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckSig.hash()
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);

	assert!(verification.get_signatures().is_empty());
	Ok(())
}

#[test]
fn test_public_keys_from_multi_sig() -> Result<(), BuilderError> {
	let script = format!(
		"{}{}{}{}{}{}{}{}{}{}",
		OpCode::PUSH2.to_hex_string(),
		OpCode::PUSHDATA1.to_hex_string(),
		"2102028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef",
		OpCode::PUSHDATA1.to_hex_string(),
		"21031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9",
		OpCode::PUSHDATA1.to_hex_string(),
		"2103f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b",
		OpCode::PUSH3.to_hex_string(),
		OpCode::SYSCALL.to_hex_string(),
		InteropService::SystemCryptoCheckMultiSig.hash()
	);

	let verification = VerificationScript::from(
		hex::decode(&script)
			.map_err(|e| BuilderError::InvalidScript(format!("Failed to decode hex: {}", e)))?,
	);

	let keys = verification.get_public_keys()?;

	assert_eq!(keys.len(), 3);

	let key1 = keys[0].get_encoded(true);
	let key2 = keys[1].get_encoded(true);
	let key3 = keys[2].get_encoded(true);

	assert_eq!(
		hex::encode(&key1),
		"02028a99826edc0c97d18e22b6932373d908d323aa7f92656a77ec26e8861699ef"
	);
	assert_eq!(
		hex::encode(&key2),
		"031d8e1630ce640966967bc6d95223d21f44304133003140c3b52004dc981349c9"
	);
	assert_eq!(
		hex::encode(&key3),
		"03f0f9b358dfed564e74ffe242713f8bc866414226649f59859b140a130818898b"
	);

	Ok(())
}

#[test]
fn test_try_to_array_rejects_oversized_script() {
	// The node bounds witness scripts at 1024 bytes (canonical
	// `MAX_VERIFICATION_SCRIPT`).
	let script =
		VerificationScript::from(vec![0_u8; NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize + 1]);

	assert!(matches!(
		script.try_to_array(),
		Err(BuilderError::InvalidScript(message))
			if message.contains("verification script exceeds maximum witness script size")
	));
}
