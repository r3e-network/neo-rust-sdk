//! Public derivation vectors, index boundaries and repeated derivation checks.

use bip39::Language;
use neo3::sdk::hd_wallet::{DerivationPath, HDWallet};

/// Test sequential derivation from 0 to N (regression test)
#[test]
fn test_sequential_derivation_paths() {
	let mut wallet = generate_test_wallet();

	let mut derived_addresses = std::collections::HashSet::new();
	for i in 0..1000u32 {
		let path = format!("m/44'/888'/0'/0/{i}");
		let account = wallet.derive_account(&path).unwrap();
		let address = account.get_address();
		assert!(!address.is_empty());
		assert!(derived_addresses.insert(address), "repeated address at {path}");
	}
}

#[test]
fn test_derivation_index_boundaries() {
	let mut wallet = generate_test_wallet();
	// Public addresses recorded with the previous SDK using the test mnemonic.
	for (path, address) in [
		("m/44'/888'/0'/0/0", "NR7A6vgZ1zxYENG37uMA5ag2vgqfeHc3L2"),
		("m/44'/888'/0'/0/2147483647", "NLr6L6YJ3Ub8LMHMZbQ9xYzftGsp6dMiWk"),
		("m/44'/888'/0'/0/0'", "NTeWVqxrswutVeRie2DBRkNehjHCb2gKTb"),
		("m/44'/888'/0'/0/2147483647'", "Na2kraK6Qq8UzV4yRYKsGn8HuUAp3YfDXR"),
		("m/44'/888'/2147483647'/0/0", "NbKdiV55QRjymwy58Yj2H6BtgJu6pnV5mp"),
	] {
		assert_eq!(wallet.derive_account(path).unwrap().get_address(), address);
		assert_eq!(path.parse::<DerivationPath>().unwrap().to_string(), path);
	}
	assert!(DerivationPath::new_neo(0, 1 << 31).is_err());
	assert!(DerivationPath::new_neo(1 << 31, 0).is_err());
	assert_eq!(
		DerivationPath::new_neo(0x7fff_ffff, 0x7fff_ffff).unwrap().to_string(),
		"m/44'/888'/2147483647'/0/2147483647"
	);
}

#[test]
fn test_overflow_prevention_in_derivations() {
	let mut wallet = generate_test_wallet();
	for index in ["2147483648", "2147483648'", "4294967294", "4294967295", "4294967296"] {
		let path = format!("m/44'/888'/0'/0/{index}");
		assert!(wallet.derive_account(&path).is_err(), "{path}");
	}
}

#[test]
fn test_negative_index_handling() {
	let mut wallet = generate_test_wallet();
	for path in
		["m/44'/888'/0'/0/-1", "m/44'/888'/0'/0/+1", "m/m/44'/888'/0'/0/0", "m/44'/888'/0'//1"]
	{
		assert!(wallet.derive_account(path).is_err(), "{path}");
	}
}

/// Test batch derivation performance and safety
#[test]
fn test_large_batch_derivation() {
	let mut wallet = generate_test_wallet();

	const BATCH_SIZE: usize = 10000;

	for i in 0..BATCH_SIZE {
		let path = format!("m/44'/888'/0'/0/{i}");
		assert!(wallet.derive_account(&path).is_ok(), "failed at {path}");
	}
}

/// Test consistency across multiple wallet instances
#[test]
fn test_wallet_consistency_across_instances() {
	let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

	// Create multiple wallet instances from same seed
	let mut wallet1 = HDWallet::from_phrase(phrase, None, Language::English).unwrap();
	let mut wallet2 = HDWallet::from_phrase(phrase, None, Language::English).unwrap();

	// Same path should yield same results
	let common_path = "m/44'/888'/0'/0/5";

	let addr1 = wallet1.derive_account(common_path).unwrap();
	let addr2 = wallet2.derive_account(common_path).unwrap();

	// Compare addresses
	assert_eq!(
		addr1.get_address(),
		addr2.get_address(),
		"Same mnemonic + path must produce identical address"
	);
}

/// Test derivation path parsing and validation
#[test]
fn test_derivation_path_parsing_edge_cases() {
	let test_cases = vec![
		("m/44'/888'/0'/0/0", true),   // Standard path
		("m/44'/888'/0'/0/0/", false), // Trailing slash
		("M/44'/888'/0'/0/0", false),  // Uppercase M
		("44'/888'/0'/0/0", true),     // Without 'm' prefix
		("", false),                   // Empty string
		("invalid", false),            // Invalid format
	];

	for (path_str, should_succeed) in test_cases {
		let result = DerivationPath::from_string(path_str);

		match result {
			Ok(_) => assert!(should_succeed, "Path '{}' should succeed", path_str),
			Err(_) => assert!(!should_succeed, "Path '{}' should fail", path_str),
		}
	}
}

/// Generate a test wallet with fixed mnemonic for reproducibility
fn generate_test_wallet() -> HDWallet {
	HDWallet::from_phrase(
		"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
		None,
		Language::English,
	)
	.expect("Failed to create test wallet")
}
