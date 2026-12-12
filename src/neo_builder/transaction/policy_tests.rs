use super::{
	AccountSigner, Transaction, TransactionAttribute, TransactionBuilder, TransactionError, Witness,
};
use crate::{
	neo_clients::{APITrait, MockProvider, ProviderError, RpcClient, node_version_json},
	neo_crypto::{KeyPair, KeyPairExt, Secp256r1PublicKey},
	neo_protocol::{Account, AccountTrait},
};
use serde_json::json;

fn participant(i: u8) -> KeyPair {
	let mut scalar = [0u8; 32];
	scalar[31] = i;
	KeyPair::from_private_key(&scalar).unwrap()
}

fn members(n: u8) -> Vec<Secp256r1PublicKey> {
	(1..=n).rev().map(|i| participant(i).public_key_ref()).collect()
}

fn committee_client(n: u8) -> RpcClient<MockProvider> {
	let provider = MockProvider::new();
	provider.push_result("getversion", node_version_json());
	provider.push_result(
		"getcommittee",
		json!(members(n).iter().map(|k| hex::encode(k.as_bytes())).collect::<Vec<_>>()),
	);
	provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":"1","stack":[]}));
	provider.push_result("calculatenetworkfee", json!({"networkfee":10}));
	provider.push_result("getblockcount", json!(100));
	RpcClient::new(provider)
}

fn priority<'a>(
	client: &'a RpcClient<MockProvider>,
	account: &Account,
) -> TransactionBuilder<'a, MockProvider> {
	TransactionBuilder::with_client(client)
		.extend_script(vec![0x40])
		.valid_until_block(100)
		.unwrap()
		.add_attributes(vec![TransactionAttribute::HighPriority])
		.unwrap()
		.set_signers(vec![AccountSigner::none(account).unwrap().into()])
		.unwrap()
}

#[tokio::test]
async fn high_priority_requires_the_committee_account_not_one_of_its_keys() {
	let client = committee_client(6);
	let mut keys = members(6);
	let single = Account::from_public_key(&keys[0]).unwrap();
	let other = Account::create().unwrap();
	let unrelated = Account::multi_sig_from_public_keys(
		&mut [keys[0].clone(), other.get_public_key().unwrap()],
		1,
	)
	.unwrap();
	let wrong_threshold = Account::multi_sig_from_public_keys(&mut keys, 5).unwrap();
	for account in [single, unrelated, wrong_threshold, other] {
		let result = priority(&client, &account).get_unsigned_tx().await;
		let calls = client.as_ref().take_requests();
		assert!(
			matches!(result, Err(TransactionError::IllegalState(ref e)) if e.contains("committee account")),
			"unexpected result {result:?}"
		);
		assert_eq!(calls.len(), 1);
		assert_eq!(calls[0].0, "getcommittee");
	}
}

#[tokio::test]
async fn high_priority_rejects_malformed_or_incomplete_committee_data() {
	let client = committee_client(1);
	let key = members(1).remove(0);
	let single = Account::from_public_key(&key).unwrap();
	let encoded = hex::encode(key.as_bytes());
	for bad in [
		json!([]),
		json!([encoded, "invalid"]),
		json!([encoded, encoded]),
		json!([encoded, "00".repeat(32)]),
	] {
		client.as_ref().push_result("getcommittee", bad);
		let result = priority(&client, &single).get_unsigned_tx().await;
		assert!(
			matches!(result, Err(TransactionError::ProviderError(ProviderError::ParseError(_)))),
			"{result:?}"
		);
		assert_eq!(client.as_ref().take_requests().len(), 1);
	}
}

#[tokio::test]
async fn typed_submission_checks_high_priority_even_when_the_builder_was_bypassed() {
	let client = committee_client(1);
	let mut tx = Transaction::<MockProvider>::new();
	tx.network = Some(&client);
	tx.valid_until_block = 100;
	tx.script = vec![0x40];
	tx.signers.push(
		AccountSigner::none_hash160(primitive_types::H160::repeat_byte(2))
			.unwrap()
			.into(),
	);
	tx.witnesses.push(Witness::default());
	tx.attributes.push(TransactionAttribute::HighPriority);
	client
		.as_ref()
		.push_result("sendrawtransaction", json!({"hash":tx.tx_id().unwrap()}));
	let a = tx.send_tx().await;
	let b = client.send_transaction(tx.clone()).await;
	assert!(a.is_err() && b.is_err());
	assert!(tx.submitted_hash().is_none());
	assert!(client.as_ref().take_requests().iter().all(|r| r.0 != "sendrawtransaction"));
}

#[tokio::test]
async fn committee_majority_matches_neogo_vectors() {
	// NeoGo v0.123.0, CreateMajorityMultiSigRedeemScript over n*G .. G,
	// followed by hash.Hash160(script).StringLE(). Include parity, the
	// PUSH16 boundary and the last committee fitting a 1024-byte witness.
	for (n, len, hash) in [
		(1, 42, "63c62811abafdbd9423e840495ef266520793b5f"),
		(4, 147, "d15003f96ca6751232e29b15baa06966cf897f28"),
		(5, 182, "e13dd1acabc4e1c239306e5e9dc7a91837f33474"),
		(6, 217, "d68bd82ed174fdab160b62ce3f4ee58daed71d22"),
		(21, 743, "8f93d82251e1f74e4fd9156b06c54fcc4ca14a1d"),
		(29, 1023, "9a2d7ca863fe8254b5cd3d91b71a59444faa993e"),
	] {
		let script = committee_client(n).get_committee_verification_script().await.unwrap();
		assert_eq!(script.script().len(), len);
		assert_eq!(hex::encode(script.hash()), hash, "committee size {n}");
		assert_eq!(script.get_signing_threshold().unwrap(), usize::from(n / 2 + 1));
	}
	assert!(committee_client(30).get_committee_verification_script().await.is_err());
}

#[tokio::test]
async fn committee_script_is_priced_in_the_right_slot_and_rechecked_at_submission() {
	use base64::{Engine, engine::general_purpose::STANDARD};
	let client = committee_client(6).with_expected_network_magic(0);
	let script = client.get_committee_verification_script().await.unwrap();
	let payer = Account::create().unwrap();
	let mut tx = priority(&client, &payer)
		.set_signers(vec![
			AccountSigner::none(&payer).unwrap().into(),
			AccountSigner::called_by_entry_hash160(script.hash()).unwrap().into(),
		])
		.unwrap()
		.get_unsigned_tx()
		.await
		.unwrap();
	let calls = client.as_ref().take_requests();
	let quote = calls.iter().find(|r| r.0 == "calculatenetworkfee").unwrap();
	let raw = STANDARD.decode(quote.1[0].as_str().unwrap()).unwrap();
	let priced = Transaction::<MockProvider>::from_bytes(&raw).unwrap();
	assert_eq!(priced.witnesses[0].verification_script().len(), 40);
	assert_eq!(priced.witnesses[1].verification_script(), script.script());
	assert!(tx.witnesses.is_empty());

	let data = tx.get_hash_data_for_network(0).unwrap();
	let key = payer.key_pair().as_ref().unwrap();
	tx.add_single_sig_witness(0, &key.public_key_ref(), &KeyPairExt::sign(key, &data).unwrap())
		.unwrap();
	let signatures = [6, 2, 5, 1].map(|i| {
		let key = participant(i);
		(key.public_key_ref(), KeyPairExt::sign(&key, &data).unwrap())
	});
	tx.add_multi_sig_witness(0, &script, &signatures).unwrap();
	assert_eq!(tx.size as usize, tx.try_to_array().unwrap().len());
	let hash = tx.tx_id().unwrap();
	client.as_ref().push_result("sendrawtransaction", json!({"hash":hash}));
	assert_eq!(tx.send_tx().await.unwrap().hash, hash);
	client.as_ref().take_requests();
	client.as_ref().push_result(
		"getcommittee",
		json!([hex::encode(participant(1).public_key_ref().as_bytes())]),
	);
	assert!(tx.send_tx().await.is_err());
	assert_eq!(tx.submitted_hash(), Some(hash));
	assert!(client.as_ref().take_requests().iter().all(|r| r.0 != "sendrawtransaction"));
}

#[tokio::test]
async fn committee_query_preserves_rpc_failures() {
	let client = committee_client(1);
	let err = crate::neo_clients::JsonRpcError {
		code: -32601,
		message: "getcommittee unavailable".into(),
		data: None,
	};
	client.as_ref().push_error("getcommittee", err.clone());
	let actual = priority(&client, &Account::create().unwrap())
		.get_unsigned_tx()
		.await
		.unwrap_err();
	assert_eq!(actual, TransactionError::ProviderError(ProviderError::JsonRpcError(err)));
}

fn policy_tx(client: &RpcClient<MockProvider>) -> Transaction<'_, MockProvider> {
	let mut tx = Transaction::<MockProvider>::new();
	tx.network = Some(client);
	tx.valid_until_block = 100;
	tx.script = vec![0x40];
	tx.signers.push(
		AccountSigner::none_hash160(primitive_types::H160::repeat_byte(9))
			.unwrap()
			.into(),
	);
	tx.witnesses.push(Witness::default());
	tx
}

#[tokio::test]
async fn validity_checks_on_both_typed_paths_use_height_not_count() {
	for (count, before, valid) in [
		(0, 0, false),
		(88, 0, false), // height 87 plus 12 is one short
		(89, 0, true),
		(90, 90, false),
		(91, 90, true),
		(100, 99, true), // the next block can still include this transaction
		(101, 0, false),
	] {
		let client = committee_client(1).with_expected_network_magic(0);
		let provider = client.as_ref();
		let mut version = node_version_json();
		version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
		provider.push_result("getversion", version);
		provider.push_result("getblockcount", json!(count));
		let mut tx = policy_tx(&client);
		tx.attributes.push(TransactionAttribute::not_valid_before(before));
		provider.push_result("sendrawtransaction", json!({"hash":tx.tx_id().unwrap()}));
		let a = tx.send_tx().await;
		let b = client.send_transaction(tx.clone()).await;
		let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
		assert_eq!(
			(a.is_ok(), b.is_ok()),
			(valid, valid),
			"count {count}, before {before}: {methods:?}"
		);
		assert_eq!(tx.submitted_hash().is_some(), valid);
		assert_eq!(
			methods.iter().filter(|m| *m == "sendrawtransaction").count(),
			if valid { 2 } else { 0 }
		);
	}
}

#[tokio::test]
async fn validity_automatic_unsigned_expiry_uses_the_nodes_limit_on_first_use() {
	let client = committee_client(1);
	let mut version = node_version_json();
	version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
	client.as_ref().push_result("getversion", version);
	let account = Account::create().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
		.unwrap();
	for _ in 0..2 {
		assert_eq!(builder.clone().get_unsigned_tx().await.unwrap().valid_until_block, 111);
	}
	let calls = client.as_ref().take_requests();
	assert_eq!(calls.iter().filter(|r| r.0 == "getversion").count(), 1);
}

#[tokio::test]
async fn validity_never_signs_a_window_that_cannot_open() {
	let client = committee_client(1);
	let account = Account::create().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.valid_until_block(100)
		.unwrap()
		.add_attributes(vec![TransactionAttribute::not_valid_before(100)])
		.unwrap()
		.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
		.unwrap();
	assert!(builder.clone().sign().await.is_err());
	assert!(builder.get_unsigned_tx().await.is_err());
	assert!(client.as_ref().take_requests().is_empty());
	let mut tx = policy_tx(&client);
	tx.attributes.push(TransactionAttribute::not_valid_before(100));
	assert!(tx.try_to_unsigned_array().is_err());
	assert!(tx.verify_witnesses(0).is_err());
}

#[test]
fn validity_offline_bounds_do_not_overflow_and_intersect_with_not_valid_before() {
	let client = committee_client(1);
	let mut tx = policy_tx(&client);
	assert_eq!(tx.validity_window(12).unwrap(), 88..100);
	assert_eq!(tx.validity_window(u32::MAX).unwrap(), 0..100);
	assert!(tx.validity_window(0).is_err());
	tx.attributes.push(TransactionAttribute::not_valid_before(97));
	assert_eq!(tx.validity_window(12).unwrap(), 97..100);
	tx.valid_until_block = u32::MAX;
	assert_eq!(tx.validity_window(1).unwrap(), u32::MAX - 1..u32::MAX);
	tx.valid_until_block = 0;
	assert!(tx.validity_window(1).is_err());
	assert!(client.as_ref().take_requests().is_empty());
}

#[tokio::test]
async fn validity_auto_expiry_before_activation_fails_before_pricing() {
	let client = committee_client(1);
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.add_attributes(vec![TransactionAttribute::not_valid_before(6000)])
		.unwrap()
		.set_signers(vec![AccountSigner::none(&Account::create().unwrap()).unwrap().into()])
		.unwrap();
	let err = builder.get_unsigned_tx().await.unwrap_err();
	assert!(err.to_string().contains("NotValidBefore"), "{err}");
	let calls: Vec<_> = client.as_ref().take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(calls, ["getversion", "getblockcount"]);
}

#[tokio::test]
async fn validity_local_signers_reject_unsupported_versions_before_rpc() {
	let client = committee_client(1);
	let account = Account::create().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.version(1)
		.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
		.unwrap();
	let wallet = crate::neo_wallets::Wallet::from_accounts(vec![account.clone()]).unwrap();
	assert!(builder.clone().sign().await.is_err());
	assert!(builder.validate_for_signing().is_err());
	assert!(wallet.sign_transaction(builder, &account.get_address(), "").await.is_err());
	assert!(client.as_ref().take_requests().is_empty());
}

#[test]
fn wire_size_tracks_varints_and_manual_edits_without_using_cached_metadata() {
	use crate::codec::NeoSerializable;
	let client = committee_client(1);
	let mut tx = policy_tx(&client);
	tx.size = 42;
	for len in [0, 1, 252, 253, 1024, 65535] {
		tx.script = vec![0x40; len];
		tx.witnesses =
			vec![Witness::new_with_scripts(vec![0; len.min(1024)], vec![1; len.min(1024)])];
		let raw = tx.try_to_array().unwrap();
		assert_eq!(tx.wire_size(), raw.len());
		assert_eq!(NeoSerializable::size(&tx), raw.len());
		assert_eq!(tx.size, 42);
	}
	tx.witnesses.clear();
	tx.add_witness(Witness::default());
	assert_eq!(tx.size as usize, tx.try_to_array().unwrap().len());
}

#[tokio::test]
async fn signed_size_metadata_is_consistent_across_signing_paths() {
	let client = committee_client(1);
	let account = Account::create().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40; 253])
		.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
		.unwrap();
	let wallet = crate::neo_wallets::Wallet::from_accounts(vec![account.clone()]).unwrap();
	let local = builder.clone().sign().await.unwrap();
	let via_wallet = wallet
		.sign_transaction(builder.clone(), &account.get_address(), "")
		.await
		.unwrap();
	let mut external = builder.get_unsigned_tx().await.unwrap();
	assert_eq!(external.size, 0);
	let key = account.key_pair().as_ref().unwrap();
	let data = external.get_hash_data_for_network(0).unwrap();
	external
		.add_single_sig_witness(0, &key.public_key_ref(), &KeyPairExt::sign(key, &data).unwrap())
		.unwrap();
	for signed in [local, via_wallet, external] {
		let raw = signed.try_to_array().unwrap();
		assert_eq!(signed.size as usize, raw.len());
		assert_eq!(signed.wire_size(), raw.len());
		assert_eq!(Transaction::<MockProvider>::from_bytes(&raw).unwrap().size, signed.size);
		assert_eq!(serde_json::to_value(&signed).unwrap()["size"], raw.len());
	}
}

#[test]
fn fee_pricing_rejects_impossible_multisig_metadata() {
	let mut account =
		Account::from_script_hash(&primitive_types::H160::from_low_u64_be(1)).unwrap();
	for (threshold, count, valid) in [
		(Some(0), Some(1), false),
		(Some(3), Some(2), false),
		(Some(1), Some(0), false),
		(Some(29), Some(29), true),
		(Some(1), Some(30), false),
		(Some(2), None, false),
		(None, Some(2), false),
		(None, None, true),
	] {
		account.signing_threshold = threshold;
		account.nr_of_participants = count;
		let signer = AccountSigner::called_by_entry(&account).unwrap().into();
		assert_eq!(super::fee_estimate_witness(&signer).is_ok(), valid, "{threshold:?}/{count:?}");
	}
}

#[tokio::test]
async fn zero_desired_validity_does_not_query_the_node() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	assert!(client.get_valid_until_block(0).await.is_err());
	assert!(provider.take_requests().is_empty());
}
