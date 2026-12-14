use super::*;

#[test]
fn test_derivation_path_parsing() {
	let path = DerivationPath::from_string("m/44'/888'/0'/0/0").unwrap();
	assert_eq!(path.purpose, 0x80000000 + 44);
	assert_eq!(path.coin_type, 0x80000000 + 888);
	assert_eq!(path.account, 0x80000000);
	assert_eq!(path.change, 0);
	assert_eq!(path.index, 0);

	let path_str = path.to_string();
	assert_eq!(path_str, "m/44'/888'/0'/0/0");
}

#[test]
fn canonical_cache_and_batch_bounds() {
	let mut wallet = HDWallet::generate(12, None).unwrap();
	let first = wallet.get_default_account().unwrap().get_address();
	for alias in ["44'/888'/0'/0/0", "m/044'/888'/0'/00/000"] {
		assert_eq!(wallet.derive_account(alias).unwrap().get_address(), first);
	}
	assert_eq!(wallet.accounts.len(), 1);
	assert!(wallet.derive_accounts(HARDENED - 1, 2).is_err());
	assert!(wallet.derive_accounts(1, u32::MAX).is_err());
	assert!(wallet.derive_accounts(u32::MAX, 0).unwrap().is_empty());
	assert_eq!(wallet.accounts.len(), 1);
	let batch = wallet.derive_accounts(0, 4).unwrap();
	assert_eq!(batch.len(), 4);
	assert_eq!(wallet.accounts.len(), 4);
	let mut individual =
		HDWallet::from_phrase(wallet.mnemonic_phrase(), None, Language::English).unwrap();
	for (i, account) in batch.iter().enumerate() {
		assert_eq!(
			account.get_address(),
			individual
				.derive_account(&format!("m/44'/888'/{i}'/0/0"))
				.unwrap()
				.get_address()
		);
	}
	let last = wallet.derive_accounts(HARDENED - 1, 1).unwrap();
	assert_eq!(
		last[0].get_address(),
		individual.derive_account("m/44'/888'/2147483647'/0/0").unwrap().get_address()
	);
}

#[test]
fn address_ranges_match_individual_derivations_and_validate_before_caching() {
	let mut wallet = HDWallet::generate(12, None).unwrap();
	let mut reference =
		HDWallet::from_phrase(wallet.mnemonic_phrase(), None, Language::English).unwrap();
	assert!(wallet.derive_addresses(3, HARDENED - 1, 2).is_err());
	assert!(wallet.derive_addresses(HARDENED, 0, 1).is_err());
	assert!(wallet.derive_addresses(3, 7, 0).unwrap().is_empty());
	assert!(wallet.accounts.is_empty());
	// A cached address in the middle must not change the parent branch.
	wallet.derive_path(DerivationPath::new_neo(3, 8).unwrap()).unwrap();
	let batch = wallet.derive_addresses(3, 7, 4).unwrap();
	assert_eq!(wallet.accounts.len(), 4);
	for (i, actual) in batch.iter().enumerate() {
		let path = format!("m/44'/888'/3'/0/{}", 7 + i);
		assert_eq!(actual.get_address(), reference.derive_account(&path).unwrap().get_address());
	}
	let last = wallet.derive_addresses(3, HARDENED - 1, 1).unwrap();
	assert_eq!(
		last[0].get_address(),
		reference.derive_account("m/44'/888'/3'/0/2147483647").unwrap().get_address()
	);
}

#[test]
fn legacy_wallet_restores_raw_indices_without_duplicate_cache_entries() {
	let data = serde_json::json!({
		"mnemonic":"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
		"passphrase":null,
		"language":"English",
		"accounts":["m/44'/888'/0'/0/2147483648","44'/888'/0'/0/0'","m/44'/888'/0'/0/4294967295"]
	});
	let mut wallet = HDWallet::import_encrypted(&data.to_string(), "").unwrap();
	assert_eq!(wallet.accounts.len(), 2);
	assert_eq!(
		wallet.derive_account("m/44'/888'/0'/0/0'").unwrap().get_address(),
		"NTeWVqxrswutVeRie2DBRkNehjHCb2gKTb"
	);
	assert_eq!(
		wallet.derive_account("m/44'/888'/0'/0/2147483647'").unwrap().get_address(),
		"Na2kraK6Qq8UzV4yRYKsGn8HuUAp3YfDXR"
	);
	assert!(wallet.derive_account("m/44'/888'/0'/0/2147483648").is_err());
	assert_eq!(wallet.accounts.len(), 2);
}

#[test]
fn test_hd_wallet_generation() {
	let wallet = HDWallet::generate(12, None);
	assert!(wallet.is_ok());

	let wallet = wallet.unwrap();
	let phrase = wallet.mnemonic_phrase();
	assert_eq!(phrase.split_whitespace().count(), 12);
}

#[test]
fn test_hd_wallet_from_phrase() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
	let wallet = HDWallet::from_phrase(phrase, None, Language::English);
	assert!(wallet.is_ok());
}

#[test]
fn test_account_derivation() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
	let mut wallet = HDWallet::from_phrase(phrase, None, Language::English).unwrap();

	let account1 = wallet.derive_account("m/44'/888'/0'/0/0");
	assert!(account1.is_ok());

	let account2 = wallet.derive_account("m/44'/888'/0'/0/1");
	assert!(account2.is_ok());

	// Verify different accounts have different addresses
	let addr1 = account1.unwrap().get_address();
	let addr2 = account2.unwrap().get_address();
	assert_ne!(addr1, addr2);
}

#[test]
fn test_builder() {
	let wallet = HDWalletBuilder::new()
		.word_count(24)
		.passphrase("test")
		.language(Language::English)
		.build();

	assert!(wallet.is_ok());
}

#[test]
fn test_export_import_encrypted_roundtrip() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
	let mut wallet = HDWallet::from_phrase(phrase, None, Language::English).unwrap();

	wallet.derive_account("m/44'/888'/0'/0/0").unwrap();
	wallet.derive_account("m/44'/888'/0'/0/1").unwrap();

	let password = "correct horse battery staple";
	let exported = wallet.export_encrypted(password).unwrap();
	let exported_json: serde_json::Value = serde_json::from_str(&exported).unwrap();
	assert_eq!(exported_json.get("version").and_then(|v| v.as_u64()), Some(2));
	assert!(exported_json.get("nonce").and_then(|v| v.as_str()).is_some());
	assert!(exported_json.get("tag").and_then(|v| v.as_str()).is_some());
	let imported = HDWallet::import_encrypted(&exported, password).unwrap();

	assert_eq!(imported.mnemonic_phrase(), phrase);
	assert_eq!(imported.accounts.len(), 2);
	assert!(imported.accounts.contains_key(&DerivationPath::new_neo(0, 0).unwrap()));
	assert!(imported.accounts.contains_key(&DerivationPath::new_neo(0, 1).unwrap()));
}

#[test]
fn test_export_import_preserves_bip39_passphrase() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
	let passphrase = "bip39 passphrase";
	let path = "m/44'/888'/0'/0/0";
	let mut wallet = HDWallet::from_phrase(phrase, Some(passphrase), Language::English).unwrap();
	let original_address = wallet.derive_account(path).unwrap().get_address();

	let exported = wallet.export_encrypted("wallet password").unwrap();
	let mut imported = HDWallet::import_encrypted(&exported, "wallet password").unwrap();
	let imported_address = imported.derive_account(path).unwrap().get_address();

	assert_eq!(imported_address, original_address);
}

#[test]
fn test_import_encrypted_rejects_tampered_ciphertext() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
	let wallet = HDWallet::from_phrase(phrase, None, Language::English).unwrap();
	let exported = wallet.export_encrypted("wallet password").unwrap();
	let mut json: serde_json::Value = serde_json::from_str(&exported).unwrap();
	let ciphertext = json.get_mut("ciphertext").unwrap().as_str().unwrap().to_string();
	let replacement = if ciphertext.ends_with('A') { "B" } else { "A" };
	let last = ciphertext.len() - 1;
	json["ciphertext"] =
		serde_json::Value::String(format!("{}{}", &ciphertext[..last], replacement));

	let tampered = serde_json::to_string(&json).unwrap();
	let err = HDWallet::import_encrypted(&tampered, "wallet password").unwrap_err();
	assert!(format!("{err}").contains("authentication failed"));
}

#[test]
fn test_slip0010_nist256p1_derivation_vector() {
	let seed = hex::decode("000102030405060708090a0b0c0d0e0f").unwrap();
	let master = ExtendedPrivateKey::from_seed(&seed).unwrap();
	assert_eq!(
		hex::encode(&master.key),
		"612091aaa12e22dd2abef664f8a01a82cae99ad7441b7ef8110424915c268bc2"
	);
	assert_eq!(
		hex::encode(&master.chain_code),
		"beeb672fe4621673f722f38529c07392fecaa61015c80c34f29ce8b41b3cb6ea"
	);

	let child0 = master.derive_child(0x80000000).unwrap();
	assert_eq!(
		hex::encode(&child0.key),
		"6939694369114c67917a182c59ddb8cafc3004e63ca5d3b84403ba8613debc0c"
	);
	assert_eq!(
		hex::encode(&child0.chain_code),
		"3460cea53e6a6bb5fb391eeef3237ffd8724bf0a40e94943c98b83825342ee11"
	);
}
