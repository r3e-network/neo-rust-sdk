use super::{AccountSigner, ContractSigner, Transaction, Witness, WitnessExt, WitnessVerification};
use crate::{
	ContractParameter,
	crypto::{KeyPair, KeyPairExt},
	neo_types::{ScriptHash, ScriptHashExtension},
};
use crate::{
	neo_clients::{APITrait, MockProvider, RpcClient, node_version_json},
	neo_protocol::{Account, AccountTrait},
	neo_wallets::wallet::Wallet,
};
use primitive_types::H160;
use serde_json::json;

const MAGIC: u32 = 42;
fn client() -> RpcClient<MockProvider> {
	client_on(MAGIC)
}

fn client_on(magic: u32) -> RpcClient<MockProvider> {
	let provider = MockProvider::new();
	let mut version = node_version_json();
	version["protocol"]["network"] = json!(magic);
	provider.push_result("getversion", version);
	RpcClient::new(provider).with_expected_network_magic(magic)
}

fn unsigned<'a>(
	client: &'a RpcClient<MockProvider>,
	accounts: &[&Account],
) -> Transaction<'a, MockProvider> {
	let mut tx = Transaction::new();
	tx.network = Some(client);
	tx.script = vec![0x40];
	tx.valid_until_block = 100;
	tx.signers = accounts
		.iter()
		.map(|a| AccountSigner::called_by_entry(a).unwrap().into())
		.collect();
	tx
}

fn sign(tx: &Transaction<'_, MockProvider>, account: &Account) -> Witness {
	Witness::create(
		tx.get_hash_data_for_network(MAGIC).unwrap(),
		account.key_pair().as_ref().unwrap(),
	)
	.unwrap()
}

#[tokio::test]
async fn stale_signature_stops_both_typed_submission_paths() {
	let client = client();
	let provider = client.as_ref();
	let a = Account::create().unwrap();
	let mut tx = unsigned(&client, &[&a]);
	tx.add_witness(sign(&tx, &a));
	tx.net_fee += 1;
	provider.push_result("getblockcount", json!(10));
	provider.push_result("sendrawtransaction", json!({"hash":tx.tx_id().unwrap()}));
	let a = tx.send_tx().await;
	let b = client.send_transaction(tx.clone()).await;
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert!(a.is_err() && b.is_err(), "{methods:?}");
	assert!(methods.iter().all(|m| m == "getversion"), "{methods:?}");
	assert!(tx.submitted_hash().is_none());
}

#[tokio::test]
async fn stale_signature_stops_wallet_before_appending_another_witness() {
	let client = client();
	let first = Account::create().unwrap();
	let second = Account::create().unwrap();
	let wallet = Wallet::from_accounts(vec![second.clone()]).unwrap();
	let mut tx = unsigned(&client, &[&first, &second]);
	tx.add_witness(sign(&tx, &first));
	tx.nonce += 1;
	let before = tx.try_to_array().unwrap();
	assert!(wallet.get_witness(&tx).await.is_err());
	let result = wallet.add_transaction_witness(&mut tx, &second.get_script_hash(), "").await;
	assert!(result.is_err(), "signed a second copy of a different transaction");
	assert_eq!(tx.try_to_array().unwrap(), before);
}

#[tokio::test]
async fn wallet_network_selection_is_enforced_before_signing() {
	let client = client();
	let a = Account::create().unwrap();
	let hash = a.get_script_hash();
	let mut tx = unsigned(&client, &[&a]);
	let wallet = Wallet::from_accounts(vec![a.clone()]).unwrap().with_network(MAGIC + 1);
	let external = crate::neo_wallets::LocalWallet::new_with_signer(a.clone(), a.get_address());
	let wrong = external.clone().with_network(MAGIC + 1);
	assert!(wrong.sign_transaction(&tx).await.is_err());
	assert!(external.clone().with_network(u64::MAX).sign_transaction(&tx).await.is_err());
	assert!(wallet.get_witness(&tx).await.is_err());
	assert!(wallet.add_transaction_witness(&mut tx, &hash, "").await.is_err());
	assert!(tx.witnesses.is_empty());
	let builder = super::TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.set_signers(tx.signers.clone())
		.unwrap();
	let err = wallet.sign_transaction(builder, &a.get_address(), "").await.unwrap_err();
	assert!(err.to_string().contains("wallet network"), "{err}");
	let matching = wallet.with_network(MAGIC);
	let sig = external.with_network(MAGIC).sign_transaction(&tx).await.unwrap();
	tx.add_single_sig_witness(MAGIC, &a.get_public_key().unwrap(), &sig.into())
		.unwrap();
	assert!(tx.verify_witnesses(MAGIC).is_ok());
	tx.witnesses.clear();
	matching.add_transaction_witness(&mut tx, &hash, "").await.unwrap();
	assert!(tx.verify_witnesses(MAGIC).is_ok());
	assert_eq!(client.as_ref().take_requests().len(), 1);
}

#[tokio::test]
async fn local_wallet_rejects_locked_accounts_incomplete_payloads_and_stale_signatures() {
	use crate::neo_wallets::LocalWallet;
	let client = client();
	let mut a = Account::create().unwrap();
	let b = Account::create().unwrap();
	let mut tx = unsigned(&client, &[&a, &b]);
	let external = LocalWallet::new_with_signer(b.clone(), b.get_address());
	tx.valid_until_block = 0;
	assert!(external.sign_transaction(&tx).await.is_err());
	tx.valid_until_block = 100;
	let mut wallet = Wallet::from_accounts(vec![a.clone()]).unwrap().with_network(42);
	wallet.extra.as_mut().unwrap().insert("network".into(), "4294967296".into());
	assert!(wallet.get_witness(&tx).await.is_err());
	assert!(client.as_ref().take_requests().is_empty());
	tx.add_witness(sign(&tx, &a));
	tx.script.push(0x40);
	assert!(external.sign_transaction(&tx).await.is_err());
	a.is_locked = true;
	let locked = LocalWallet::new_with_signer(a.clone(), a.get_address());
	assert!(locked.sign_message(b"test").await.is_err());
}

#[tokio::test]
async fn malformed_standard_witnesses_fail_before_rpc_and_custom_scripts_need_no_magic() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let a = Account::create().unwrap();
	let mut tx = unsigned(&client, &[&a]);
	let w = sign(&tx, &a);
	tx.add_witness(Witness::from_scripts(vec![0], w.verification_script().to_vec()));
	assert!(client.send_transaction(tx.clone()).await.is_err());
	assert!(provider.take_requests().is_empty());
	let script = vec![0x11];
	tx.signers = vec![
		AccountSigner::called_by_entry_hash160(ScriptHash::from_script(&script))
			.unwrap()
			.into(),
	];
	tx.witnesses = vec![Witness::from_scripts(vec![], script)];
	let hash = tx.tx_id().unwrap();
	provider.push_result("getblockcount", json!(100));
	provider.push_result("sendrawtransaction", json!({"hash":hash}));
	assert_eq!(client.send_transaction(tx).await.unwrap(), hash);
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(methods, ["getblockcount", "sendrawtransaction"]);
}

#[test]
fn offline_signatures_follow_signer_order_and_survive_wire_roundtrip() {
	let client = client();
	let a = Account::create().unwrap();
	let b = Account::create().unwrap();
	let mut tx = unsigned(&client, &[&a, &b]);
	tx.network = None;
	let payload = tx.get_hash_data_for_network(MAGIC).unwrap();
	let external = |a: &Account| {
		let key = a.key_pair().as_ref().unwrap();
		(key.public_key_ref(), KeyPairExt::sign(key, &payload).unwrap())
	};
	let (ka, sa) = external(&a);
	let (kb, sb) = external(&b);
	assert!(tx.add_single_sig_witness(MAGIC, &kb, &sb).is_err());
	assert!(tx.add_single_sig_witness(MAGIC + 1, &ka, &sa).is_err());
	assert!(tx.witnesses.is_empty());
	tx.add_single_sig_witness(MAGIC, &ka, &sa).unwrap();
	assert!(tx.verify_witnesses(MAGIC).is_err());
	tx.sys_fee += 1;
	let fresh = KeyPairExt::sign(
		b.key_pair().as_ref().unwrap(),
		&tx.get_hash_data_for_network(MAGIC).unwrap(),
	)
	.unwrap();
	assert!(tx.add_single_sig_witness(MAGIC, &kb, &fresh).is_err());
	assert_eq!(tx.witnesses.len(), 1);
	tx.sys_fee -= 1;
	tx.add_single_sig_witness(MAGIC, &kb, &sb).unwrap();
	assert!(tx.add_single_sig_witness(MAGIC, &kb, &sb).is_err());
	let raw = tx.try_to_array().unwrap();
	let mut restored = Transaction::<MockProvider>::from_bytes(&raw).unwrap();
	assert_eq!(
		restored.verify_witnesses(MAGIC).unwrap(),
		[WitnessVerification::SingleSignature; 2]
	);
	assert!(restored.verify_witnesses(MAGIC + 1).is_err());
	restored.script.push(0x40);
	assert!(restored.verify_witnesses(MAGIC).is_err());
	tx.witnesses.swap(0, 1);
	assert!(tx.verify_witnesses(MAGIC).unwrap_err().to_string().contains("Witness 0"));
	assert!(client.as_ref().take_requests().is_empty());
}

#[tokio::test]
async fn typed_broadcast_uses_the_destination_network_and_preserves_tracking_on_failure() {
	let origin = client();
	let other = client_on(MAGIC + 1);
	let a = Account::create().unwrap();
	let mut tx = unsigned(&origin, &[&a]);
	tx.add_witness(sign(&tx, &a));
	let hash = tx.tx_id().unwrap();
	let err = other.send_transaction(tx.clone()).await.unwrap_err();
	assert!(err.to_string().contains("signature does not match"), "{err}");
	assert!(origin.as_ref().take_requests().is_empty());
	assert_eq!(other.as_ref().take_requests().len(), 1);
	let provider = origin.as_ref();
	provider.push_result("getblockcount", json!(10));
	provider.push_result("sendrawtransaction", json!({"hash": hash}));
	assert_eq!(tx.send_tx().await.unwrap().hash, hash);
	assert_eq!(origin.send_transaction(tx.clone()).await.unwrap(), hash);
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(
		methods,
		[
			"getversion",
			"getblockcount",
			"sendrawtransaction",
			"getblockcount",
			"sendrawtransaction"
		]
	);
	tx.nonce += 1;
	assert!(tx.send_tx().await.is_err());
	assert_eq!(tx.submitted_hash(), Some(hash));
	assert!(provider.take_requests().is_empty());
}

#[test]
fn malformed_or_missing_standard_invocations_are_rejected() {
	let client = client();
	let a = Account::create().unwrap();
	let mut tx = unsigned(&client, &[&a]);
	let w = sign(&tx, &a);
	let sig = w.invocation_script();
	let mut malformed = sig.to_vec();
	malformed[0] = 0;
	for invocation in [vec![], malformed, sig[1..].to_vec(), sig.repeat(2)] {
		tx.witnesses = vec![Witness::from_scripts(invocation, w.verification_script().to_vec())];
		assert!(tx.verify_witnesses(MAGIC).is_err());
	}
	tx.witnesses = vec![Witness::default()];
	assert!(tx.verify_witnesses(MAGIC).is_err());
}

#[test]
fn multisig_accepts_skipped_participants_but_rejects_reordering_and_repetition() {
	let client = client();
	let keys = [(); 3].map(|_| KeyPair::generate().unwrap());
	let mut public = keys.each_ref().map(|k| k.public_key_ref());
	let account = Account::multi_sig_from_public_keys(&mut public, 2).unwrap();
	let script = account.verification_script().as_ref().unwrap();
	let ordered = script.get_public_keys().unwrap();
	let mut tx = unsigned(&client, &[&account]);
	let data = tx.get_hash_data_for_network(MAGIC).unwrap();
	let signatures = [2, 0].map(|i| {
		let key = keys.iter().find(|k| k.public_key_ref() == ordered[i]).unwrap();
		(key.public_key_ref(), KeyPairExt::sign(key, &data).unwrap())
	});
	tx.add_multi_sig_witness(MAGIC, script, &signatures).unwrap();
	let result = tx.verify_witnesses(MAGIC).unwrap();
	assert_eq!(result, [WitnessVerification::MultiSignature { threshold: 2, participants: 3 }]);
	assert!(result[0].signatures_verified());
	let w = tx.witnesses.pop().unwrap();
	let bytes = w.invocation_script();
	let (first, last) = bytes.split_at(bytes.len() / 2);
	for invalid in
		[first.to_vec(), first.repeat(2), [last, first].concat(), [first, last, last].concat()]
	{
		tx.witnesses = vec![Witness::from_scripts(invalid, w.verification_script().to_vec())];
		assert!(tx.verify_witnesses(MAGIC).is_err());
	}
}

#[test]
fn n3_script_builders_validate_keys_before_mutating_participant_order() {
	use crate::builder::{
		ScriptBuilder, ScriptBuilderExt, VerificationScript, try_public_keys_to_scripthash,
	};
	use neo3_cryptography::{ECCurve, ECPoint};
	let key = KeyPair::generate().unwrap().public_key_ref();
	let mut edwards = [0x66; 32];
	edwards[0] = 0x58;
	let invalid = [
		ECPoint::infinity(ECCurve::Secp256r1),
		ECPoint::decode_ed25519(&edwards).unwrap(),
		ECPoint::decode_secp256k1(
			&hex::decode("0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
				.unwrap(),
		)
		.unwrap(),
	];
	for other in invalid {
		assert!(VerificationScript::try_from_public_key(&other).is_err());
		assert!(Account::from_public_key(&other).is_err());
		let mut keys = [key.clone(), other];
		let before = keys.clone();
		assert!(ScriptBuilder::build_multi_sig_script(&mut keys, 1).is_err());
		assert!(try_public_keys_to_scripthash(&mut keys, 1).is_err());
		assert!(Account::multi_sig_from_public_keys(&mut keys, 1).is_err());
		assert_eq!(keys, before);
	}
	let mut keys = [key.clone(), key];
	assert!(ScriptBuilder::build_multi_sig_script(&mut keys, 2).is_err());
	assert!(try_public_keys_to_scripthash(&mut keys, 2).is_err());
	keys[1] = KeyPair::generate().unwrap().public_key_ref();
	let script = ScriptBuilder::build_multi_sig_script(&mut keys, 2).unwrap();
	assert_eq!(
		try_public_keys_to_scripthash(&mut keys, 2).unwrap(),
		ScriptHash::from_script(&script)
	);
}

#[test]
fn contract_checks_are_distinct_from_local_signature_verification() {
	let client = client();
	let script = vec![0x11];
	let hash = ScriptHash::from_script(&script);
	let params = vec![ContractParameter::integer(2.into())];
	let mut tx = unsigned(&client, &[]);
	tx.signers = vec![
		ContractSigner::called_by_entry(H160::from_low_u64_be(7), &params).into(),
		AccountSigner::called_by_entry_hash160(hash).unwrap().into(),
	];
	tx.witnesses = vec![
		Witness::create_contract_witness(params).unwrap(),
		Witness::from_scripts(vec![], script),
	];
	let report = tx.verify_witnesses(MAGIC).unwrap();
	assert_eq!(report, [WitnessVerification::DeployedContract, WitnessVerification::CustomScript]);
	assert!(!report.into_iter().any(WitnessVerification::signatures_verified));
	tx.witnesses[0] = Witness::default();
	assert!(tx.verify_witnesses(MAGIC).is_err());
}
