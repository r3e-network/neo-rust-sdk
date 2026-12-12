#[cfg(test)]
mod tests {
	#![allow(
		unused_imports,
		unused_mut,
		unused_variables,
		unused_must_use,
		non_snake_case,
		clippy::needless_borrow,
		clippy::get_first,
		clippy::explicit_auto_deref,
		clippy::useless_format,
		clippy::useless_conversion,
		clippy::unnecessary_operation
	)]

	use crate::{
		ContractParameter, ContractParameterExt, InvocationResult, StackValueExt,
		builder::{
			AccountSigner, BuilderError, Conflicts, ContractSigner, ScriptBuilder,
			ScriptBuilderExt, Signer, TransactionAttribute, TransactionAttributeExt,
			TransactionBuilder, TransactionError, Witness, WitnessExt, init_logger,
		},
		config::{NeoConstants, TestConstants},
		crypto::{KeyPair, KeyPairExt, Secp256r1PrivateKey},
		neo_builder::{GAS_TOKEN_HASH, OracleResponse, OracleResponseCode},
		neo_clients::{APITrait, MockClient, MockProvider, RpcClient, node_version_json},
		neo_crypto::utils::ToHexString,
		neo_protocol::{
			Account, AccountTrait, ApplicationLog, NeoProtocol, NeoVersion, RawTransaction,
		},
		neo_types::ScriptHashExtension,
	};
	use lazy_static::lazy_static;
	use neo3::{
		builder::VerificationScript,
		config::{NEOCONFIG, NeoConfig},
	};
	use neo3_primitives::UInt256;
	use neo3_rpc_client::models::RpcApplicationLog;
	use num_bigint::BigInt;
	use primitive_types::{H160, H256};
	use serde_json::json;
	use std::{default, ops::Deref, str::FromStr, sync::Arc};
	use tokio::sync::{Mutex, OnceCell};
	use tracing::debug;
	use tracing::info;

	/// Builds a canonical `Conflicts` attribute payload from a 0x-prefixed hash.
	fn conflicts_hash(hash: &str) -> Conflicts {
		Conflicts::new(UInt256::parse(hash).unwrap())
	}

	/// Parses a 0x-prefixed hash for `Conflicts` hash comparisons.
	fn uint256_hash(hash: &str) -> UInt256 {
		UInt256::parse(hash).unwrap()
	}

	lazy_static! {
		pub static ref ACCOUNT1: Account = Account::from_key_pair(
			KeyPair::from_private_key(
				&hex::decode("e6e919577dd7b8e97805151c05ae07ff4f752654d6d8797597aca989c02c4cb3")
					.expect("Test private key 1 should be valid hex")
			)
			.expect("Test private key 1 should be valid bytes for Secp256r1PrivateKey"),
			None,
			None
		)
		.expect("Failed to create ACCOUNT1 from valid key pair");
		pub static ref ACCOUNT2: Account = Account::from_key_pair(
			KeyPair::from_private_key(
				&hex::decode("b4b2b579cac270125259f08a5f414e9235817e7637b9a66cfeb3b77d90c8e7f9")
					.expect("Test private key 2 should be valid hex")
			)
			.expect("Test private key 2 should be valid bytes for Secp256r1PrivateKey"),
			None,
			None
		)
		.expect("Failed to create ACCOUNT2 from valid key pair");
	}

	static CLIENT: OnceCell<RpcClient<MockProvider>> = OnceCell::const_new();

	#[tokio::test]
	async fn test_build_transaction_with_correct_nonce() {
		let mut nonce = 1;
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_necessary_mock.json",
				)
				.await;
			mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		// let client = CLIENT.get_or_init(|| async { mock_provider.into_client() }).await;
		let mut transaction_builder = TransactionBuilder::with_client(&client);
		let mut tx = transaction_builder
			.valid_until_block(1)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.nonce(nonce)
			.unwrap()
			.get_unsigned_tx()
			.await
			.unwrap();

		assert_eq!(*tx.nonce(), nonce);

		nonce = 0;
		transaction_builder = TransactionBuilder::with_client(&client);
		tx = transaction_builder
			.valid_until_block(1)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.nonce(nonce)
			.unwrap()
			.get_unsigned_tx()
			.await
			.unwrap();
		assert_eq!(*tx.nonce(), nonce);

		nonce = u32::MAX;
		transaction_builder = TransactionBuilder::with_client(&client);
		tx = transaction_builder
			.valid_until_block(1)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.nonce(nonce)
			.unwrap()
			.get_unsigned_tx()
			.await
			.unwrap();
		info!("{:?}", tx);
		assert_eq!(*tx.nonce(), nonce);
	}

	#[tokio::test]
	async fn test_build_transaction_automatically_set_nonce() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_necessary_mock.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		// let client = CLIENT.get_or_init(|| async { mock_provider.into_client() }).await;
		let mut transaction_builder = TransactionBuilder::with_client(&client);
		let mut tx = transaction_builder
			.valid_until_block(1)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.get_unsigned_tx()
			.await
			.unwrap();
		// Nonce is auto-generated as a random u32 for replay protection
		assert_ne!(*tx.nonce(), 0);
	}

	#[tokio::test]
	async fn test_build_transaction_fail_building_tx_without_signer() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		// let client = CLIENT.get_or_init(|| async { mock_provider.into_client() }).await;
		let mut transaction_builder = TransactionBuilder::with_client(&client);
		let mut tx = transaction_builder
			.valid_until_block(100)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.get_unsigned_tx()
			.await;
		assert_eq!(tx, Err(TransactionError::NoSigners));
	}

	#[tokio::test]
	async fn test_build_transaction_fail_adding_multiple_signers_concerning_the_same_account() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		// let client = CLIENT.get_or_init(|| async { mock_provider.into_client() }).await;
		let mut transaction_builder = TransactionBuilder::with_client(&client);
		let mut tx = transaction_builder
			.valid_until_block(100)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![
				AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into(),
				AccountSigner::global(ACCOUNT1.deref()).unwrap().into(),
			]);
		assert_eq!(
			tx,
			Err(TransactionError::TransactionConfiguration(
				"Cannot add multiple signers concerning the same account.".to_string()
			))
		);
	}

	#[tokio::test]
	async fn test_invoke_script() {
		// init_logger();
		let script = ScriptBuilder::new()
			.contract_call(
				&ScriptHashExtension::from_hex(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"symbol",
				&[],
				None,
			)
			.unwrap()
			.to_bytes();

		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let tb = TransactionBuilder::with_client(&client).set_script(Some(script));
		let response = tb.call_invoke_script().await.unwrap();
		// println!("Response: {:?}", response); // Add this line for debugging

		assert!(!response.stack.is_empty(), "Response stack is empty");

		if let Some(item) = response.stack.get(0) {
			if let Some(value) = item.as_string() {
				assert_eq!(value, "NEO", "Unexpected value in response");
			} else {
				panic!("First item in stack is not a string");
			}
		} else {
			panic!("Response stack is empty");
		}
	}

	#[tokio::test]
	async fn test_invoke_script_without_setting_script() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let tb = TransactionBuilder::with_client(&client);
		let result = tb.call_invoke_script().await;

		assert_eq!(result.unwrap_err(), TransactionError::NoScript);
		// println!("Response: {:?}", response); // Add this line for debugging
	}

	#[tokio::test]
	async fn test_build_without_setting_script() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let err = TransactionBuilder::with_client(&client)
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.get_unsigned_tx()
			.await
			.err()
			.unwrap();

		assert_eq!(err, TransactionError::NoScript);
	}

	#[tokio::test]
	async fn first_signed_transaction_prices_the_expiry_reported_by_the_node() {
		let provider = MockProvider::new();
		let mut version = node_version_json();
		version["protocol"]["network"] = json!(42);
		version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
		provider.push_result("getversion", version);
		provider.push_result("getblockcount", json!(100));
		provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":"1","stack":[]}));
		provider.push_result("calculatenetworkfee", json!({"networkfee":1234}));
		let client = RpcClient::new(provider.clone());
		let tx = TransactionBuilder::with_client(&client)
			.set_script(Some(vec![0x40]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.sign()
			.await
			.unwrap();
		assert_eq!(tx.valid_until_block, 111);
		let requests = provider.take_requests();
		assert_eq!(
			requests.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(),
			["getversion", "getblockcount", "invokescript", "calculatenetworkfee"]
		);
	}

	#[tokio::test]
	async fn single_transfer_checks_override_generic_fault_transmission() {
		let provider = MockProvider::new();
		provider.push_result("getversion", node_version_json());
		provider.push_result("getblockcount", json!(100));
		provider.push_result(
			"invokescript",
			json!({
				"state":"FAULT", "exception":"transfer test fault", "gasconsumed":"1",
				"stack":[{"type":"Boolean","value":true}]
			}),
		);
		let client = RpcClient::new(provider.clone());
		let error = TransactionBuilder::with_client(&client)
			.set_script(Some(vec![0x40]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.allow_transmission_on_fault()
			.sign_transfer()
			.await
			.unwrap_err();
		assert!(error.to_string().contains("transfer test fault"), "{error:?}");
		let calls = provider.take_requests();
		assert_eq!(
			calls.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(),
			["getversion", "getblockcount", "invokescript"]
		);
	}

	#[tokio::test]
	async fn preflight_rejects_incomplete_multi_sig_and_detached_signers() {
		use crate::builder::{TransactionSigner, WitnessScope};
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let a = KeyPair::generate().unwrap();
		let b = KeyPair::generate().unwrap();
		let mut keys = [a.public_key_ref(), b.public_key_ref()];
		let account = Account::multi_sig_from_public_keys(&mut keys, 2).unwrap();
		let builder = TransactionBuilder::with_client(&client).set_script(Some(vec![0x40]));
		let signed = (a.public_key_ref(), KeyPairExt::sign(&a, b"test").unwrap());
		let partial = builder
			.clone()
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap()
			.set_multi_sig_signatures(&account.get_script_hash(), vec![signed.clone(), signed]);
		let mixed = builder
			.set_signers(vec![
				AccountSigner::none(ACCOUNT1.deref()).unwrap().into(),
				Signer::TransactionSigner(
					TransactionSigner::new(H160::repeat_byte(4), WitnessScope::NONE).unwrap(),
				),
			])
			.unwrap();
		for tx in [partial, mixed] {
			let err = tx.sign().await.unwrap_err();
			let calls = provider.take_requests();
			assert!(calls.is_empty(), "{calls:?}");
			assert!(matches!(err, BuilderError::SignerConfiguration(_)), "{err}");
		}
	}

	#[tokio::test]
	async fn preflight_is_local_and_does_not_block_watch_only_fee_quotes() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let build = |account: &Account| {
			TransactionBuilder::with_client(&client)
				.extend_script(vec![0x40])
				.valid_until_block(100)
				.unwrap()
				.set_signers(vec![AccountSigner::called_by_entry(account).unwrap().into()])
				.unwrap()
		};
		let mut account = Account::create().unwrap();
		build(&account).validate_for_signing().unwrap();
		let watch =
			Account::from_verification_script(account.verification_script().as_ref().unwrap())
				.unwrap();
		account.verification_script = Account::create().unwrap().get_verification_script();
		let error = build(&account).validate_for_signing().unwrap_err();
		assert!(error.to_string().contains("Verification script"));
		let tx = build(&watch);
		tx.validate().unwrap();
		assert!(tx.validate_for_signing().is_err());
		assert!(provider.take_requests().is_empty());

		provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":"1","stack":[]}));
		provider.push_result("calculatenetworkfee", json!({"networkfee":100}));
		let unsigned = tx.get_unsigned_tx().await.unwrap();
		assert_eq!((unsigned.sys_fee, unsigned.net_fee), (1, 100));
		assert!(unsigned.witnesses.is_empty());
	}

	#[tokio::test]
	async fn signing_requires_local_accounts_before_node_version_queries() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let watch =
			Account::from_verification_script(ACCOUNT1.verification_script().as_ref().unwrap())
				.unwrap();
		for signer in [
			Signer::from(AccountSigner::none(&watch).unwrap()),
			Signer::from(ContractSigner::called_by_entry(
				ACCOUNT1.address_or_scripthash().script_hash(),
				&[],
			)),
		] {
			let result = TransactionBuilder::with_client(&client)
				.set_script(Some(vec![0x40]))
				.set_signers(vec![signer])
				.unwrap()
				.sign()
				.await;
			assert!(result.is_err());
			assert!(provider.take_requests().is_empty());
		}
	}

	#[tokio::test]
	async fn test_sign_transaction_with_additional_signers() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let script = vec![0x01u8, 0x02u8, 0x03u8];

		let mut transaction_builder = TransactionBuilder::with_client(&client);
		let tx = transaction_builder
			.set_script(Some(script))
			.set_signers(vec![
				AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into(),
				AccountSigner::called_by_entry(ACCOUNT2.deref()).unwrap().into(),
			])
			.unwrap()
			.valid_until_block(1000)
			.unwrap()
			.sign()
			.await
			.unwrap();

		assert_eq!(tx.witnesses().len(), 2);

		let signers = tx
			.witnesses()
			.iter()
			.map(|witness| {
				VerificationScript::from(witness.verification_script().to_vec())
					.get_public_keys()
					.unwrap()
					.first()
					.unwrap()
					.clone()
			})
			.collect::<Vec<_>>();

		assert!(
			signers.contains(&ACCOUNT1.deref().clone().key_pair.clone().unwrap().public_key_ref())
		);
		assert!(
			signers.contains(&ACCOUNT2.deref().clone().key_pair.clone().unwrap().public_key_ref())
		);
	}

	#[tokio::test]
	async fn test_send_invoke_function() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_transfer_with_fixed_sysfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(
						&H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap(),
					),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();
		let tb = tb
			.set_script(Some(script.clone()))
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		let mut tx = tb.sign().await.unwrap();
		let expected = tx.tx_id().unwrap();
		mock_provider
			.lock()
			.await
			.mock_send_raw_transaction(RawTransaction::new(expected))
			.await;
		assert_eq!(tx.send_tx().await.unwrap().hash, expected);
	}

	#[tokio::test]
	async fn test_fail_building_transaction_with_incorrect_nonce() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.valid_until_block(1)
			.unwrap()
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		// Test with 0, which should be valid
		assert!(tb.clone().nonce(0).is_ok());

		// Test with u32::MAX, which should be valid
		assert!(tb.clone().nonce(u32::MAX).is_ok());

		// Test overflow condition
		let tb = tb.nonce(u32::MAX).unwrap();
		assert!(tb.clone().nonce(u32::MAX).is_ok());

		// Reset nonce for next test
		let tb = tb.nonce(0).unwrap();

		// Test with -1 cast to u32, which is actually u32::MAX
		assert!(tb.nonce((-1i32) as u32).is_ok());
	}

	#[tokio::test]
	async fn test_fail_building_transaction_with_invalid_block_number() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		assert!(tb.valid_until_block(-1i32 as u32).is_ok());
		// assert!(tb.valid_until_block(2u32.pow(32)).is_err());
	}

	#[tokio::test]
	async fn test_override_signer() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::global(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();
		assert_eq!(
			tb.signers()[0],
			Signer::AccountSigner(AccountSigner::global(ACCOUNT1.deref()).unwrap())
		);

		let tb = tb
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT2.deref()).unwrap().into()])
			.unwrap();
		assert_eq!(
			tb.signers(),
			&[AccountSigner::called_by_entry(ACCOUNT2.deref()).unwrap().into()]
		);
	}

	#[tokio::test]
	async fn test_attributes_high_priority_error_when_multiple() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::HighPriority])
			.unwrap();

		assert_eq!(
			tb.add_attributes(vec![TransactionAttribute::HighPriority]),
			Err(TransactionError::TransactionConfiguration(
				"A transaction can only have one HighPriority attribute.".to_string(),
			))
		);
	}

	#[tokio::test]
	async fn test_attributes_not_valid_before() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::not_valid_before(200)])
			.unwrap()
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		let tx = tb.get_unsigned_tx().await.unwrap();
		let attribute = tx.attributes().get(0).unwrap();
		assert!(
			matches!(attribute, TransactionAttribute::NotValidBefore(_)),
			"The attribute type is not NotValidBefore as expected"
		);
		assert_eq!(attribute.get_height().unwrap(), &200);
	}

	#[tokio::test]
	async fn test_attributes_not_valid_before_error_when_multiple() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::not_valid_before(200)])
			.unwrap();

		assert_eq!(
			tb.add_attributes(vec![TransactionAttribute::not_valid_before(200)]),
			Err(TransactionError::TransactionConfiguration(
				"A transaction can only have one NotValidBefore attribute.".to_string(),
			))
		);
	}

	#[tokio::test]
	async fn test_attributes_conflicts() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::Conflicts(conflicts_hash(
				"0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321c",
			))])
			.unwrap()
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		let tx = tb.get_unsigned_tx().await.unwrap();
		assert_eq!(tx.attributes().len(), 1);
		let attribute = tx.attributes().get(0).unwrap();
		assert!(
			matches!(attribute, TransactionAttribute::Conflicts(_)),
			"The attribute type is not Conflicts as expected"
		);
		assert_eq!(
			attribute.get_hash().unwrap(),
			&uint256_hash("0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321c",)
		);
	}

	#[tokio::test]
	async fn test_attributes_conflicts_multiple() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::Conflicts(conflicts_hash(
				"0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321c",
			))])
			.unwrap()
			.add_attributes(vec![TransactionAttribute::Conflicts(conflicts_hash(
				"0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321d",
			))])
			.unwrap()
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		let tx = tb.get_unsigned_tx().await.unwrap();
		assert_eq!(tx.attributes().len(), 2);
		let attribute0 = tx.attributes().get(0).unwrap();

		assert!(
			matches!(attribute0, TransactionAttribute::Conflicts(_)),
			"The attribute type is not Conflicts as expected"
		);
		assert_eq!(
			attribute0.get_hash().unwrap(),
			&uint256_hash("0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321c",)
		);

		let attribute1 = tx.attributes().get(1).unwrap();
		assert!(
			matches!(attribute1, TransactionAttribute::Conflicts(_)),
			"The attribute type is not Conflicts as expected"
		);
		assert_eq!(
			attribute1.get_hash().unwrap(),
			&uint256_hash("0x8529cf7301d13cc13d85913b8367700080a6e96db045687b8db720e91e80321d",)
		);
	}

	#[tokio::test]
	async fn test_attributes_conflicts_same_exist_already() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.add_attributes(vec![TransactionAttribute::Conflicts(conflicts_hash(
				"fe26f525c17b58f63a4d106fba973ec34cc99bfe2501c9f672cc145b483e398b",
			))])
			.unwrap();

		let result = tb.add_attributes(vec![TransactionAttribute::Conflicts(conflicts_hash(
			"fe26f525c17b58f63a4d106fba973ec34cc99bfe2501c9f672cc145b483e398b",
		))]);

		assert!(matches!(result, Err(TransactionError::TransactionConfiguration(_))));
		if let Err(TransactionError::TransactionConfiguration(msg)) = result {
			assert!(msg.contains("already exists a conflicts attribute for the hash "));
			assert!(msg.contains("in this transaction"));
		}
	}

	#[tokio::test]
	async fn test_attributes_compare_not_valid_before_attributes() {
		let attr1 = TransactionAttribute::not_valid_before(147);
		let attr2 = TransactionAttribute::not_valid_before(1);
		assert_ne!(attr1, attr2);
		assert_eq!(attr1, TransactionAttribute::not_valid_before(147));
	}

	#[tokio::test]
	async fn test_fail_adding_more_than_max_attributes_to_tx_just_attributes() {
		let attrs: Vec<TransactionAttribute> = (0..=NeoConstants::MAX_TRANSACTION_ATTRIBUTES)
			.map(|_| TransactionAttribute::HighPriority)
			.collect();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		assert_eq!(
			tb.add_attributes(attrs),
			Err(TransactionError::TransactionConfiguration(format!(
				"A transaction cannot have more than {} attributes (including signers).",
				NeoConstants::MAX_TRANSACTION_ATTRIBUTES
			)))
		);
	}

	#[tokio::test]
	async fn test_fail_adding_more_than_max_attributes_to_tx_attributes_and_signers() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_signers(vec![
				AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into(),
				AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into(),
				AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into(),
			])
			.unwrap();
		let attrs: Vec<TransactionAttribute> = (0..=NeoConstants::MAX_TRANSACTION_ATTRIBUTES - 3)
			.map(|_| TransactionAttribute::HighPriority)
			.collect();
		assert_eq!(
			tb.add_attributes(attrs),
			Err(TransactionError::TransactionConfiguration(format!(
				"A transaction cannot have more than {} attributes (including signers).",
				NeoConstants::MAX_TRANSACTION_ATTRIBUTES
			)))
		);
	}

	#[tokio::test]
	async fn test_fail_adding_more_than_max_attributes_to_tx_signers() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb.add_attributes(vec![TransactionAttribute::HighPriority]).unwrap();

		let signers: Vec<Signer> = (0..NeoConstants::MAX_TRANSACTION_ATTRIBUTES)
			.map(|_| AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into())
			.collect();
		assert!(signers.len() + 1 > NeoConstants::MAX_TRANSACTION_ATTRIBUTES.try_into().unwrap());
		assert_eq!(
			tb.set_signers(signers),
			Err(TransactionError::TransactionConfiguration(format!(
				"A transaction cannot have more than {} attributes (including signers).",
				NeoConstants::MAX_TRANSACTION_ATTRIBUTES
			)))
		);
		// assert!(tb.set_signers(signers.into_iter().map(Into::into).collect()));
	}

	#[tokio::test]
	async fn test_automatic_setting_of_valid_until_block_variable() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard.mock_get_block_count(1000).await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let block_count = 1000;
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap();

		let tx = tb.get_unsigned_tx().await.unwrap();
		assert_eq!(
			*tx.valid_until_block(),
			block_count + client.max_valid_until_block_increment() - 1
		);
	}

	#[tokio::test]
	async fn test_automatic_setting_of_system_fee_and_network_fee() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		// Set the mock response before using the client
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}

		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let script = vec![1, 2, 3];
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(script.clone()))
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.valid_until_block(1000)
			.unwrap();

		let tx = tb.get_unsigned_tx().await.unwrap();
		assert_eq!(*tx.sys_fee(), 984060);
		assert_eq!(*tx.net_fee(), 1230610);
	}

	#[tokio::test]
	async fn test_fail_trying_to_sign_transaction_with_account_missing_a_private_key() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let account_without_keypair =
			Account::from_address(ACCOUNT1.get_address().as_str()).unwrap();
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account_without_keypair).unwrap().into()])
			.unwrap()
			.valid_until_block(1000)
			.unwrap();

		let result = tb.sign().await;
		assert!(result.is_err());
		assert_eq!(
			result,
			Err(BuilderError::InvalidConfiguration(format!(
				"Cannot create transaction signature because account {} does not hold a private key.",
				ACCOUNT1.get_address()
			),))
		)
	}

	#[tokio::test]
	async fn test_fail_automatically_signing_with_multi_sig_account_signer() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let multi_sig_account = Account::multi_sig_from_public_keys(
			vec![ACCOUNT1.get_public_key().unwrap()].as_mut(),
			1,
		)
		.unwrap();
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&multi_sig_account).unwrap().into()])
			.unwrap();

		let result = tb.sign().await;
		assert!(result.is_err());
		// Now multisig signing requires collected signatures; without them it fails
		assert!(matches!(result, Err(BuilderError::SignerConfiguration(_))));
		if let Err(BuilderError::SignerConfiguration(msg)) = result {
			assert!(msg.contains("requires 1 signatures but only 0"));
		}
	}

	#[tokio::test]
	async fn test_fail_with_no_signing_account() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![
				ContractSigner::called_by_entry(
					ACCOUNT1.address_or_scripthash().script_hash(),
					&*vec![],
				)
				.into(),
			])
			.unwrap();

		let result = tb.sign().await;
		assert!(result.is_err());
		assert_eq!(
			result,
			Err(BuilderError::TransactionError(Box::new(
				TransactionError::TransactionConfiguration(format!(
					"A transaction requires at least one signing account (i.e. an AccountSigner). None was provided."
				))
			)))
		);
	}

	#[tokio::test]
	async fn test_fail_signing_with_account_without_ec_keypair() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let account_without_keypair = Account::from_verification_script(
			&ACCOUNT1.clone().verification_script().clone().unwrap(),
		)
		.unwrap();
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account_without_keypair).unwrap().into()])
			.unwrap();

		let result = tb.sign().await;
		assert!(result.is_err());
		assert!(result.unwrap_err().to_string().contains(" does not hold a private key."));
	}

	#[tokio::test]
	async fn test_fail_sending_transaction_because_it_doesnt_contain_the_right_number_of_witnesses()
	{
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![
				AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into(),
			])
			.unwrap()
			.valid_until_block(1000)
			.unwrap();
		let mut tx = tb.get_unsigned_tx().await.unwrap();
		let mut result = tx.send_tx().await;
		assert!(result.is_err());
		assert!(
			result.unwrap_err().to_string().contains(
				"The transaction does not have the same number of signers and witnesses."
			)
		);
	}

	#[tokio::test]
	async fn test_contract_witness() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let contract_hash = H160::from_str("e87819d005b730645050f89073a4cd7bf5f6bd3c").unwrap();
		let params = vec![
			ContractParameter::string("iamgroot".into()),
			ContractParameter::integer(2.into()),
		];
		let invocation_script = ScriptBuilder::new()
			.push_data("iamgroot".as_bytes().to_vec())
			.push_integer(BigInt::from(2))
			.to_bytes();
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![
				ContractSigner::global(contract_hash, &params).into(),
				AccountSigner::called_by_entry(&Account::create().unwrap()).unwrap().into(),
			])
			.unwrap()
			.valid_until_block(1000)
			.unwrap();

		let tx = tb.sign().await.unwrap();
		assert!(tx.witnesses().contains(&Witness::from_scripts(invocation_script, vec![])));
	}

	#[tokio::test]
	async fn test_transfer_neo_from_normal_account() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_transfer_with_fixed_sysfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};
		let script = ScriptBuilder::new()
			.contract_call(
				&ScriptHashExtension::from_hex(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(
						&H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap(),
					),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let binding = ACCOUNT1.verification_script().clone().unwrap();
		let expected_verification_script = binding.script();
		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(script.clone()))
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.valid_until_block(100)
			.unwrap();

		let tx = tb.sign().await.unwrap();
		assert_eq!(tx.script(), &script);
		assert_eq!(tx.witnesses().len(), 1);
		assert_eq!(
			tx.witnesses().first().unwrap().verification_script(),
			expected_verification_script
		);
	}

	#[tokio::test]
	async fn test_extend_script() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let script1 = ScriptBuilder::new()
			.contract_call(
				&ScriptHashExtension::from_hex(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(
						&H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap(),
					),
					ContractParameter::integer(11.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let script2 = ScriptBuilder::new()
			.contract_call(
				&ScriptHashExtension::from_hex(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&ACCOUNT2.address_or_scripthash().script_hash()),
					ContractParameter::integer(22.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tb = TransactionBuilder::with_client(&client);
		let tb = tb.set_script(Some(script1.clone()));
		assert_eq!(tb.script().clone().unwrap(), script1);

		let tb = tb.extend_script(script2.clone());
		assert_eq!(tb.script().clone().unwrap(), [script1, script2].concat());
	}

	#[tokio::test]
	async fn test_invoking_with_params_should_produce_the_correct_request() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file(
					"invokefunction",
					"invokefunction_transfer_neo.json",
					json!([
						TestConstants::NEO_TOKEN_HASH,
						"transfer",
						vec![
							ContractParameter::h160(
								&ACCOUNT1.address_or_scripthash().script_hash()
							),
							ContractParameter::h160(
								&H160::from_str("969a77db482f74ce27105f760efa139223431394")
									.unwrap(),
							),
							ContractParameter::integer(5.into()),
							ContractParameter::any(),
						],
					]),
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let response = client
			.invoke_function(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer".to_string(),
				vec![
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(
						&H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap(),
					),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.await
			.unwrap();

		let script_In_Response = "CxUMFJQTQyOSE/oOdl8QJ850L0jbd5qWDBQGSl3MDxYsg0c9Aok46V+3dhMechTAHwwIdHJhbnNmZXIMFIOrBnmtVcBQoTrUP1k26nP16x72QWJ9W1I=".to_string();

		assert_eq!(response.script, script_In_Response);
	}

	#[tokio::test]
	async fn test_fail_signing_with_account_without_ec_key_pair() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider.mock_default_responses().await.mount_mocks().await;
			Arc::new(mock_provider.into_client())
		};

		let account =
			Account::from_verification_script(&VerificationScript::from(vec![1, 2, 3])).unwrap();

		let tx_builder = TransactionBuilder::with_client(client.as_ref());
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap();

		assert!(tx_builder.sign().await.is_err());
	}

	#[tokio::test]
	async fn fee_coverage_requires_a_single_nonnegative_integer_from_a_clean_execution() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let builder = TransactionBuilder::with_client(&client)
			.set_script(Some(vec![0x40]))
			.set_signers(vec![AccountSigner::called_by_entry(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.valid_until_block(100)
			.unwrap()
			.throw_if_sender_cannot_cover_fees(TransactionError::InsufficientFunds)
			.unwrap();
		let balance = |amount: &str| json!({"type":"Integer","value":amount});
		let reply =
			|stack: serde_json::Value| json!({"state":"HALT","gasconsumed":"1","stack":stack});
		let mut fault = reply(json!([balance("999")]));
		fault["state"] = json!("FAULT");
		let mut exception = reply(json!([balance("999")]));
		exception["exception"] = json!("balance unavailable");
		let quote = |response| {
			provider.push_result("invokescript", reply(json!([])));
			provider.push_result("calculatenetworkfee", json!({"networkfee":9}));
			provider.push_result("invokefunction", response);
		};
		for malformed in [
			fault,
			exception,
			reply(json!([])),
			reply(json!([balance("-1")])),
			reply(json!([balance("10"), balance("11")])),
			reply(json!([{"type":"Boolean","value":true}])),
		] {
			quote(malformed.clone());
			let result = builder.clone().get_unsigned_tx().await;
			assert!(matches!(result, Err(TransactionError::IllegalState(_))), "{malformed}");
		}
		quote(reply(json!([balance("9")])));
		assert_eq!(
			builder.clone().get_unsigned_tx().await.unwrap_err(),
			TransactionError::InsufficientFunds
		);
		for amount in ["10", "9223372036854775808", "18446744073709551616"] {
			quote(reply(json!([balance(amount)])));
			let tx = builder.clone().get_unsigned_tx().await.unwrap();
			assert_eq!(tx.sys_fee + tx.net_fee, 10);
		}
	}

	#[tokio::test]
	async fn test_do_if_sender_cannot_cover_fees() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_transfer_with_fixed_sysfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_for_balance_of(
					&hex::encode(GAS_TOKEN_HASH.deref().as_bytes()),
					&ACCOUNT1.address_or_scripthash().script_hash(),
					"invokefunction_balanceOf_1000000.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let recipient = H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&GAS_TOKEN_HASH,
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&recipient),
					ContractParameter::integer(2_000_000.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tested = Arc::new(std::sync::atomic::AtomicBool::new(false));
		let tested_clone = tested.clone();

		let tx_builder = TransactionBuilder::with_client(client.as_ref());
		let tx_builder = tx_builder
			.set_script(Some(script))
			.set_signers(vec![AccountSigner::called_by_entry(&ACCOUNT1).unwrap().into()])
			.unwrap()
			.valid_until_block(2000000)
			.unwrap()
			.do_if_sender_cannot_cover_fees(Box::new(move |fee, balance| {
				assert_eq!(fee, 1230610 + 9999510);
				assert_eq!(balance, 1000000);
				tested_clone.store(true, std::sync::atomic::Ordering::SeqCst);
			}))
			.unwrap();

		for builder in [tx_builder.clone(), tx_builder] {
			tested.store(false, std::sync::atomic::Ordering::SeqCst);
			builder.get_unsigned_tx().await.unwrap();
			assert!(tested.load(std::sync::atomic::Ordering::SeqCst));
		}
	}

	#[tokio::test]
	async fn test_do_if_sender_cannot_cover_fees_already_specified_a_supplier() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider.mock_default_responses().await.mount_mocks().await;
			Arc::new(mock_provider.into_client())
		};
		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.throw_if_sender_cannot_cover_fees(TransactionError::IllegalState(Default::default()))
			.unwrap();

		let result = tx_builder.do_if_sender_cannot_cover_fees(Box::new(|_, _| {}));

		assert!(result.is_err());
		assert!(
			result
				.unwrap_err()
				.to_string()
				.contains("Cannot handle a consumer for this case, since an exception ")
		);
	}

	#[tokio::test]
	async fn test_throw_if_sender_cannot_cover_fees() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_transfer_with_fixed_sysfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_for_balance_of(
					&hex::encode(GAS_TOKEN_HASH.deref().as_bytes()),
					&ACCOUNT1.address_or_scripthash().script_hash(),
					"invokefunction_balanceOf_1000000.json",
				)
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let recipient = H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&ACCOUNT1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&recipient),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(script))
			.valid_until_block(2000000)
			.unwrap()
			.set_signers(vec![AccountSigner::called_by_entry(&ACCOUNT1).unwrap().into()])
			.unwrap()
			.throw_if_sender_cannot_cover_fees(TransactionError::IllegalState(
				"test throwIfSenderCannotCoverFees".to_string(),
			))
			.unwrap();

		for builder in [tx_builder.clone(), tx_builder] {
			let error = builder.get_unsigned_tx().await.unwrap_err();
			assert!(error.to_string().contains("test throwIfSenderCannotCoverFees"));
		}
	}

	#[tokio::test]
	async fn test_throw_if_sender_cannot_cover_fees_already_specified_a_consumer() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder.do_if_sender_cannot_cover_fees(Box::new(|_, _| {})).unwrap();

		let result =
			tx_builder.throw_if_sender_cannot_cover_fees(TransactionError::InsufficientFunds);
		assert!(result.is_err());
		assert!(
			result
				.unwrap_err()
				.to_string()
				.contains("Cannot handle a supplier for this case, since a consumer ")
		);
	}

	#[tokio::test]
	async fn test_build_with_invalid_script() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file(
					"invokescript",
					"invokescript_invalidscript.json",
					json!(["DAASDBSTrRVy"]),
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(hex::decode("0c00120c1493ad1572").unwrap()))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.unwrap();

		let result = tx_builder.get_unsigned_tx().await;

		assert!(result.is_err());
		if let TransactionError::TransactionConfiguration(error) = result.unwrap_err() {
			assert!(error.contains("Instruction out of bounds"));
		}
	}

	#[tokio::test]
	async fn test_build_with_script_vm_faults() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file(
					"invokescript",
					"invokescript_exception.json",
					json!(["DA5PcmFjbGVDb250cmFjdEEa93tn"]),
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(hex::decode("0c0e4f7261636c65436f6e7472616374411af77b67").unwrap()))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.unwrap();

		let result = tx_builder.get_unsigned_tx().await;
		assert!(result.is_err());
		if let TransactionError::TransactionConfiguration(error) = result.unwrap_err() {
			assert_eq!(
				error,
				"The vm exited due to the following exception: Value was either too large or too small for an Int32."
			);
		}
	}

	#[tokio::test]
	async fn test_get_unsigned_transaction() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.unwrap();

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};

		assert_eq!(tx.version, 0);
		assert_eq!(tx.signers().len(), 1);
		assert_eq!(
			tx.signers[0].as_account_signer().unwrap(),
			&AccountSigner::called_by_entry(&account1).unwrap()
		);
		assert!(tx.witnesses.is_empty());
	}

	#[tokio::test]
	async fn test_version() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let account = Account::create().unwrap();
		let builder = TransactionBuilder::with_client(&client)
			.extend_script(vec![0x40])
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap();
		assert!(builder.clone().version(0).validate().is_ok());
		for version in [1, u8::MAX] {
			let invalid = builder.clone().version(version);
			assert!(!invalid.is_ready());
			let error = invalid.get_unsigned_tx().await.unwrap_err();
			assert!(error.to_string().contains("Unsupported transaction version"), "{error}");
		}
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn test_additional_network_fee() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account = Account::create().unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap();

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};
		assert_eq!(tx.net_fee, 1230610);

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap()
			.set_additional_network_fee(2000);

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};

		assert_eq!(tx.net_fee, 1230610 + 2000);
	}

	#[tokio::test]
	async fn test_additional_system_fee() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider_guard = mock_provider.lock().await; // Lock the mock_provider once
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			let mut mock_provider_guard = mock_provider_guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			mock_provider_guard
				.mock_response_ignore_param("getversion", node_version_json())
				.await;
			mock_provider_guard.mount_mocks().await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account = Account::create().unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data");

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};

		assert_eq!(tx.sys_fee, 984060);

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap()
			.set_additional_system_fee(3000);

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};
		assert_eq!(tx.sys_fee, 984060 + 3000);
	}

	#[tokio::test]
	async fn test_set_first_signer() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider.mock_default_responses().await.mount_mocks().await;
			Arc::new(mock_provider.into_client())
		};
		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let account2 =
			Account::from_wif("KysNqEuLb3wmZJ6PsxbA9Bh6ewTybEda4dEiN9X7X48dJPkLWZ5a").unwrap();

		let s1 = AccountSigner::global(&account1.clone()).unwrap();
		let s2 = AccountSigner::called_by_entry(&account2.clone()).unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![s1.clone().into(), s2.clone().into()])
			.unwrap();
		assert_eq!(tx_builder.clone().signers, vec![s1.clone().into(), s2.clone().into()]);

		let tx_builder = tx_builder.first_signer(&s2.account).unwrap();
		assert_eq!(tx_builder.clone().signers, vec![s2.clone().into(), s1.clone().into()]);

		let tx_builder = tx_builder.first_signer(&account1).unwrap();
		assert_eq!(tx_builder.clone().signers, vec![s1.clone().into(), s2.clone().into()]);
	}

	#[tokio::test]
	async fn test_set_first_signer_fee_only_present() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let account2 =
			Account::from_wif("KysNqEuLb3wmZJ6PsxbA9Bh6ewTybEda4dEiN9X7X48dJPkLWZ5a").unwrap();

		let s1 = AccountSigner::none(&account1.clone()).unwrap();
		let s2 = AccountSigner::called_by_entry(&account2.clone()).unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![s1.clone().into(), s2.clone().into()])
			.unwrap();
		assert_eq!(tx_builder.signers, vec![s1.clone().into(), s2.clone().into()]);

		let result = tx_builder.first_signer(&account2);
		assert!(result.is_err());
		assert!(
			result
				.unwrap_err()
				.to_string()
				.contains("contains a signer with fee-only witness scope")
		);
	}

	#[tokio::test]
	async fn test_set_first_signer_not_present() {
		let client = CLIENT.get_or_init(|| async { MockClient::new().await.into_client() }).await;
		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let account2 =
			Account::from_wif("KysNqEuLb3wmZJ6PsxbA9Bh6ewTybEda4dEiN9X7X48dJPkLWZ5a").unwrap();

		let s1 = AccountSigner::global(&account1.clone()).unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![s1.clone().into()])
			.unwrap();
		assert_eq!(tx_builder.signers[0], s1.clone().into());

		let result = tx_builder.first_signer(&account2);
		assert!(result.is_err());
		assert!(
			result
				.unwrap_err()
				.to_string()
				.contains("Could not find a signer with script hash ")
		);
	}

	#[tokio::test]
	async fn test_tracking_transaction_should_return_correct_block() {
		init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_transfer_with_fixed_sysfee.json",
				)
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
		}
		let client = {
			let mock_provider = mock_provider.lock().await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let recipient = H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&recipient),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(script))
			.nonce(0)
			.unwrap()
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data")
			.valid_until_block(1000)
			.unwrap();

		let mut tx = tx_builder.sign().await.unwrap();
		let tx_id = tx.tx_id().unwrap();
		mock_provider
			.lock()
			.await
			.mock_get_block_count(999)
			.await
			.mock_send_raw_transaction(RawTransaction::new(tx_id))
			.await;
		tx.send_tx().await.unwrap();
		let tx_id_str = format!("{:?}", tx_id);
		let block_hash_str = "0x1111111111111111111111111111111111111111111111111111111111111111";

		{
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_ignore_param("getblockhash", json!(block_hash_str))
				.await
				.mock_response_ignore_param(
					"getblock",
					json!({
						"hash": block_hash_str,
						"size": 1,
						"version": 0,
						"previousblockhash": block_hash_str,
						"merkleroot": tx_id_str,
						"time": 0,
						"nonce": "0",
						"index": 999,
						"primary": 0,
						"nextconsensus": "0",
						"tx": [
							{
								"hash": tx_id_str,
								"size": 0,
								"version": 0,
								"nonce": 0,
								"sender": "0",
								"sysfee": "0",
								"netfee": "0",
								"validuntilblock": 0,
								"script": "",
							}
						],
						"confirmations": 1,
						"nextblockhash": null,
					}),
				)
				.await
				.mount_mocks()
				.await;
		}

		tx.track_tx(1).await.unwrap();
	}

	#[tokio::test]
	async fn test_tracking_transaction_tx_not_sent() {
		init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_invoke_script(InvocationResult::default())
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let recipient = H160::from_str("969a77db482f74ce27105f760efa139223431394").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&recipient),
					ContractParameter::integer(5.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(script))
			.nonce(0)
			.unwrap()
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data");

		let tx = tx_builder.sign().await.unwrap();

		let result = tx.track_tx(1).await;
		assert!(
			matches!(result, Err(TransactionError::IllegalState(msg)) if msg.contains("Cannot track transaction before it has been sent"))
		);
	}

	#[tokio::test]
	async fn test_get_application_log() {
		init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_invoke_script(InvocationResult::default())
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::integer(1.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tx_builder = TransactionBuilder::with_client(client.as_ref());
		let tx_builder = tx_builder
			.set_script(Some(script))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data");

		let mut tx = tx_builder.sign().await.map_err(TransactionError::BuilderError).unwrap();
		let expected = tx.tx_id().unwrap();
		mock_provider
			.lock()
			.await
			.mock_send_raw_transaction(RawTransaction::new(expected))
			.await
			.mock_get_application_log(Some(ApplicationLog::new(RpcApplicationLog {
				tx_id: Some(crate::neo_types::uint256_from_h256(&expected)),
				block_hash: None,
				executions: vec![],
			})))
			.await;
		tx.send_tx().await.unwrap();
		let application_log = tx.get_application_log(client.as_ref()).await.unwrap();
		assert_eq!(application_log.transaction_hash(), Some(expected));
	}

	#[tokio::test]
	async fn test_get_application_log_tx_not_sent() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let invocation = InvocationResult::default().with_gas_consumed("984060");
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_invoke_script(invocation)
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();

		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::integer(1.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(script))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.unwrap();

		let tx = tx_builder.sign().await.unwrap();

		assert!(tx.get_application_log(&client.as_ref()).await.is_err());
	}

	#[tokio::test]
	async fn test_get_application_log_not_existing() {
		init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_invoke_script(InvocationResult::default())
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mock_get_application_log(Default::default())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let script = ScriptBuilder::new()
			.contract_call(
				&H160::from_str(TestConstants::NEO_TOKEN_HASH).unwrap(),
				"transfer",
				&[
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::h160(&account1.address_or_scripthash().script_hash()),
					ContractParameter::integer(1.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();
		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(script))
			.set_signers(vec![AccountSigner::called_by_entry(&account1).unwrap().into()])
			.unwrap();
		let mut tx = tx_builder.sign().await.unwrap();
		mock_provider
			.lock()
			.await
			.mock_send_raw_transaction(RawTransaction::new(tx.tx_id().unwrap()))
			.await;
		tx.send_tx().await.unwrap();
		let log = tx.get_application_log(&client.as_ref()).await;
		assert!(log.is_err());
	}

	#[tokio::test]
	async fn test_transmission_on_fault() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_response_with_file_ignore_param("invokescript", "invokescript_fault.json")
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account = Account::create().unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data")
			.allow_transmission_on_fault();

		let result = tx_builder.call_invoke_script().await.unwrap();
		assert!(result.has_state_fault());

		let gas_comsumed: i64 = result.gas_consumed.parse().unwrap();

		let tx = match tx_builder.get_unsigned_tx().await {
			Ok(tx) => tx,
			Err(e) => panic!("Error: {}", e),
		};
		assert_eq!(tx.sys_fee, gas_comsumed);
	}

	#[tokio::test]
	async fn test_prevent_transmission_on_fault() {
		// init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_response_with_file_ignore_param("invokescript", "invokescript_fault.json")
				.await
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let account = Account::create().unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.expect("Failed to set signers in test - this should never fail with valid test data")
			.disallow_transmission_on_fault();

		let result = tx_builder.call_invoke_script().await.unwrap();
		assert!(result.has_state_fault());

		let tx = tx_builder.get_unsigned_tx().await;
		assert!(matches!(tx, Err(TransactionError::TransactionConfiguration(_))));
		if let Err(TransactionError::TransactionConfiguration(msg)) = tx {
			assert!(msg.contains("The vm exited due to the following exception: "));
		}
	}

	#[tokio::test]
	async fn test_get_unsigned_tx_rejects_invalid_oracle_response_attribute() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));

		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_symbol_neo.json",
				)
				.await
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await
				.mock_response_ignore_param("getversion", node_version_json())
				.await
				.mount_mocks()
				.await;
			Arc::new(mock_provider.into_client())
		};

		let tb = TransactionBuilder::with_client(&client);
		let tb = tb
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![AccountSigner::none(ACCOUNT1.deref()).unwrap().into()])
			.unwrap()
			.valid_until_block(1000)
			.unwrap();
		let tb = tb
			.add_attributes(vec![TransactionAttribute::OracleResponse(OracleResponse::new(
				7,
				OracleResponseCode::Success,
				vec![0_u8; u16::MAX as usize + 1],
			))])
			.unwrap();

		let result = tb.get_unsigned_tx().await;
		assert!(matches!(result, Err(TransactionError::TransactionConfiguration(_))));
		if let Err(TransactionError::TransactionConfiguration(message)) = result {
			assert!(message.contains("exceeds maximum length"));
		}
	}

	#[tokio::test]
	async fn test_sign_with_multiple_accounts() {
		init_logger();
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider.mock_default_responses().await.mount_mocks().await;
			Arc::new(mock_provider.into_client())
		};

		let account1 =
			Account::from_wif("L1WMhxazScMhUrdv34JqQb1HFSQmWeN2Kpc1R9JGKwL7CDNP21uR").unwrap();
		let account2 =
			Account::from_wif("KysNqEuLb3wmZJ6PsxbA9Bh6ewTybEda4dEiN9X7X48dJPkLWZ5a").unwrap();

		let tx_builder = TransactionBuilder::with_client(&client);
		let tx_builder = tx_builder
			.set_script(Some(vec![1, 2, 3]))
			.set_signers(vec![
				AccountSigner::called_by_entry(&account1).unwrap().into(),
				AccountSigner::called_by_entry(&account2).unwrap().into(),
			])
			.expect("Failed to set signers in test - this should never fail with valid test data");

		let tx = tx_builder.sign().await.unwrap();

		assert_eq!(tx.witnesses.len(), 2);
		assert!(
			tx.witnesses
				.iter()
				.any(|w| VerificationScript::from(w.verification_script().to_vec())
					== account1.verification_script().clone().unwrap())
		);
		assert!(
			tx.witnesses
				.iter()
				.any(|w| VerificationScript::from(w.verification_script().to_vec())
					== account2.verification_script().clone().unwrap())
		);
	}

	// #[tokio::test]
	// async fn test_get_network_fee() {
	// 	let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
	// 	let client = {
	// 		let mut mock_provider = mock_provider.lock().await;
	// 		mock_provider
	// 			.mock_invoke_script(InvocationResult::default())
	// 			.await
	// 			.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
	// 			.await
	// 			.mock_response_with_file_ignore_param("calculatenetworkfee", "calculatenetworkfee.json")
	// 			.await
	// 			.mount_mocks()
	// 			.await;
	// 		Arc::new(mock_provider.into_client())
	// 	};

	// 	let account = Account::create().unwrap();

	// 	let mut tx_builder = TransactionBuilder::with_client(&client);
	// 	tx_builder
	// 		.set_script(Some(vec![1, 2, 3]))
	// 		.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()]);

	// 	let network_fee = tx_builder.get_network_fee().await.unwrap();
	// 	assert_eq!(network_fee, 1230610);
	// }

	// #[tokio::test]
	// async fn test_get_system_fee() {
	// 	let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
	// 	let client = {
	// 		let mut mock_provider = mock_provider.lock().await;
	// 		mock_provider
	// 			.mock_invoke_script(InvocationResult::default())
	// 			.await
	// 			.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
	// 			.await
	// 			.mock_response_with_file_ignore_param("calculatenetworkfee", "calculatenetworkfee.json")
	// 			.await
	// 			.mount_mocks()
	// 			.await;
	// 		Arc::new(mock_provider.into_client())
	// 	};

	// 	let account = Account::create().unwrap();

	// 	let mut tx_builder = TransactionBuilder::with_client(&client);
	// 	tx_builder
	// 		.set_script(Some(vec![1, 2, 3]))
	// 		.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()]);

	// 	let system_fee = tx_builder.get_system_fee().await.unwrap();
	// 	assert_eq!(system_fee, 984060);
	// }
}
