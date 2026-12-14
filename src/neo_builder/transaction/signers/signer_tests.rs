use std::{collections::HashSet, ops::Deref};

use lazy_static::lazy_static;
use primitive_types::H160;

use crate::{
	ScriptHash, ScriptHashExtension,
	builder::{
		AccountSigner, BuilderError, ContractSigner, SignerTrait, TransactionError,
		TransactionSigner, WitnessCondition, WitnessRule, WitnessRuleAction, WitnessScope,
		uint160_from_script_hash,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
	neo_protocol::{Account, AccountTrait},
};
use neo3::builder::Signer;

lazy_static! {
	pub static ref SCRIPT_HASH: ScriptHash = {
		Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ")
			.unwrap()
			.get_script_hash()
	};
	pub static ref SCRIPT_HASH1: H160 = H160::from_script(&hex::decode("d802a401").unwrap());
	pub static ref SCRIPT_HASH2: H160 = H160::from_script(&hex::decode("c503b112").unwrap());
	pub static ref GROUP_PUB_KEY1: Secp256r1PublicKey = Secp256r1PublicKey::from_encoded(
		"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
	)
	.unwrap();
	pub static ref GROUP_PUB_KEY2: Secp256r1PublicKey = Secp256r1PublicKey::from_encoded(
		"02958ab88e4cea7ae1848047daeb8883daf5fdf5c1301dbbfe973f0a29fe75de60",
	)
	.unwrap();
}

#[test]
fn test_create_signer_with_call_by_entry_scope() {
	let signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();

	assert_eq!(signer.signer_hash, *SCRIPT_HASH);
	assert_eq!(signer.scope, WitnessScope::CALLED_BY_ENTRY);
	assert!(signer.get_allowed_contracts().is_empty());
	assert!(signer.get_allowed_groups().is_empty());
}

#[test]
fn test_create_signer_with_global_scope() {
	let signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

	assert_eq!(signer.signer_hash, *SCRIPT_HASH);
	assert_eq!(signer.scope, WitnessScope::GLOBAL);
	assert!(signer.get_allowed_contracts().is_empty());
	assert!(signer.get_allowed_groups().is_empty());
}

#[test]
fn test_build_valid_signer1() {
	let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
		.expect("Should be able to create AccountSigner with called_by_entry scope in test");
	signer
		.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2])
		.expect("Should be able to set allowed contracts in test");

	assert_eq!(signer.signer_hash, *SCRIPT_HASH);
	assert_eq!(signer.get_scope(), WitnessScope::CALLED_BY_ENTRY | WitnessScope::CUSTOM_CONTRACTS);
	assert_eq!(
		signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
		vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
	);
	assert!(signer.get_allowed_groups().is_empty());
}

#[test]
fn test_build_valid_signer2() {
	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into())
		.expect("Should be able to create AccountSigner with none scope in test");
	signer
		.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2])
		.expect("Should be able to set allowed contracts in test");

	assert_eq!(signer.signer_hash, *SCRIPT_HASH);
	assert_eq!(signer.get_scope(), WitnessScope::CUSTOM_CONTRACTS);
	assert_eq!(
		signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
		vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
	);
	assert!(signer.get_allowed_groups().is_empty());
}

#[test]
fn test_build_valid_signer3() {
	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into())
		.expect("Should be able to create AccountSigner with none scope in test");
	signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("Should be able to set allowed groups in test");

	assert_eq!(signer.signer_hash, *SCRIPT_HASH);
	assert_eq!(signer.get_scope(), WitnessScope::CUSTOM_GROUPS);
	assert_eq!(
		signer.get_allowed_groups().iter().cloned().collect::<HashSet<_>>(),
		vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()].into_iter().collect()
	);
	assert!(signer.get_allowed_contracts().is_empty());
}

#[test]
fn test_fail_building_signer_with_global_scope_and_custom_contracts() {
	let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
	let err = signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(
			"Trying to set allowed contracts on a Signer with global scope.".to_string()
		)
	);
}

#[test]
fn test_fail_building_signer_with_global_scope_and_custom_groups() {
	let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
	let err = signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(
			"Trying to set allowed contract groups on a Signer with global scope.".to_string()
		)
	);
}

#[test]
fn test_fail_building_signer_too_many_contracts() {
	let script = H160::from_hex("3ab0be8672e25cf475219d018ded961ec684ca88").unwrap();
	let contracts = vec![script; 17];

	let err = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
		.unwrap()
		.set_allowed_contracts(contracts)
		.unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} allowed contracts on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		))
	);
}

#[test]
fn test_fail_building_signer_too_many_contracts_added_separately() {
	let script = H160::from_hex("3ab0be8672e25cf475219d018ded961ec684ca88").unwrap();
	let contracts = vec![script; 16];

	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
	signer.set_allowed_contracts(vec![script]).expect("");

	let err = signer.set_allowed_contracts(contracts).unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} allowed contracts on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		))
	);
}

#[test]
fn test_fail_building_signer_too_many_groups() {
	let public_key = Secp256r1PublicKey::from_encoded(
		"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
	)
	.unwrap();
	let groups = (0..=16).map(|_| public_key.clone()).collect::<Vec<_>>();

	let err = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into())
		.unwrap()
		.set_allowed_groups(groups)
		.unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} allowed contract groups on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		))
	);
}

#[test]
fn test_fail_building_signer_too_many_groups_added_separately() {
	let public_key = Secp256r1PublicKey::from_encoded(
		"0306d3e7f18e6dd477d34ce3cfeca172a877f3c907cc6c2b66c295d1fcc76ff8f7",
	)
	.unwrap();
	let groups = (0..=15).map(|_| public_key.clone()).collect::<Vec<_>>();

	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
	signer.set_allowed_groups(vec![public_key]).expect("");

	let err = signer.set_allowed_groups(groups).unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} allowed contract groups on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		))
	);
}

#[test]
fn checked_signer_paths_reject_mutated_scopes_and_inactive_restrictions() {
	let invalid = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
	let mut account = AccountSigner::called_by_entry_hash160(*SCRIPT_HASH).unwrap();
	let mut contract = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
	let mut raw = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::NONE).unwrap();
	account.set_scope(invalid);
	contract.set_scope(invalid);
	raw.set_scope(invalid);
	assert!(account.try_to_array().is_err());
	assert!(contract.try_to_array().is_err());
	assert!(raw.try_to_array().is_err());
	let mut hidden = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::NONE).unwrap();
	hidden.get_allowed_contracts_mut().push(*SCRIPT_HASH1);
	let mut mismatch = AccountSigner::none_hash160(*SCRIPT_HASH).unwrap();
	mismatch.set_signer_hash(*SCRIPT_HASH1);
	for signer in [
		Signer::from(account),
		Signer::from(contract),
		Signer::TransactionSigner(raw),
		Signer::TransactionSigner(hidden),
		Signer::from(mismatch),
	] {
		let mut writer = Encoder::new();
		writer.write_bytes(&[9]);
		assert!(signer.try_encode(&mut writer).is_err());
		signer.encode(&mut writer);
		assert_eq!(writer.into_bytes(), [9]);
		assert!(signer.to_array().is_empty());
		assert!(signer.try_to_transaction_signer().is_err());
		assert!(serde_json::to_value(&signer).is_err());
	}
}

#[test]
fn full_signer_constructor_checks_limits_and_scope_consistency() {
	for (scope, count) in [
		(WitnessScope::NONE, 1),
		(WitnessScope::CUSTOM_CONTRACTS, NeoConstants::MAX_SIGNER_SUBITEMS as usize + 1),
	] {
		let result = TransactionSigner::new_full(
			*SCRIPT_HASH,
			scope,
			vec![*SCRIPT_HASH1; count],
			vec![],
			vec![],
		);
		assert!(matches!(result, Err(BuilderError::SignerConfiguration(_))));
	}
}

#[test]
fn legacy_transaction_signer_conversion_preserves_invalid_scope_without_panicking() {
	let mut signer = Signer::from(ContractSigner::global(*SCRIPT_HASH, &[]));
	let scope = WitnessScope::GLOBAL | WitnessScope::CUSTOM_CONTRACTS;
	signer.set_scope(scope);
	for public in [Into::<TransactionSigner>::into(&signer), (&mut signer).into(), signer.into()] {
		assert_eq!(public.scope, scope);
		assert!(public.try_to_array().is_err());
	}
}

#[test]
fn signer_from_bytes_consumes_the_whole_input_but_stream_decode_does_not() {
	let signer = Signer::from(AccountSigner::none_hash160(*SCRIPT_HASH).unwrap());
	let mut bytes = signer.try_to_array().unwrap();
	assert!(Signer::from_bytes(&bytes).is_ok());
	bytes.push(42);
	assert!(Signer::from_bytes(&bytes).is_err());
	let mut reader = Decoder::new(&bytes);
	Signer::decode(&mut reader).unwrap();
	assert_eq!(reader.remaining_slice(), &[42]);
	let mut scoped = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::CUSTOM_CONTRACTS)
		.unwrap()
		.try_to_array()
		.unwrap();
	assert_eq!(scoped.pop(), Some(0));
	scoped.extend([0xfd, 0, 0]);
	assert!(Signer::from_bytes(&scoped).is_err());
}

#[test]
fn test_account_signer_try_to_array_rejects_too_many_allowed_contracts() {
	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
	signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
	signer
		.get_allowed_contracts_mut()
		.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

	assert!(matches!(
		signer.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("allowed contracts")
	));
}

#[test]
fn test_contract_signer_try_to_array_rejects_too_many_allowed_groups() {
	let mut signer = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
	signer.set_scope(WitnessScope::CUSTOM_GROUPS);
	signer
		.get_allowed_groups_mut()
		.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| GROUP_PUB_KEY1.clone()));

	assert!(matches!(
		signer.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("allowed contract groups")
	));
}

#[test]
fn test_transaction_signer_try_to_array_rejects_rule_with_too_many_expressions() {
	let mut signer = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::WITNESS_RULES).unwrap();
	signer.get_rules_mut().push(WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::And {
			conditions: (0..=NeoConstants::MAX_SIGNER_SUBITEMS)
				.map(|_| WitnessCondition::Boolean { value: true })
				.collect(),
		},
	));

	assert!(matches!(
		signer.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("witness condition")
	));
}

#[test]
fn test_transaction_signer_try_to_array_rejects_too_many_rules() {
	let mut signer = TransactionSigner::new(*SCRIPT_HASH, WitnessScope::WITNESS_RULES).unwrap();
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
	);
	signer
		.get_rules_mut()
		.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| rule.clone()));

	assert!(matches!(
		signer.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("rules")
	));
}

#[test]
fn test_serialize_global_scope() {
	let mut buffer = Encoder::new();

	AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap().encode(&mut buffer);

	let expected = format!(
		"{}{:02x}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		WitnessScope::GLOBAL.to_byte()
	);
	assert_eq!(hex::encode(buffer.to_bytes()), expected);
}

#[test]
fn test_serialize_custom_contracts_scope_produces_correct_byte_array() {
	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
	signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).unwrap();

	let expected = format!(
		"{}{:02x}02{}{}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		WitnessScope::CUSTOM_CONTRACTS.to_byte(),
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array())
	);

	assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
}

#[test]
fn test_serialize_custom_group_scope() {
	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();
	signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");

	let expected = format!(
		"{}{:02x}02{}{}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		WitnessScope::CUSTOM_GROUPS.to_byte(),
		GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x"),
		GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x"),
	);

	assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
}

#[test]
fn test_serialize_multiple_scopes_contracts_groups_and_rules() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) },
	);
	let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");
	signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
	signer.set_rules(vec![rule]).expect("");

	let expected = format!(
		"{}{}{}{}{}{}{}{}{}{}{}{}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		"71",
		"02",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
		"02",
		GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x"),
		GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x"),
		"01",
		"01",
		"28",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
	);

	assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
}

#[test]
fn test_fail_deserialize_too_many_contracts() {
	let mut data = uint160_from_script_hash(&SCRIPT_HASH).to_array().to_vec();
	data.push(0x11); // scope: CalledByEntry | CustomContracts
	data.push(0x11); // list length 17 exceeds MAX_SIGNER_SUBITEMS
	for _ in 0..=17 {
		data.extend_from_slice(SCRIPT_HASH1.as_bytes());
	}

	let err = Signer::from_bytes(&data).unwrap_err();

	// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
	// its bounds message differs from the legacy SDK text.
	assert!(err.to_string().contains("Invalid transaction signer"));
}

#[test]
fn test_fail_deserialize_too_many_contract_groups() {
	let mut serialized =
		format!("{}2111", hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()));
	for _ in 0..=17 {
		serialized.push_str(GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x"));
	}
	let data = hex::decode(&serialized).unwrap();

	let err = Signer::from_bytes(&data).unwrap_err();

	// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
	// its bounds message differs from the legacy SDK text.
	assert!(err.to_string().contains("Invalid transaction signer"));
}

#[test]
fn test_fail_deserialize_too_many_rules() {
	let mut serialized =
		format!("{}4111", hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()));
	for _ in 0..=17 {
		serialized.push_str("01");
		serialized.push_str("28");
		serialized.push_str(&hex::encode(SCRIPT_HASH1.as_bytes()));
	}
	let data = hex::decode(&serialized).unwrap();

	let err = Signer::from_bytes(&data).unwrap_err();

	// The canonical codec rejects counts above `MAX_SIGNER_SUBITEMS`;
	// its bounds message differs from the legacy SDK text.
	assert!(err.to_string().contains("Invalid transaction signer"));
}

#[test]
fn test_get_size() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::And {
			conditions: vec![
				WitnessCondition::Boolean { value: true },
				WitnessCondition::Boolean { value: false },
			],
		},
	);
	let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");
	signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
	signer.set_rules(vec![rule.clone(), rule]).expect("");

	let expected_size = 20 // Account script hash
        + 1 // Scope byte
        + 1 // length byte of allowed contracts list
        + 20 + 20 // Script hashes of two allowed contracts
        + 1 // length byte of allowed groups list
        + 33 + 33 // Public keys of two allowed groups
        + 1 // length byte of rules list
        + 1 // byte for WitnessRuleAction Allow
        + 1 // byte for WitnessCondition type (AndCondition)
        + 1 // length of AND condition list
        + 1 // byte for WitnessCondition type (BooleanCondition)
        + 1 // byte for value of BooleanCondition
        + 1 // byte for WitnessCondition type (BooleanCondition)
        + 1 // byte for value of BooleanCondition
        + 1 // byte for WitnessRuleAction Allow
        + 1 // byte for WitnessCondition type (AndCondition)
        + 1 // length of AND condition list
        + 1 // byte for WitnessCondition type (BooleanCondition)
        + 1 // byte for value of BooleanCondition
        + 1 // byte for WitnessCondition type (BooleanCondition)
        + 1; // byte for value of BooleanCondition

	assert_eq!(signer.size(), expected_size);
}

#[test]
fn test_serialize_deserialize_max_nested_rules() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::And {
			conditions: vec![WitnessCondition::And {
				conditions: vec![WitnessCondition::Boolean { value: true }],
			}],
		},
	);

	let mut buffer = Encoder::new();
	let mut account_signer = AccountSigner::none(&ScriptHash::zero().into()).unwrap();

	account_signer.set_rules(vec![rule]).unwrap();
	account_signer.encode(&mut buffer);

	let expected =
		hex::decode("0000000000000000000000000000000000000000400101020102010001").unwrap();
	assert_eq!(buffer.to_bytes(), expected);
}

#[test]
fn test_fail_adding_rules_to_global_signer() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
	);

	let mut signer = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

	let err = signer.set_rules(vec![rule]).unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(
			"Trying to set witness rules on a Signer with global scope.".to_string()
		)
	);
}

#[test]
fn test_fail_adding_too_many_rules() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::ScriptHash { hash: uint160_from_script_hash(&SCRIPT_HASH) },
	);

	let mut signer = AccountSigner::none(&SCRIPT_HASH.deref().into()).unwrap();

	for _ in 0..NeoConstants::MAX_SIGNER_SUBITEMS {
		signer.set_rules(vec![rule.clone()]).unwrap();
	}

	let err = signer.set_rules(vec![rule]).unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(format!(
			"Trying to set more than {} allowed witness rules on a signer.",
			NeoConstants::MAX_SIGNER_SUBITEMS
		))
	);
}

#[test]
fn test_signer_equals() {
	let signer1 = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();
	let signer2 = AccountSigner::global(&SCRIPT_HASH.deref().into()).unwrap();

	assert_eq!(signer1, signer2);

	let signer3 = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
	let signer4 = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);

	assert_eq!(signer3, signer4);

	let mut signer5 = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer5
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");
	signer5.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");

	let mut signer6 = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer6
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");
	signer6.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");

	assert_eq!(signer5, signer6);
}

#[test]
fn test_to_account_signer_accepts_account_variant() {
	let account_signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	let signer = Signer::from(account_signer.clone());

	let converted = signer.to_account_signer().unwrap();

	assert_eq!(converted, account_signer);
}

#[test]
fn test_to_account_signer_rejects_other_variants() {
	let contract_signer = Signer::from(ContractSigner::called_by_entry(*SCRIPT_HASH, &[]));

	let err = contract_signer.to_account_signer().unwrap_err();

	assert_eq!(
		err,
		BuilderError::IllegalState("Cannot convert ContractSigner into AccountSigner".to_string())
	);
}

#[test]
fn test_to_contract_signer_accepts_contract_variant() {
	let contract_signer = ContractSigner::called_by_entry(*SCRIPT_HASH, &[]);
	let signer = Signer::from(contract_signer.clone());

	let converted = signer.to_contract_signer().unwrap();

	assert_eq!(converted, contract_signer);
}

#[test]
fn test_to_contract_signer_rejects_other_variants() {
	let account_signer =
		Signer::from(AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap());

	let err = account_signer.to_contract_signer().unwrap_err();

	assert_eq!(
		err,
		BuilderError::IllegalState("Cannot convert AccountSigner into ContractSigner".to_string())
	);
}

#[test]
fn test_try_to_transaction_signer_preserves_signer_data() {
	let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer.set_allowed_contracts(vec![*SCRIPT_HASH1]).unwrap();
	let expected_hash = signer.get_script_hash();
	let expected_scope = signer.get_scope();
	let expected_contracts = signer.get_allowed_contracts().clone();
	let signer = Signer::from(signer);

	let converted = signer.try_to_transaction_signer().unwrap();

	assert_eq!(converted.account, expected_hash);
	assert_eq!(converted.scope, expected_scope);
	assert_eq!(converted.allowed_contracts, Some(expected_contracts));
	assert_eq!(converted.allowed_groups, Some(Vec::new()));
	assert_eq!(converted.rules, Some(Vec::new()));
}

#[test]
fn test_try_to_transaction_signer_rejects_invalid_scopes() {
	let account =
		Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ").unwrap();
	let mut account_signer = AccountSigner::called_by_entry(&account).unwrap();
	account_signer.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
	let signer = Signer::from(account_signer);

	let err = signer.try_to_transaction_signer().unwrap_err();

	assert_eq!(
		err,
		BuilderError::SignerConfiguration(
			"Global scope cannot be combined with other scopes".to_string()
		)
	);
}

#[test]
fn test_serialize_with_multiple_scopes_contracts_groups_and_rules() {
	let rule = WitnessRule::new(
		WitnessRuleAction::Allow,
		WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) },
	);
	let mut signer = AccountSigner::called_by_entry(&SCRIPT_HASH.deref().into()).unwrap();
	signer
		.set_allowed_groups(vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()])
		.expect("");
	signer.set_allowed_contracts(vec![*SCRIPT_HASH1, *SCRIPT_HASH2]).expect("");
	signer.set_rules(vec![rule]).expect("");

	let expected = format!(
		"{}{}{}{}{}{}{}{}{}{}{}{}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		"71",
		"02",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
		"02",
		GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x"),
		GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x"),
		"01",
		"01",
		"28",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
	);

	assert_eq!(signer.to_array(), hex::decode(&expected).unwrap());
}

#[test]
fn test_deserialize() {
	let data_str = format!(
		"{}{}{}{}{}{}{}{}{}{}{}{}",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH).to_array()),
		"71",
		"02",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array()),
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH2).to_array()),
		"02",
		GROUP_PUB_KEY1.get_encoded_compressed_hex().trim_start_matches("0x"),
		GROUP_PUB_KEY2.get_encoded_compressed_hex().trim_start_matches("0x"),
		"01",
		"01",
		"28",
		hex::encode(uint160_from_script_hash(&SCRIPT_HASH1).to_array())
	);
	let serialized = hex::decode(&data_str).unwrap();

	let signer = Signer::from_bytes(&serialized).unwrap();

	assert_eq!(signer.get_signer_hash(), SCRIPT_HASH.deref());

	assert_eq!(
		signer.get_scope(),
		WitnessScope::CALLED_BY_ENTRY
			| WitnessScope::CUSTOM_CONTRACTS
			| WitnessScope::CUSTOM_GROUPS
			| WitnessScope::WITNESS_RULES
	);

	assert_eq!(
		signer.get_allowed_contracts().iter().cloned().collect::<HashSet<_>>(),
		vec![*SCRIPT_HASH1, *SCRIPT_HASH2].into_iter().collect()
	);

	assert_eq!(
		signer.get_allowed_groups().iter().cloned().collect::<HashSet<_>>(),
		vec![GROUP_PUB_KEY1.clone(), GROUP_PUB_KEY2.clone()].into_iter().collect()
	);

	let rule = &signer.get_rules()[0];
	assert_eq!(rule.action, WitnessRuleAction::Allow);
	assert_eq!(
		rule.condition,
		WitnessCondition::CalledByContract { hash: uint160_from_script_hash(&SCRIPT_HASH1) }
	);
}
