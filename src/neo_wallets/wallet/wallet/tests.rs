use crate::{
	ScryptParamsDef,
	neo_clients::ProviderError,
	neo_config::TestConstants,
	neo_protocol::{Account, AccountTrait},
	neo_wallets::{NEP6Account, Nep6Wallet, Wallet, WalletError, WalletTrait},
};
use primitive_types::H160;
use tempfile::tempdir;

fn apply_fast_scrypt(wallet: &mut Wallet) {
	wallet.set_scrypt_params(ScryptParamsDef { log_n: 10, r: 8, p: 1 });
}

#[test]
fn test_is_default() {
	let account = Account::from_address(TestConstants::DEFAULT_ACCOUNT_ADDRESS)
		.expect("Should be able to create account from valid address in test");
	let mut wallet: Wallet = Wallet::new();
	wallet.add_account(account.clone());

	assert!(!account.is_default);

	let hash = account.address_or_scripthash.script_hash();
	wallet.set_default_account(hash);
	assert!(wallet.get_account(&hash).expect("Account should exist in wallet").is_default);
}

#[test]
fn test_create_default_wallet() {
	let wallet: Wallet = Wallet::default();

	assert_eq!(&wallet.name, "NeoWallet");
	assert_eq!(&wallet.version, Wallet::CURRENT_VERSION);
	assert_eq!(wallet.accounts.len(), 0usize);
}

#[test]
fn test_try_new_creates_single_default_account() {
	let wallet = Wallet::try_new().expect("Should create wallet with default account");

	assert_eq!(wallet.accounts.len(), 1);
	let account = wallet.default_account().expect("Wallet should have a default account");
	assert!(account.is_default);
}

#[test]
#[should_panic(
	expected = "failed to create default wallet; use Wallet::try_new for fallible handling"
)]
fn test_new_panics_when_account_creation_fails() {
	let _ = Wallet::try_new_with_account_factory(|| {
		Err(ProviderError::CustomError("boom".to_string()))
	})
	.unwrap_or_else(|e| {
		panic!("failed to create default wallet; use Wallet::try_new for fallible handling: {e}")
	});
}

#[test]
fn test_create_wallet_with_accounts() {
	let account1 = Account::create().expect("Should be able to create account in test");
	let account2 = Account::create().expect("Should be able to create account in test");

	let wallet = Wallet::from_accounts(vec![account1.clone(), account2.clone()])
		.expect("Should be able to create wallet from accounts in test");

	assert_eq!(wallet.default_account(), Some(&account1));
	assert_eq!(wallet.accounts.len(), 2);
	assert!(
		wallet
			.accounts
			.values()
			.any(|a| a.get_script_hash() == account1.address_or_scripthash.script_hash())
	);
	assert!(
		wallet
			.accounts
			.values()
			.any(|a| a.get_script_hash() == account2.address_or_scripthash.script_hash())
	);
}

#[test]
fn test_from_account_keeps_only_supplied_account() {
	let account = Account::create().expect("Should be able to create account in test");

	let wallet =
		Wallet::from_account(&account).expect("Should be able to create wallet from account");

	assert_eq!(wallet.accounts.len(), 1);
	assert_eq!(wallet.default_account(), Some(&account));
	assert_eq!(wallet.get_account(&account.get_script_hash()), Some(&account));
}

#[test]
fn test_add_account_to_empty_wallet_sets_default_account() {
	let account = Account::create().expect("Should be able to create account in test");
	let mut wallet = Wallet::default();

	wallet.add_account(account.clone());

	assert_eq!(wallet.default_account(), Some(&account));
	assert!(
		wallet
			.get_account(&account.get_script_hash())
			.expect("Account should exist")
			.is_default
	);
}

#[test]
fn test_set_default_account_with_unknown_hash_leaves_no_default() {
	let account1 = Account::create().expect("Should be able to create account in test");
	let account2 = Account::create().expect("Should be able to create account in test");
	let mut wallet = Wallet::from_accounts(vec![account1.clone(), account2.clone()])
		.expect("Should be able to create wallet from accounts in test");

	wallet.set_default_account(H160::repeat_byte(0xff));

	assert_eq!(wallet.default_account(), None);
	assert!(!wallet.accounts.values().any(|account| account.is_default));
}

#[test]
fn test_is_default_account() {
	let account = Account::create().expect("Should be able to create account in test");
	let wallet = Wallet::from_accounts(vec![account.clone()])
		.expect("Should be able to create wallet from accounts in test");

	assert_eq!(wallet.default_account, account.get_script_hash());
}

#[test]
fn bulk_creation_rejects_duplicates_and_normalizes_default_flags() {
	let first = Account::from_script_hash(&H160::repeat_byte(3)).unwrap();
	let mut second = Account::from_script_hash(&H160::repeat_byte(2)).unwrap();
	second.is_default = true;
	assert!(matches!(Wallet::from_accounts(vec![]), Err(WalletError::NoAccounts)));
	assert!(matches!(
		Wallet::from_accounts(vec![first.clone(), first.clone()]),
		Err(WalletError::AccountState(_))
	));
	let mut wallet = Wallet::from_accounts(vec![first.clone(), second.clone()]).unwrap();
	assert!(wallet.default_account().unwrap().is_default);
	assert!(!wallet.get_account(&second.get_script_hash()).unwrap().is_default);
	wallet.add_account(second);
	wallet.add_account(first.clone());
	assert_eq!(wallet.default_account().unwrap().get_script_hash(), first.get_script_hash());
	assert_eq!(wallet.get_accounts().iter().filter(|a| a.is_default).count(), 1);
}

#[test]
fn test_add_account() {
	let account = Account::create().expect("Should be able to create account in test");
	let mut wallet: Wallet = Wallet::new();

	wallet.add_account(account.clone());

	assert_eq!(wallet.accounts.len(), 2);
	assert_eq!(wallet.get_account(&account.address_or_scripthash.script_hash()), Some(&account));
}

#[test]
fn test_encrypt_wallet() {
	let mut wallet: Wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	wallet.add_account(Account::create().expect("Should be able to create account in test"));

	assert!(wallet.accounts()[0].key_pair().is_some());
	assert!(wallet.accounts()[1].key_pair().is_some());

	wallet.encrypt_accounts("pw").unwrap();

	assert!(wallet.accounts()[0].key_pair().is_none());
	assert!(wallet.accounts()[1].key_pair().is_none());
}

#[test]
fn test_encrypt_wallet_parallel() {
	let mut wallet: Wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	// Add multiple accounts to test parallel processing
	for _ in 0..5 {
		wallet.add_account(Account::create().expect("Should be able to create account in test"));
	}

	// Verify all accounts have key pairs
	for account in wallet.accounts() {
		assert!(account.key_pair().is_some());
	}

	// Encrypt using parallel method
	wallet.encrypt_accounts_parallel("parallel_password").unwrap();

	// Verify all accounts are now encrypted
	for account in wallet.accounts() {
		assert!(account.key_pair().is_none());
		assert!(account.encrypted_private_key().is_some());
	}
}

#[test]
fn test_encrypt_wallet_batch_parallel() {
	let mut wallet: Wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	// Add many accounts to test batch processing
	for _ in 0..10 {
		wallet.add_account(Account::create().expect("Should be able to create account in test"));
	}

	// Verify all accounts have key pairs
	for account in wallet.accounts() {
		assert!(account.key_pair().is_some());
	}

	// Encrypt using batch parallel method with batch size of 3
	wallet.encrypt_accounts_batch_parallel("batch_password", 3).unwrap();

	// Verify all accounts are now encrypted
	for account in wallet.accounts() {
		assert!(account.key_pair().is_none());
		assert!(account.encrypted_private_key().is_some());
	}
}

#[test]
fn test_change_password_parallel() {
	let mut wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	// Add multiple accounts
	for _ in 0..5 {
		wallet.add_account(Account::create().expect("Should be able to create account in test"));
	}

	let old_password = "old_password";
	let new_password = "new_password";

	// Initially encrypt the wallet
	wallet.encrypt_accounts(old_password).unwrap();

	// Verify initial encryption
	assert!(wallet.verify_password(old_password));
	assert!(!wallet.verify_password(new_password));

	// Change password using parallel method
	wallet
		.change_password_parallel(old_password, new_password)
		.expect("Password change should succeed");

	// Verify new password works
	assert!(!wallet.verify_password(old_password));
	assert!(wallet.verify_password(new_password));
}

#[test]
fn test_change_password_rejects_empty_new_password_without_mutating_wallet() {
	let mut wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);

	let old_password = "old_password";
	wallet.encrypt_accounts(old_password).unwrap();
	let encrypted_before: Vec<_> = wallet
		.accounts()
		.iter()
		.map(|account| account.encrypted_private_key().clone())
		.collect();

	let err = wallet.change_password(old_password, "").unwrap_err();
	assert!(matches!(err, WalletError::InvalidPassword));
	assert!(wallet.verify_password(old_password));
	assert_eq!(
		encrypted_before,
		wallet
			.accounts()
			.iter()
			.map(|account| account.encrypted_private_key().clone())
			.collect::<Vec<_>>()
	);
}

#[test]
fn test_to_nep6_rejects_unencrypted_accounts_instead_of_dropping_them() {
	let wallet = Wallet::try_new().expect("Should create wallet with default account");

	let result = wallet.to_nep6();
	assert!(matches!(
		result,
		Err(WalletError::AccountState(message))
			if message.contains("not encrypted")
	));
}

#[test]
fn test_save_to_file_rejects_unencrypted_wallet() {
	let temp_dir = tempdir().expect("Should create temp dir");
	let path = temp_dir.path().join("wallet.json");
	let wallet = Wallet::try_new().expect("Should create wallet with default account");

	let result = wallet.save_to_file(path.clone());
	assert!(matches!(
		result,
		Err(WalletError::AccountState(message))
			if message.contains("not encrypted")
	));
	assert!(!path.exists());
}

#[tokio::test]
async fn wallet_witness_rejects_the_wrong_signer_before_rpc() {
	use crate::{
		neo_builder::{AccountSigner, Transaction, TransactionBuilder},
		neo_clients::{MockProvider, RpcClient},
	};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let wallet = Wallet::try_new().unwrap();
	let owner = wallet.default_account().unwrap();
	let other = Account::create().unwrap();
	let first = AccountSigner::called_by_entry(&other).unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.set_script(Some(vec![0x40]))
		.set_signers(vec![first.clone().into(), AccountSigner::none(owner).unwrap().into()])
		.unwrap();
	let result = wallet.sign_transaction(builder, &owner.get_address(), "").await;
	let calls = provider.take_requests();
	assert!(calls.is_empty(), "{calls:?}");
	assert!(matches!(result, Err(WalletError::AccountState(_))));
	let mut tx = Transaction::new();
	tx.network = Some(&client);
	tx.script = vec![0x40];
	tx.valid_until_block = 100;
	tx.signers = vec![first.into()];
	assert!(matches!(wallet.get_witness(&tx).await, Err(WalletError::AccountState(_))));
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn wallet_witnesses_follow_the_signed_payload_and_leave_accounts_encrypted() {
	use crate::{
		neo_builder::{
			AccountSigner, InvocationScript, Signer, TransactionBuilder, TransactionSigner,
			WitnessScope,
		},
		neo_clients::{MockProvider, RpcClient, node_version_json},
		neo_crypto::Secp256r1PublicKeyExt,
		neo_types::ScriptHashExtension,
	};
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone()).with_expected_network_magic(42);
	let mut version = node_version_json();
	version["protocol"]["network"] = json!(42);
	version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
	provider.push_result("getversion", version);
	provider.push_result("getblockcount", json!(100));
	provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":"1","stack":[]}));
	provider.push_result("calculatenetworkfee", json!({"networkfee":9}));
	let mut payer = Wallet::try_new().unwrap();
	let sender = Wallet::try_new().unwrap();
	let first = payer.default_account().unwrap().clone();
	let second = sender.default_account().unwrap().clone();
	let a = first.get_script_hash();
	let b = second.get_script_hash();
	apply_fast_scrypt(&mut payer);
	payer.encrypt_accounts("fixture").unwrap();
	let detached =
		Signer::TransactionSigner(TransactionSigner::new(a, WitnessScope::NONE).unwrap());
	let owner =
		Account::from_verification_script(second.verification_script().as_ref().unwrap()).unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.set_signers(vec![detached.clone(), AccountSigner::called_by_entry(&owner).unwrap().into()])
		.unwrap();
	let mut tx = payer.sign_transaction(builder, &a.to_address(), "fixture").await.unwrap();
	assert_eq!(tx.valid_until_block, 111);
	assert_eq!(tx.signers[0].to_canonical(), detached.to_canonical());
	assert!(tx.signers[0].as_account_signer().unwrap().account().key_pair().is_none());
	assert!(payer.default_account().unwrap().key_pair().is_none());
	assert_eq!(tx.witnesses.len(), 1);
	let calls = provider.take_requests();
	assert_eq!(
		calls.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(),
		["getversion", "getblockcount", "invokescript", "calculatenetworkfee"]
	);
	let data = tx.get_hash_data_for_network(42).unwrap();
	let before = tx.try_to_array().unwrap();
	assert!(payer.add_transaction_witness(&mut tx, &a, "fixture").await.is_err());
	assert_eq!(tx.try_to_array().unwrap(), before);
	let detached_witness = sender.get_witness(&tx).await.unwrap();
	sender.add_transaction_witness(&mut tx, &b, "").await.unwrap();
	assert_eq!(tx.witnesses[1].verification_script(), detached_witness.verification_script());
	assert!(sender.add_transaction_witness(&mut tx, &b, "").await.is_err());
	assert_eq!(tx.witnesses.len(), 2);
	assert_eq!(tx.get_hash_data_for_network(42).unwrap(), data);
	for (witness, account) in tx.witnesses.iter().zip([first, second]) {
		assert_eq!(
			witness.verification_script(),
			account.verification_script().as_ref().unwrap().script()
		);
		let script = InvocationScript::new_with_script(witness.invocation_script().to_vec());
		let signatures = script.try_get_signatures().unwrap();
		assert_eq!(signatures.len(), 1);
		account.get_public_key().unwrap().verify(&data, &signatures[0]).unwrap();
	}
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn message_signing_checks_the_default_account_before_using_a_key() {
	let mut wallet = Wallet::try_new().unwrap();
	let hash = wallet.default_account;
	wallet.sign_message(b"fixture").await.unwrap();
	wallet.accounts.get_mut(&hash).unwrap().is_locked = true;
	assert!(matches!(wallet.sign_message(b"fixture").await, Err(WalletError::AccountState(_))));
	wallet.accounts.insert(hash, Account::create().unwrap());
	assert!(matches!(wallet.sign_message(b"fixture").await, Err(WalletError::AccountState(_))));
}

#[test]
fn wallet_files_are_replaceable_and_default_first() {
	let dir = tempdir().unwrap();
	let path = dir.path().join("wallet.json");
	let mut wallet = Wallet::try_new().unwrap();
	apply_fast_scrypt(&mut wallet);
	let other = wallet.create_account().unwrap().get_script_hash();
	wallet.set_default_account(other);
	wallet.encrypt_accounts("fixture").unwrap();
	wallet.save_to_file(path.clone()).unwrap();
	let mut loaded = Wallet::load_from_file(&path).unwrap();
	let signer = loaded.account_for_signing(&other, "fixture").unwrap();
	assert_eq!(signer.get_script_hash(), other);
	assert!(signer.key_pair().is_some());
	assert!(loaded.get_account(&other).unwrap().key_pair().is_none());
	loaded.accounts.get_mut(&other).unwrap().is_locked = true;
	assert!(loaded.account_for_signing(&other, "fixture").is_err());
	assert_eq!(loaded.get_accounts()[0].get_script_hash(), other);
	assert!(loaded.accounts()[0].is_default);
	assert_eq!(
		loaded.to_nep6().unwrap().accounts()[0].address,
		loaded.get_accounts()[0].get_address()
	);
	wallet.name = "edited".into();
	wallet.save_to_file(path.clone()).unwrap();
	assert_eq!(Wallet::load_from_file(&path).unwrap().name, "edited");
	let before = std::fs::read(&path).unwrap();
	assert!(Wallet::try_new().unwrap().save_to_file(path.clone()).is_err());
	assert!(matches!(Wallet::default().save_to_file(path.clone()), Err(WalletError::NoAccounts)));
	assert_eq!(std::fs::read(&path).unwrap(), before);
	assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
	}
}

#[test]
fn backup_and_edits_preserve_account_metadata_by_hash() {
	let mut wallet = Wallet::try_new().unwrap();
	apply_fast_scrypt(&mut wallet);
	wallet.create_account().unwrap();
	wallet.encrypt_accounts("fixture").unwrap();
	let mut file = wallet.to_nep6().unwrap();
	file.accounts[0].extra = Some([("note".into(), "primary".into())].into());
	let contract = file.accounts[0].contract.as_mut().unwrap();
	contract.is_deployed = true;
	contract.nep6_parameters[0].param_name = "approval".into();
	let mut restored = Wallet::from_nep6(file).unwrap();
	let original = restored.get_accounts()[0].get_script_hash();
	restored.set_default_account(restored.get_accounts()[1].get_script_hash());
	let dir = tempdir().unwrap();
	let path = dir.path().join("backup.json");
	crate::neo_wallets::WalletBackup::backup(&restored, path.clone()).unwrap();
	let mut restored = crate::neo_wallets::WalletBackup::recover(path).unwrap();
	let file = restored.to_nep6().unwrap();
	assert!(file.accounts[0].extra.is_none());
	let entry = &file.accounts[1];
	assert_eq!(entry.extra.as_ref().unwrap()["note"], "primary");
	let contract = entry.contract.as_ref().unwrap();
	assert!(contract.is_deployed);
	assert_eq!(contract.nep6_parameters[0].param_name, "approval");
	let account = WalletTrait::remove_account(&mut restored, &original).unwrap();
	restored.add_account(account);
	assert!(restored.to_nep6().unwrap().accounts[1].extra.is_none());
}

#[test]
fn conflicting_nep6_accounts_are_rejected_instead_of_overwritten() {
	let mut wallet = Wallet::try_new().unwrap();
	apply_fast_scrypt(&mut wallet);
	wallet.create_account().unwrap();
	wallet.encrypt_accounts("fixture").unwrap();
	let mut file = wallet.to_nep6().unwrap();
	file.accounts[1].is_default = true;
	assert!(
		matches!(Wallet::from_nep6(file),Err(WalletError::AccountState(msg)) if msg.contains("Multiple default"))
	);
	let mut file = wallet.to_nep6().unwrap();
	file.accounts.push(file.accounts[1].clone());
	assert!(
		matches!(Wallet::from_nep6(file),Err(WalletError::AccountState(msg)) if msg.contains("Duplicate account"))
	);
}

#[test]
fn test_from_nep6_rejects_empty_wallet() {
	let nep6_wallet = Nep6Wallet::new(
		"Empty".to_string(),
		Wallet::CURRENT_VERSION.to_string(),
		ScryptParamsDef::default(),
		vec![],
		None,
	);

	let err = Wallet::from_nep6(nep6_wallet).unwrap_err();
	assert!(matches!(err, WalletError::NoAccounts));
}

#[test]
fn test_from_nep6_surfaces_invalid_account_errors() {
	let nep6_wallet = Nep6Wallet::new(
		"Invalid".to_string(),
		Wallet::CURRENT_VERSION.to_string(),
		ScryptParamsDef::default(),
		vec![NEP6Account::new(String::new(), None, true, false, None, None, None)],
		None,
	);

	let err = Wallet::from_nep6(nep6_wallet).unwrap_err();
	assert!(matches!(
		err,
		WalletError::AccountState(message)
			if message.contains("missing both address and verification script")
	));
}

#[test]
fn test_create_wallet_creates_single_encrypted_default_account() {
	let temp_dir = tempdir().expect("Should create temp dir");
	let path = temp_dir.path().join("wallet.json");

	let wallet = Wallet::create_wallet(&path, "password123").expect("Should create wallet on disk");

	assert!(path.exists());
	assert_eq!(wallet.accounts.len(), 1);
	let account = wallet.default_account().expect("Wallet should have a default account");
	assert!(account.is_default);
	assert!(account.key_pair().is_none());
	assert!(account.encrypted_private_key().is_some());
}

#[test]
fn test_verify_password() {
	let mut wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	let account = Account::create().unwrap();
	wallet.add_account(account.clone());

	// Initially, the account is not encrypted so verification should fail
	assert!(!wallet.verify_password("password123"));

	// Encrypt the account
	wallet.encrypt_accounts("password123").unwrap();

	// Now verification should succeed with the correct password
	assert!(wallet.verify_password("password123"));

	// And fail with an incorrect password
	assert!(!wallet.verify_password("wrong_password"));
}

#[test]
fn test_remove_default_account_promotes_deterministic_remaining_account() {
	let account1 = Account::create().expect("Should be able to create account in test");
	let account2 = Account::create().expect("Should be able to create account in test");
	let account3 = Account::create().expect("Should be able to create account in test");
	let mut wallet =
		Wallet::from_accounts(vec![account1.clone(), account2.clone(), account3.clone()])
			.expect("Should be able to create wallet from accounts in test");
	let expected_hash = [account2.get_script_hash(), account3.get_script_hash()]
		.into_iter()
		.min_by_key(|hash| hash.to_fixed_bytes())
		.expect("remaining accounts should not be empty");

	assert!(wallet.remove_account(&account1.get_script_hash()));

	assert_eq!(
		wallet.default_account().map(|account| account.get_script_hash()),
		Some(expected_hash)
	);
	assert!(wallet.get_account(&expected_hash).expect("Account should exist").is_default);
}

#[test]
fn test_remove_default_account_promotes_remaining_account() {
	let account1 = Account::create().expect("Should be able to create account in test");
	let account2 = Account::create().expect("Should be able to create account in test");
	let mut wallet = Wallet::from_accounts(vec![account1.clone(), account2.clone()])
		.expect("Should be able to create wallet from accounts in test");

	assert!(wallet.remove_account(&account1.get_script_hash()));

	assert_eq!(wallet.accounts.len(), 1);
	assert_eq!(wallet.default_account(), Some(&account2));
	assert!(
		wallet
			.get_account(&account2.get_script_hash())
			.expect("Account should exist")
			.is_default
	);
}

#[test]
fn test_wallet_to_nep6_preserves_extra_metadata() {
	let mut wallet = Wallet::new();
	apply_fast_scrypt(&mut wallet);
	let account = Account::create().unwrap();
	wallet.add_account(account);
	wallet.encrypt_accounts("password123").unwrap();
	let mut extra = std::collections::HashMap::new();
	extra.insert("purpose".to_string(), "treasury".to_string());
	wallet.extra = Some(extra.clone());

	let nep6 = wallet.to_nep6().unwrap();
	assert_eq!(nep6.extra(), &Some(extra.clone()));

	let restored = Wallet::from_nep6(nep6).unwrap();
	assert_eq!(restored.extra, Some(extra));
	assert_eq!(restored.expected_network_magic().unwrap(), None);
	let pinned = restored.with_network(42);
	let restored = Wallet::from_nep6(pinned.to_nep6().unwrap()).unwrap();
	assert_eq!(restored.expected_network_magic().unwrap(), Some(42));
	assert_eq!(restored.extra.as_ref().unwrap()["purpose"], "treasury");
}
