use super::*;
use crate::{
	builder::{AccountSigner, SignerTrait, Witness, WitnessScope},
	config::NeoConstants,
	neo_builder::{OracleResponse, OracleResponseCode},
	neo_clients::{MockClient, MockProvider},
	neo_protocol::{Account, RawTransaction},
};
use primitive_types::{H160, H256};
use std::sync::Arc;
use tokio::sync::Mutex;

fn transaction_with_attribute(
	attribute: TransactionAttribute,
) -> Transaction<'static, MockProvider> {
	let mut tx = Transaction::<MockProvider>::new();
	tx.attributes = vec![attribute];
	tx
}

#[tokio::test]
async fn transaction_script_limit_is_checked_before_rpc_and_encoding() {
	use crate::builder::TransactionBuilder;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	tx.script = vec![0x40; u16::MAX as usize];
	let raw = tx.try_to_unsigned_array().unwrap();
	assert_eq!(Transaction::<MockProvider>::from_unsigned_bytes(&raw).unwrap().script, tx.script);
	assert!(tx.prepare_broadcast().is_ok());
	let builder = TransactionBuilder::with_client(&client)
		.set_signers(tx.signers.clone())
		.unwrap();
	assert!(builder.clone().extend_script(tx.script.clone()).is_ready());
	tx.script.push(0x40);
	let builder = builder.extend_script(tx.script.clone());
	assert!(matches!(builder.validate(), Err(TransactionError::TxTooLarge)));
	assert!(matches!(builder.get_unsigned_tx().await, Err(TransactionError::TxTooLarge)));
	assert!(matches!(tx.try_to_array(), Err(TransactionError::TxTooLarge)));
	assert!(matches!(tx.try_to_unsigned_array(), Err(TransactionError::TxTooLarge)));
	assert!(matches!(tx.send_tx().await, Err(TransactionError::TxTooLarge)));
	assert!(provider.take_requests().is_empty());
}

#[test]
fn unsigned_bytes_require_exact_canonical_payload() {
	let mut raw = vec![0; 21];
	raw.extend_from_slice(&50u32.to_le_bytes());
	raw.extend_from_slice(&[1, 1]);
	raw.extend_from_slice(&[0; 19]);
	raw.extend_from_slice(&[0, 0, 1, 0x40]);
	let decode = Transaction::<MockProvider>::from_unsigned_bytes;
	let tx = decode(&raw).unwrap();
	assert!(tx.witnesses.is_empty());
	assert_eq!(tx.try_to_unsigned_array().unwrap(), raw);
	assert_eq!(
		format!("{:#x}", transaction_id_from_unsigned(&raw)),
		"0x133e0de691b1709179364c0b7c3b13943f7fc372e1ecb20ada4036bdf11710a0"
	);
	for end in 0..raw.len() {
		assert!(decode(&raw[..end]).is_err());
	}
	assert!(decode(&tx.try_to_array().unwrap()).is_err());
	raw.splice(25..26, [0xfd, 1, 0]);
	assert!(decode(&raw).is_err());
}

fn transaction_with_signer(signer: Signer) -> Transaction<'static, MockProvider> {
	let mut tx = Transaction::<MockProvider>::new();
	tx.signers = vec![signer];
	tx
}

fn transaction_with_witness(witness: Witness) -> Transaction<'static, MockProvider> {
	let mut tx = Transaction::<MockProvider>::new();
	tx.witnesses = vec![witness];
	tx
}

#[test]
fn test_transaction_equality_distinguishes_hidden_signer_state() {
	let signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
	let tx1 = transaction_with_signer(signer.clone().into());
	let mut tx2 = transaction_with_signer(signer.into());

	if let Signer::AccountSigner(account_signer) = &mut tx2.signers[0] {
		account_signer.get_allowed_contracts_mut().push(H160::zero());
	}

	assert_ne!(tx1, tx2);

	use std::collections::hash_map::DefaultHasher;

	let mut tx1_hasher = DefaultHasher::new();
	tx1.hash(&mut tx1_hasher);
	let mut tx2_hasher = DefaultHasher::new();
	tx2.hash(&mut tx2_hasher);

	assert_ne!(tx1_hasher.finish(), tx2_hasher.finish());
}

#[test]
fn failed_witness_encoding_keeps_the_original_output_intact() {
	let mut tx = transaction_with_witness(Witness::default());
	tx.add_witness(Witness::from_scripts(
		vec![],
		vec![0; NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize + 1],
	));
	let mut writer = Encoder::new();
	writer.write_bytes(&[17, 42]);
	assert!(tx.try_encode(&mut writer).is_err());
	assert_eq!(writer.as_bytes(), [17, 42]);
}

#[test]
fn test_try_to_array_rejects_oversized_witness_invocation_script() {
	let tx = transaction_with_witness(Witness::from_scripts(
		vec![0_u8; NeoConstants::MAX_TRANSACTION_SIZE as usize + 1],
		vec![],
	));

	assert!(matches!(
		tx.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("invocation script")
	));
}

#[test]
fn test_try_to_array_rejects_oversized_oracle_response_attribute() {
	// The canonical result field is raw bytes; the canonical size
	// validation rejects results above `u16::MAX` at encode time.
	let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(OracleResponse::new(
		1,
		OracleResponseCode::Success,
		vec![0_u8; u16::MAX as usize + 1],
	)));

	assert!(matches!(
		tx.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("exceeds maximum length")
	));
}

#[test]
#[should_panic(
	expected = "failed to serialize transaction; use try_to_array for fallible handling"
)]
fn test_to_array_panics_on_oversized_oracle_response_attribute() {
	let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(OracleResponse::new(
		1,
		OracleResponseCode::Success,
		vec![0_u8; u16::MAX as usize + 1],
	)));

	let _ = tx.to_array();
}

#[test]
fn test_try_to_array_rejects_signer_with_too_many_allowed_contracts() {
	let mut signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
	signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
	signer
		.get_allowed_contracts_mut()
		.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

	let tx = transaction_with_signer(signer.into());

	assert!(matches!(
		tx.try_to_array(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("Allowed contracts")
	));
}

#[test]
fn invalid_signers_cannot_be_hashed_or_submitted_for_pricing() {
	let mut signer = AccountSigner::none_hash160(H160::zero()).unwrap();
	signer.set_scope(WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY);
	let tx = transaction_with_signer(signer.into());
	assert!(tx.tx_id().is_err());
	assert!(tx.try_to_array().is_err());
	let builder = crate::builder::TransactionBuilder::<MockProvider>::default()
		.set_script(Some(vec![1]))
		.set_signers(tx.signers);
	assert!(builder.and_then(|builder| builder.validate()).is_err());
}

#[test]
fn transaction_json_round_trip_preserves_wire_bytes_and_id() {
	use crate::builder::ContractSigner;
	let mut account = Account::from(H160::from_low_u64_be(1));
	account.label = Some("local label".into());
	let mut signer = AccountSigner::called_by_entry(&account).unwrap();
	signer.set_allowed_contracts(vec![H160::from_low_u64_be(2)]).unwrap();
	let mut tx = transaction_with_signer(signer.into());
	tx.signers
		.push(ContractSigner::called_by_entry(H160::from_low_u64_be(3), &[]).into());
	tx.sys_fee = 9_007_199_254_740_993;
	tx.net_fee = 42;
	tx.nonce = u32::MAX;
	tx.valid_until_block = 50;
	tx.script = vec![0, 255, 1];
	tx.attributes.push(TransactionAttribute::HighPriority);
	tx.witnesses.push(Witness::from_scripts(vec![1, 2], vec![3, 4]));
	tx.witnesses.push(Witness::from_scripts(vec![], vec![]));
	let json = serde_json::to_value(&tx).unwrap();
	assert_eq!(json["script"], "AP8B");
	assert_eq!(json["sysfee"], "9007199254740993");
	assert_eq!(json["netfee"], "42");
	assert_eq!(json["signers"][0]["account"], serde_json::json!(H160::from_low_u64_be(1)));
	assert_eq!(json["signers"][1]["account"], serde_json::json!(H160::from_low_u64_be(3)));
	assert!(!json.to_string().contains("local label"));
	assert!(!json.to_string().contains("verify_params"));
	let restored: Transaction<'static, MockProvider> = serde_json::from_value(json).unwrap();
	assert_eq!(restored.tx_id().unwrap(), tx.tx_id().unwrap());
	assert_eq!(restored.try_to_array().unwrap(), tx.try_to_array().unwrap());
	assert!(restored.signers.iter().all(|s| matches!(s, Signer::TransactionSigner(_))));
	assert!(restored.network.is_none());
}

#[test]
fn transaction_json_reads_rpc_and_older_sdk_representations() {
	use crate::builder::TransactionSigner;
	let hash = H160::from_low_u64_be(17);
	let raw = TransactionSigner::new(hash, WitnessScope::CALLED_BY_ENTRY).unwrap();
	let account = AccountSigner::called_by_entry(&Account::from(hash)).unwrap();
	let mut value = serde_json::json!({
		"version":0,"nonce":1,"validuntilblock":2,"sysfee":5,"netfee":"4","size":100,
		"script":"AP8B","attributes":[],"witnesses":[]
	});
	for signer in [
		serde_json::json!(raw),
		serde_json::json!({"TransactionSigner":raw}),
		serde_json::json!(account),
	] {
		value["signers"] = serde_json::json!([signer]);
		for script in [serde_json::json!("AP8B"), serde_json::json!([0, 255, 1])] {
			value["script"] = script;
			let tx: Transaction<'static, MockProvider> =
				serde_json::from_value(value.clone()).unwrap();
			assert_eq!(*tx.signers[0].get_signer_hash(), hash);
			assert_eq!(tx.script, [0, 255, 1]);
			assert_eq!((tx.sys_fee, tx.net_fee), (5, 4));
		}
	}
}

#[test]
fn test_deserialize_rejects_missing_script_field() {
	let value = serde_json::json!({
		"version": 0,
		"nonce": 1,
		"validuntilblock": 1,
		"signers": [],
		"size": 0,
		"sysfee": "0",
		"netfee": "0",
		"attributes": [],
		"witnesses": []
	});

	let result = serde_json::from_value::<Transaction<'static, MockProvider>>(value);
	assert!(result.is_err());
}

#[test]
fn test_deserialize_rejects_non_string_script_field() {
	let value = serde_json::json!({
		"version": 0,
		"nonce": 1,
		"validuntilblock": 1,
		"signers": [],
		"size": 0,
		"sysfee": "0",
		"netfee": "0",
		"attributes": [],
		"script": 123,
		"witnesses": []
	});

	let result = serde_json::from_value::<Transaction<'static, MockProvider>>(value);
	assert!(result.is_err());
}

#[tokio::test]
async fn tracking_scans_only_requested_indices_and_stops_at_inclusion() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = submit_fixture(&client, 42).await;
	let hash = tx.tx_id().unwrap();
	provider.push_result("getblockcount", json!(50));
	provider.push_result_with_params(
		"getblock",
		json!([42, 1]),
		json!({"index":42, "merkleroot":"00".repeat(32),"tx":[]}),
	);
	provider.push_result_with_params(
		"getblock",
		json!([43, 1]),
		json!({"index":43, "merkleroot":hash,"tx":[{"hash":hash}]}),
	);
	tx.track_tx(3).await.unwrap();
	provider.assert_request("getblockcount", json!([])).unwrap();
	provider.assert_request("getblock", [42, 1]).unwrap();
	provider.assert_request("getblock", [43, 1]).unwrap();
	assert!(provider.take_requests().is_empty());
	assert!(
		matches!(tx.track_tx(1).await, Err(TransactionError::NotIncluded {hash: h, first_block:42, last_block:42}) if h==hash)
	);
	provider.push_result_with_params(
		"getblock",
		json!([42, 1]),
		json!({"index":44, "merkleroot":hash,"tx":[{"hash":hash}]}),
	);
	assert!(tx.track_tx(1).await.unwrap_err().to_string().contains("received block 44"));
}

fn broadcast_fixture(client: &RpcClient<MockProvider>) -> Transaction<'_, MockProvider> {
	Transaction {
		network: Some(client),
		script: vec![0x40],
		valid_until_block: 100,
		signers: vec![AccountSigner::none_hash160(H160::from_low_u64_be(8)).unwrap().into()],
		witnesses: vec![Witness::default()],
		..Default::default()
	}
}

#[tokio::test]
async fn offline_multisig_uses_frozen_transaction_and_matches_builder_signature_order() {
	use crate::{
		builder::TransactionBuilder,
		crypto::{KeyPair, KeyPairExt},
		neo_clients::node_version_json,
		neo_protocol::AccountTrait,
	};
	use serde_json::json;
	let provider = MockProvider::new();
	provider.push_result("getversion", node_version_json());
	provider.push_result(
		"invokescript",
		json!({
			"script":"EQ==","state":"HALT","gasconsumed":"30","exception":null,"stack":[]
		}),
	);
	provider.push_result("calculatenetworkfee", json!({"networkfee":500}));
	let client = RpcClient::new(provider.clone());
	let magic = client.network().await.unwrap();
	let a = KeyPair::generate().unwrap();
	let b = KeyPair::generate().unwrap();
	let mut keys = [a.public_key_ref(), b.public_key_ref()];
	let account = Account::multi_sig_from_public_keys(&mut keys, 2).unwrap();
	let script = account.verification_script().as_ref().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x11])
		.valid_until_block(100)
		.unwrap()
		.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()])
		.unwrap();
	let unsigned = builder.clone().get_unsigned_tx().await.unwrap();
	let hash = unsigned.tx_id().unwrap();
	let data = unsigned.get_hash_data().await.unwrap();
	let mut offline: Transaction<'_, MockProvider> =
		serde_json::from_slice(&serde_json::to_vec(&unsigned).unwrap()).unwrap();
	assert!(offline.network.is_none());
	assert_eq!(offline.get_hash_data_for_network(magic).unwrap(), data);
	assert_eq!(&data[..4], &magic.to_le_bytes());
	assert!(data[4..].iter().rev().eq(hash.as_bytes()));
	let signatures = vec![
		(b.public_key_ref(), KeyPairExt::sign(&b, &data).unwrap()),
		(a.public_key_ref(), KeyPairExt::sign(&a, &data).unwrap()),
	];
	provider.take_requests();
	assert!(offline.add_multi_sig_witness(magic ^ 1, script, &signatures).is_err());
	assert!(offline.add_multi_sig_witness(magic, script, &signatures[..1]).is_err());
	let wrong = VerificationScript::try_from_multi_sig(&mut keys, 1).unwrap();
	assert!(offline.add_multi_sig_witness(magic, &wrong, &signatures).is_err());
	offline.net_fee += 1;
	assert!(offline.add_multi_sig_witness(magic, script, &signatures).is_err());
	offline.net_fee -= 1;
	assert!(offline.witnesses.is_empty());
	offline.add_multi_sig_witness(magic, script, &signatures).unwrap();
	assert!(offline.add_multi_sig_witness(magic, script, &signatures).is_err());
	assert_eq!(offline.witnesses.len(), 1);
	assert_eq!(offline.tx_id().unwrap(), hash);
	assert!(provider.take_requests().is_empty());
	let builder = builder.set_multi_sig_signatures(&account.get_script_hash(), signatures);
	let signed = builder.clone().sign().await.unwrap();
	assert_eq!(signed.try_to_array().unwrap(), offline.try_to_array().unwrap());
	provider.push_result("calculatenetworkfee", json!({"networkfee":501}));
	assert!(matches!(builder.sign().await, Err(BuilderError::SignerConfiguration(_))));
}

#[test]
fn oracle_result_must_be_empty_unless_the_request_succeeded() {
	let client = RpcClient::new(MockProvider::new());
	let mut tx = broadcast_fixture(&client);
	let invalid = TransactionAttribute::OracleResponse(OracleResponse::new(
		7,
		OracleResponseCode::NotFound,
		vec![1],
	));
	assert!(invalid.try_size().is_err());
	assert!(invalid.try_to_bytes().is_err());
	tx.attributes.push(invalid);
	assert!(tx.try_to_array().is_err());
	assert!(tx.tx_id().is_err());
	assert!(tx.prepare_broadcast().is_err());
	tx.attributes[0] = TransactionAttribute::OracleResponse(OracleResponse::new(
		7,
		OracleResponseCode::NotFound,
		vec![],
	));
	let bytes = tx.try_to_array().unwrap();
	let restored = Transaction::<MockProvider>::from_bytes(&bytes).unwrap();
	assert_eq!(restored.attributes, tx.attributes);
}

#[test]
fn exact_transaction_import_checks_boundaries_and_preserves_stream_decoding() {
	let client = RpcClient::new(MockProvider::new());
	let tx = broadcast_fixture(&client);
	let bytes = tx.try_to_array().unwrap();
	let parsed = Transaction::<MockProvider>::from_bytes(&bytes).unwrap();
	assert!(parsed.network.is_none());
	assert_eq!(parsed.size as usize, bytes.len());
	assert_eq!(parsed.tx_id().unwrap(), tx.tx_id().unwrap());
	assert_eq!(parsed.try_to_array().unwrap(), bytes);
	for end in 0..bytes.len() {
		assert!(Transaction::<MockProvider>::from_bytes(&bytes[..end]).is_err());
	}

	let pair = bytes.repeat(2);
	assert!(Transaction::<MockProvider>::from_bytes(&pair).is_err());
	let mut reader = Decoder::new(&pair);
	for _ in 0..2 {
		let decoded = Transaction::<MockProvider>::decode(&mut reader).unwrap();
		assert_eq!(decoded.tx_id().unwrap(), tx.tx_id().unwrap());
	}
	assert!(reader.remaining_slice().is_empty());

	let mut padded = bytes;
	// The signer count immediately follows the 25-byte fixed header.
	padded.splice(25..26, [0xfd, 1, 0]);
	assert!(Transaction::<MockProvider>::from_bytes(&padded).is_err());
	let oversized = vec![0; NeoConstants::MAX_TRANSACTION_SIZE as usize + 1];
	assert!(matches!(
		Transaction::<MockProvider>::from_bytes(&oversized),
		Err(TransactionError::TxTooLarge)
	));
}

#[tokio::test]
async fn typed_submission_rejects_malformed_transactions_before_any_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for case in 0..10 {
		let mut tx = broadcast_fixture(&client);
		match case {
			0 => {
				tx.signers.clear();
				tx.witnesses.clear();
			},
			1 => tx.witnesses.clear(),
			2 => tx.script.clear(),
			3 => tx.version = 1,
			4 => tx.sys_fee = -1,
			5 => tx.net_fee = -1,
			6 => {
				tx.sys_fee = i64::MAX;
				tx.net_fee = 1;
			},
			7 => tx.valid_until_block = 0,
			8 => tx.attributes = vec![TransactionAttribute::HighPriority; 2],
			_ => {
				tx.attributes = vec![
					TransactionAttribute::HighPriority;
					NeoConstants::MAX_TRANSACTION_ATTRIBUTES as usize
				]
			},
		}
		assert!(tx.send_tx().await.is_err(), "{case}");
		assert!(client.send_transaction(tx).await.is_err(), "{case}");
		assert!(provider.take_requests().is_empty(), "case {case} contacted the node");
	}
}

async fn submit_fixture<'a>(
	client: &'a RpcClient<MockProvider>,
	start: u32,
) -> Transaction<'a, MockProvider> {
	let mut tx = broadcast_fixture(client);
	let provider = client.as_ref();
	provider.push_result("getblockcount", start.into());
	provider.push_result("sendrawtransaction", serde_json::json!({"hash":tx.tx_id().unwrap()}));
	tx.send_tx().await.unwrap();
	provider.take_requests();
	tx
}

#[tokio::test]
async fn tracking_never_accepts_a_block_after_expiry() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = submit_fixture(&client, 99).await;
	provider.push_result("getblockcount", json!(102));
	for index in 99..=100 {
		provider.push_result_with_params(
			"getblock",
			json!([index, 1]),
			json!({"index":index,"merkleroot":"00".repeat(32),"tx":[]}),
		);
	}
	provider.push_result_with_params(
		"getblock",
		json!([101, 1]),
		json!({"index":101,"merkleroot":tx.tx_id().unwrap(),"tx":[{"hash":tx.tx_id().unwrap()}]}),
	);
	let error = tx.track_tx(3).await.unwrap_err();
	assert!(
		matches!(error, TransactionError::TransactionExpired {hash, valid_until_block: 100} if hash == tx.tx_id().unwrap())
	);
	assert_eq!(provider.take_requests().len(), 3);
}

#[tokio::test]
async fn tracking_accepts_inclusion_in_the_last_valid_block() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = submit_fixture(&client, 100).await;
	let hash = tx.submitted_hash().unwrap();
	provider.push_result("getblockcount", json!(103));
	provider.push_result("getblock", json!({"index":100,"merkleroot":hash,"tx":[{"hash":hash}]}));
	assert_eq!(tx.track_tx_with_timeout(u32::MAX, Duration::from_secs(3)).await.unwrap(), 100);
	assert_eq!(provider.take_requests().len(), 2);
}

#[tokio::test]
async fn tracking_timeouts_preserve_the_id_and_bound_idle_polling() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone()).interval(Duration::from_secs(45));
	let tx = submit_fixture(&client, 40).await;
	let id = tx.tx_id().unwrap();
	assert_eq!(client.tracking_idle_timeout(), Duration::from_secs(90));
	for limit in [Duration::ZERO, Duration::from_millis(40)] {
		let error =
			tokio::time::timeout(Duration::from_secs(3), tx.track_tx_with_timeout(5, limit))
				.await
				.unwrap()
				.unwrap_err();
		assert!(
			matches!(error, TransactionError::TrackingTimeout{hash,timeout} if hash==id && timeout==limit)
		);
		assert!(
			matches!(crate::neo_error::unified::NeoError::from(error), crate::neo_error::unified::NeoError::Transaction{tx_hash:Some(hash),..} if hash==format!("{id:#x}"))
		);
		assert_eq!(provider.take_requests().len(), usize::from(!limit.is_zero()));
	}
}

#[tokio::test]
async fn tracking_retry_after_a_lost_reply_keeps_the_original_range() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	let hash = tx.tx_id().unwrap();
	provider.push_result("getblockcount", json!(40));
	provider.push_result("sendrawtransaction", json!({"invalid":"response"}));
	assert!(tx.send_tx().await.is_err());
	assert_eq!(tx.uncertain_submission(), Some(hash));
	provider.push_result("getblockcount", json!(80));
	provider.push_result("sendrawtransaction", json!({"hash":hash}));
	tx.send_tx().await.unwrap();
	assert_eq!(tx.uncertain_submission(), None);
	provider.push_result("getblock", json!({"index":40,"merkleroot":hash,"tx":[{"hash":hash}]}));
	assert_eq!(tx.track_tx_with_timeout(1, Duration::from_secs(3)).await.unwrap(), 40);
	assert_eq!(tx.submitted_hash(), Some(hash));
	let restored: Transaction<'_, MockProvider> =
		serde_json::from_value(serde_json::to_value(&tx).unwrap()).unwrap();
	assert!(restored.submitted_hash().is_none());
}

#[tokio::test]
async fn broadcast_only_accepts_duplicate_codes_from_the_submission_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	let error = |code| crate::neo_clients::JsonRpcError {
		code,
		message: "invalid request".into(),
		data: None,
	};
	provider.push_error("getblockcount", error(-501));
	assert!(tx.broadcast(true).await.is_err());
	assert!(tx.submitted_hash().is_none());
	provider.push_result("getblockcount", 40.into());
	for code in [-32601, -32602] {
		provider.push_error("sendrawtransaction", error(code));
		assert!(tx.broadcast(true).await.is_err());
		assert!(tx.submitted_hash().is_none());
	}
}

#[tokio::test]
async fn tracking_an_already_mined_transaction_checks_its_original_block() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	provider.push_result("getblockcount", json!(75));
	provider.push_error(
		"sendrawtransaction",
		crate::neo_clients::JsonRpcError {
			code: -501,
			message: "already on chain".into(),
			data: None,
		},
	);
	assert!(tx.send_tx().await.is_err());
	provider.take_requests();
	let hash = tx.tx_id().unwrap();
	provider.push_result_with_params("gettransactionheight", json!([hex::encode(hash)]), json!(60));
	provider.push_result_with_params(
		"getblock",
		json!([60, 1]),
		json!({"index":60,"merkleroot":hash,"tx":[{"hash":hash}]}),
	);
	provider.push_result("getblockcount", json!(76));
	tx.track_tx(1).await.unwrap();
	assert_eq!(provider.take_requests().len(), 2);
	provider.push_result_with_params(
		"getblock",
		json!([60, 1]),
		json!({"index":60,"merkleroot":"00".repeat(32),"tx":[]}),
	);
	assert!(tx.track_tx(1).await.is_err());
}

#[tokio::test]
async fn tracking_checks_for_mutation_and_resets_after_a_new_broadcast() {
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = submit_fixture(&client, 40).await;
	tx.nonce += 1;
	let new_hash = tx.tx_id().unwrap();
	provider.push_result("getblockcount", json!(41));
	provider.push_result(
		"getblock",
		json!({"index":40,"merkleroot":new_hash,"tx":[{"hash":new_hash}]}),
	);
	provider.push_result("getapplicationlog", json!({"txid":new_hash,"executions":[]}));
	assert!(
		matches!(tx.track_tx(1).await,Err(TransactionError::TransactionChanged{submitted,current}) if Some(submitted)==tx.submitted_hash() && current==new_hash)
	);
	assert!(matches!(
		tx.get_application_log(&client).await,
		Err(TransactionError::TransactionChanged { .. })
	));
	assert!(provider.take_requests().is_empty());
	provider.push_result("getblockcount", json!(50));
	provider.push_result("sendrawtransaction", json!({"hash":new_hash}));
	tx.send_tx().await.unwrap();
	provider.push_result("getblockcount", json!(51));
	provider.push_result(
		"getblock",
		json!({"index":50,"merkleroot":new_hash,"tx":[{"hash":new_hash}]}),
	);
	tx.track_tx(1).await.unwrap();
}

#[tokio::test]
async fn wrong_broadcast_hash_does_not_enable_tracking() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	provider.push_result("getblockcount", 40.into());
	provider.push_result("sendrawtransaction", serde_json::json!({"hash": H256::zero()}));
	assert!(matches!(
		tx.send_tx().await,
		Err(TransactionError::BroadcastHashMismatch { expected, actual })
			if expected == tx.tx_id().unwrap() && actual == H256::zero()
	));
	assert!(tx.submitted_hash().is_none());
}

#[tokio::test]
async fn transaction_rejects_unrelated_application_logs() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = submit_fixture(&client, 40).await;
	for key in ["txid", "blockhash"] {
		provider.push_result(
			"getapplicationlog",
			serde_json::json!({(key): H256::zero(), "executions":[]}),
		);
		assert!(matches!(
			tx.get_application_log(&client).await,
			Err(TransactionError::IllegalState(message)) if message.contains("does not match transaction")
		));
	}
}

#[tokio::test]
async fn rejected_broadcast_does_not_enable_tracking() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = broadcast_fixture(&client);
	provider.push_result("getblockcount", 40.into());
	provider.push_error(
		"sendrawtransaction",
		crate::neo_clients::JsonRpcError {
			code: -504,
			message: "insufficient fee".into(),
			data: None,
		},
	);
	assert!(matches!(tx.send_tx().await, Err(TransactionError::ProviderError(_))));
	assert!(tx.submitted_hash().is_none());
	assert!(
		tx.track_tx(1)
			.await
			.unwrap_err()
			.to_string()
			.contains("before it has been sent")
	);
	provider.push_result("sendrawtransaction", serde_json::json!({"hash":tx.tx_id().unwrap()}));
	tx.send_tx().await.unwrap();
	provider.push_result("getblockcount", 50.into());
	tx.send_tx().await.unwrap();
	assert_eq!(tx.submission.unwrap().first_block, 40);
}

#[tokio::test]
async fn test_send_tx_rejects_signer_with_too_many_allowed_contracts() {
	let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
	let client: &'static _ = {
		let mut mock_provider = mock_provider.lock().await;
		mock_provider
			.mock_get_block_count(1000)
			.await
			.mock_send_raw_transaction(RawTransaction { hash: H256::zero() })
			.await
			.mount_mocks()
			.await;
		Box::leak(Box::new(mock_provider.into_client()))
	};

	let mut signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
	signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
	signer
		.get_allowed_contracts_mut()
		.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

	let mut tx = transaction_with_signer(signer.into());
	tx.network = Some(client);
	tx.witnesses = vec![Witness::default()];

	assert!(matches!(
		tx.send_tx().await,
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("Allowed contracts")
	));
}

#[test]
fn test_tx_id_rejects_oversized_oracle_response_attribute() {
	let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(OracleResponse::new(
		1,
		OracleResponseCode::Success,
		vec![0_u8; u16::MAX as usize + 1],
	)));

	assert!(matches!(
		tx.tx_id(),
		Err(TransactionError::TransactionConfiguration(message))
			if message.contains("exceeds maximum length")
	));
}

#[test]
fn test_try_to_array_matches_legacy_for_valid_oracle_response_attribute() {
	let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(OracleResponse::new(
		7,
		OracleResponseCode::Success,
		vec![1_u8, 2, 3],
	)));

	assert_eq!(tx.try_to_array().unwrap(), tx.to_array());
}

#[test]
fn test_tx_id_matches_canonical_single_sha256_hash() {
	let tx = transaction_with_attribute(TransactionAttribute::HighPriority);
	use crate::crypto::HashableForVec;
	let encoded = tx.encode_unsigned().unwrap();
	let mut digest = encoded.to_bytes().sha256();
	digest.reverse();
	let id = H256::from_slice(&digest);
	assert_eq!(tx.tx_id().unwrap(), id);

	let mut signed = tx;
	signed.add_witness(Witness::from_scripts(vec![1, 2, 3], vec![4, 5]));
	assert_eq!(signed.tx_id().unwrap(), id);
	assert_eq!(signed.to_canonical().witnesses().len(), 1);
}
