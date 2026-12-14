use super::*;

#[tokio::test]
async fn send_raw_checks_input_and_node_hash_and_preserves_wire_bytes() {
	use neo3::{
		neo_builder::{AccountSigner, Transaction, Witness},
		neo_clients::{MockProvider, RpcClient},
	};
	use serde_json::json;

	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = Transaction::<MockProvider>::new();
	tx.script = vec![0x40];
	tx.signers
		.push(AccountSigner::none_hash160(H160::from_low_u64_be(1)).unwrap().into());
	tx.valid_until_block = 100;
	tx.witnesses.push(Witness::default());
	let hash = tx.tx_id().unwrap();
	let bytes = tx.try_to_array().unwrap();
	let input = format!("0X{}", hex::encode(&bytes));
	for bad in ["0x", "ff", "0xZZ", &format!("{input}00")] {
		assert!(submit_raw_transaction(&client, bad).await.is_err());
	}
	assert!(provider.take_requests().is_empty());
	provider.push_result("getblockcount", json!(101));
	let expired = submit_raw_transaction(&client, &input).await.unwrap_err().to_string();
	assert!(expired.contains("height 100") && !expired.contains("tx-height"), "{expired}");
	provider.assert_request("getblockcount", json!([])).unwrap();
	assert!(provider.take_requests().is_empty());
	provider.push_result("getblockcount", json!(100));
	let params = json!([STANDARD.encode(&bytes)]);
	provider.push_result_with_params("sendrawtransaction", params.clone(), json!({"hash":hash}));
	assert_eq!(submit_raw_transaction(&client, &input).await.unwrap().hash, hash);
	provider.push_result_with_params("sendrawtransaction", params, json!({"hash":H256::zero()}));
	let err = submit_raw_transaction(&client, &input).await.unwrap_err();
	assert!(err.to_string().contains(&format!("{hash:#x}")));
	assert_eq!(
		provider.take_requests().into_iter().map(|r| r.0).collect::<Vec<_>>(),
		["getblockcount", "sendrawtransaction", "getblockcount", "sendrawtransaction"]
	);
	provider.push_result_with_params(
		"sendrawtransaction",
		json!([STANDARD.encode(&bytes)]),
		json!({}),
	);
	let err = submit_raw_transaction(&client, &input).await.unwrap_err().to_string();
	assert!(err.contains(&format!("tx-height --hash {hash:#x}")), "{err}");
}

#[tokio::test]
async fn export_stops_before_writing_a_gap_or_wrong_block() {
	use neo3::neo_clients::{MockProvider, RpcClient};
	use serde_json::json;

	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().to_path_buf();
	provider.push_result("getblockcount", json!(4));
	let hash = H256::zero();
	let block = json!({
		"hash":hash, "size":123, "version":0, "previousblockhash":hash,
		"merkleroot":hash, "time":1000, "nonce":"0", "index":1,
		"nextconsensus":"test", "confirmations":1, "tx":[]
	});
	provider.push_result_with_params("getblock", json!([1, 1]), block.clone());
	let failure = export_blocks(&client, path.clone(), 1, None, 1, false).await.unwrap_err();
	assert!(failure.to_string().contains("stopped at block 2 after 1"));
	assert!(path.join("block_1.json").is_file());
	assert!(!path.join("block_2.json").exists());
	assert_eq!(provider.take_requests().len(), 3);
	provider.push_result_with_params("getblock", json!([2, 1]), block);
	assert!(export_blocks(&client, path.clone(), 2, Some(2), 1, false).await.is_err());
	assert!(!path.join("block_2.json").exists());
}

#[test]
fn failed_export_keeps_the_previous_file_and_removes_staging_files() {
	let dir = tempfile::tempdir().unwrap();
	let file = dir.path().join("block_1.json");
	std::fs::write(&file, b"original").unwrap();
	let invalid = std::collections::BTreeMap::from([((1, 2), "invalid JSON key")]);
	assert!(write_export(&file, &invalid).is_err());
	assert_eq!(std::fs::read(&file).unwrap(), b"original");
	assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn export_stops_at_a_disconnected_parent_without_overwriting_the_next_file() {
	use neo3::neo_clients::{MockProvider, RpcClient};
	use serde_json::json;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let dir = tempfile::tempdir().unwrap();
	let file = dir.path().join("block_2.json");
	std::fs::write(&file, b"previous").unwrap();
	provider.push_result("getblockcount", json!(3));
	for index in [1u8, 2] {
		provider.push_result_with_params(
			"getblock",
			json!([index, 1]),
			json!({
				"hash":H256::repeat_byte(index), "size":123, "version":0, "previousblockhash":H256::zero(),
				"merkleroot":H256::zero(), "time":1000, "nonce":"0", "index":index,
				"nextconsensus":"test", "confirmations":1, "tx":[]
			}),
		);
	}
	let err = export_blocks(&client, dir.path().to_owned(), 1, None, 1, false)
		.await
		.unwrap_err();
	assert!(err.to_string().contains("previous hash"), "{err}");
	assert_eq!(std::fs::read(file).unwrap(), b"previous");
}

#[test]
fn export_bounds_are_inclusive_and_must_exist() {
	assert_eq!(export_end(0, None, 1).unwrap(), 0);
	assert_eq!(export_end(1, Some(2), 3).unwrap(), 2);
	assert!(export_end(0, None, 0).is_err());
	assert!(export_end(2, Some(1), 5).is_err());
	assert!(export_end(0, Some(u32::MAX), u32::MAX).is_err());
}

#[test]
fn hashes_round_trip_without_truncation() {
	let hash = H256::repeat_byte(0x42);
	for prefix in ["", "0x", "0X"] {
		let text = format!("{prefix}{hash:x}");
		assert_eq!(text.parse::<BlockId>().unwrap(), BlockId::Hash(hash));
		assert_eq!(parse_h256(&text, "transaction hash").unwrap(), hash);
	}
	assert!(parse_h256("0x12", "transaction hash").is_err());
}
