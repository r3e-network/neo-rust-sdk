use super::*;
use crate::{
	ContractManifest, InvocationResult, NefFile, StackItem,
	neo_builder::{
		AccountSigner, OracleResponse, OracleResponseCode, Signer, Transaction,
		TransactionAttribute, TransactionSigner, WitnessScope,
	},
	neo_clients::{APITrait, MockProvider},
	neo_protocol::{Account, AccountTrait, RawTransaction},
	neo_types::ScriptHashExtension,
	prelude::Base64Encode,
};
use primitive_types::H256;
use serde_json::json;
#[tokio::test]
async fn token_reply_checks_requested_account_in_all_lookup_forms() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let user = H160::repeat_byte(1);
	let other = H160::repeat_byte(2).to_address();
	for method in ["getnep17balances", "getnep11balances"] {
		provider.push_result(method, json!({"address":other,"balance":[]}));
	}
	for method in ["getnep17transfers", "getnep11transfers"] {
		provider.push_result(method, json!({"address":other,"sent":[],"received":[]}));
	}
	for error in [
		client.get_nep17_balances(user).await.unwrap_err(),
		client.get_nep11_balances(user).await.unwrap_err(),
		client.get_nep17_transfers(user).await.unwrap_err(),
		client.get_nep17_transfers_from(user, 1).await.unwrap_err(),
		client.get_nep17_transfers_range(user, 1, 2).await.unwrap_err(),
		client.get_nep11_transfers(user).await.unwrap_err(),
		client.get_nep11_transfers_from(user, 1).await.unwrap_err(),
		client.get_nep11_transfers_range(user, 1, 2).await.unwrap_err(),
	] {
		assert_parse_error(error, "address");
	}
	assert_eq!(provider.take_requests().len(), 8);
}

#[tokio::test]
async fn token_reply_rejects_partial_and_invalid_balance_lists() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let user = H160::repeat_byte(1);
	let asset = H160::repeat_byte(3);
	let entry = json!({"assethash":asset,"amount":"2","lastupdatedblock":4});
	for rows in [
		json!(null),
		json!([entry, {}]),
		json!([entry, entry]),
		json!([{"assethash":asset,"amount":"-1","lastupdatedblock":4}]),
	] {
		provider
			.push_result("getnep17balances", json!({"address":user.to_address(),"balance":rows}));
		assert!(
			matches!(client.get_nep17_balances(user).await, Err(ProviderError::ParseError(_))),
			"{rows}"
		);
	}
	for row in [
		json!({"assethash":asset, "tokens":[{}]}),
		json!({"assethash":asset, "decimals":256, "tokens":[]}),
		json!({"assethash":asset, "tokens":[{"tokenid":"02","amount":"-1","lastupdatedblock":4}]}),
	] {
		provider
			.push_result("getnep11balances", json!({"address":user.to_address(),"balance":[row]}));
		assert!(
			matches!(client.get_nep11_balances(user).await, Err(ProviderError::ParseError(_))),
			"{row}"
		);
	}
}

#[tokio::test]
async fn token_reply_checks_the_entire_nft_id_in_balances_and_transfers() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let user = H160::repeat_byte(1);
	let asset = H160::repeat_byte(3);
	for id in ["00fF", "0x00ff", "0x0x00ff", "0x0", " 00ff"] {
		let address = user.to_address();
		provider.push_result(
			"getnep11balances",
			json!({"address":address,"balance":[{
				"assethash":asset,"tokens":[{"tokenid":id,"amount":"1","lastupdatedblock":4}]
			}]}),
		);
		provider.push_result(
			"getnep11transfers",
			json!({"address":address,"sent":[],"received":[{
				"assethash":asset,"tokenid":id,"amount":"1","timestamp":1234,"transferaddress":null,
				"blockindex":4,"transfernotifyindex":1,"txhash":H256::repeat_byte(2)
			}]}),
		);
		let balances = client.get_nep11_balances(user).await;
		let transfers = client.get_nep11_transfers(user).await;
		if matches!(id, "00fF" | "0x00ff") {
			assert_eq!(balances.unwrap().balances[0].tokens[0].token_id, [0, 255]);
			assert_eq!(transfers.unwrap().received[0].token_id, [0, 255]);
		} else {
			assert!(balances.is_err() && transfers.is_err(), "malformed ID {id} was accepted");
		}
	}
}

#[tokio::test]
async fn token_reply_reports_lost_transfers_and_invalid_time_ranges() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let user = H160::repeat_byte(1);
	assert!(client.get_nep17_transfers_range(user, 2, 1).await.is_err());
	assert!(client.get_nep11_transfers_range(user, 2, 1).await.is_err());
	assert!(provider.take_requests().is_empty());
	for (sent, received) in
		[(json!([]), json!(null)), (json!([{}]), json!([])), (json!([]), json!([42]))]
	{
		let reply = json!({"address":user.to_address(),"sent":sent,"received":received});
		provider.push_result("getnep11transfers", reply.clone());
		provider.push_result("getnep17transfers", reply);
		assert!(matches!(
			client.get_nep11_transfers(user).await,
			Err(ProviderError::ParseError(_))
		));
		assert!(matches!(
			client.get_nep17_transfers(user).await,
			Err(ProviderError::ParseError(_))
		));
	}
	provider.push_result(
		"getnep17transfers",
		json!({"address":user.to_address(),"sent":[],"received":[]}),
	);
	assert!(client.get_nep17_transfers_range(user, 42, 42).await.unwrap().sent.is_empty());
	assert_eq!(provider.take_requests().back().unwrap().1, json!([user.to_address(), 42, 42]));
}

fn assert_parse_error(err: ProviderError, expected_fragment: &str) {
	match err {
		ProviderError::ParseError(message) => {
			assert!(
				message.contains(expected_fragment),
				"expected parse error containing '{expected_fragment}', got '{message}'"
			);
		},
		other => panic!("expected parse error, got {other:?}"),
	}
}

fn assert_illegal_state(err: ProviderError, expected_fragment: &str) {
	match err {
		ProviderError::IllegalState(message) => {
			assert!(
				message.contains(expected_fragment),
				"expected illegal state containing '{expected_fragment}', got '{message}'"
			);
		},
		other => panic!("expected illegal state, got {other:?}"),
	}
}

#[tokio::test]
async fn read_only_function_results_without_gas_are_not_free_quotes() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[{"type":"Integer","value":"8"}]}),
	);
	let result = client
		.invoke_function(&H160::zero(), "decimals".into(), vec![], None)
		.await
		.unwrap();
	assert_eq!(result.stack, vec![StackItem::Integer(8)]);
	assert!(result.gas_consumed.is_empty());
	assert!(crate::neo_builder::parse_gas_consumed(&result.gas_consumed).is_err());
}

#[tokio::test]
async fn invalid_parameters_do_not_reach_invocation_endpoints() {
	use crate::neo_types::{ContractParameter as P, ContractParameterExt};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H160::zero();
	let nested = (0..32).fold(P::any(), |value, _| P::array(vec![value]));
	provider.push_result("invokefunction", json!({"state":"HALT","stack":[]}));
	client
		.invoke_function(&hash, "run".into(), vec![nested.clone()], None)
		.await
		.unwrap();
	assert_eq!(provider.take_requests().len(), 1);
	for bad in [
		nested,
		P::map(vec![(P::string("a".into()), P::any()), (P::byte_array(vec![97]), P::any())]),
		P::map(vec![(P::array(vec![]), P::any())]),
		P::integer(num_bigint::BigInt::from(1) << 255usize),
		P::integer(-(num_bigint::BigInt::from(1) << 255usize) - 1),
	] {
		let args = vec![P::any(), P::array(vec![bad])];
		let err = client
			.invoke_function(&hash, "run".into(), args.clone(), None)
			.await
			.unwrap_err();
		assert_parse_error(err, "params[1]");
		assert!(
			client
				.invoke_function_diagnostics(hash, "run".into(), args.clone(), vec![])
				.await
				.is_err()
		);
		assert!(client.invoke_contract_verify(hash, args, vec![]).await.is_err());
		assert!(provider.take_requests().is_empty());
	}
}

#[tokio::test]
async fn closing_a_raw_invocation_releases_all_iterators_together() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut result = InvocationResult::from_rpc_value(
		"invokefunction",
		json!({"state":"HALT","session":"s","stack":[
			{"type":"InteropInterface","id":"a","iterator":[StackItem::Integer(5)]},
			{"type":"InteropInterface","id":"b"},
			{"type":"InteropInterface","iterator":[]}
		]}),
	)
	.unwrap();
	let original = result.clone();
	provider.push_result("terminatesession", json!(false));
	assert!(client.close_invocation_session(&mut result).await.is_err());
	assert_eq!(result, original);
	provider.push_result("terminatesession", json!(true));
	client.close_invocation_session(&mut result).await.unwrap();
	client.close_invocation_session(&mut result).await.unwrap();
	assert!(result.session.is_none());
	assert_eq!(result.iterator_ids, [None, None, None]);
	let prefix = result.iterator_expansion(0).unwrap();
	assert!(prefix.truncated);
	assert_eq!(prefix.values, [StackItem::Integer(5)]);
	assert!(!result.iterator_expansion(2).unwrap().truncated);
	assert_eq!(provider.take_requests().len(), 2);
}

#[tokio::test]
async fn malformed_function_responses_close_their_session() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for malformed in [
		json!({"gasconsumed":1.0}),
		json!({"gasconsumed":-1}),
		json!({"gasconsumed":u64::MAX}),
		json!({"gasconsumed":""}),
		json!({"gasconsumed":"  "}),
		json!({"stack":[{"type":"Integer","value":0.75}]}),
	] {
		let mut response = malformed.clone();
		response["state"] = json!("HALT");
		response["session"] = json!("s1");
		provider.push_result("invokefunction", response);
		provider.push_result("terminatesession", json!(true));
		let err = client
			.invoke_function(&H160::zero(), "method".into(), vec![], None)
			.await
			.unwrap_err();
		assert_parse_error(
			err,
			if malformed.get("stack").is_some() { "stack[0]" } else { "gasconsumed" },
		);
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[0].0, "invokefunction");
		assert_eq!(requests[1], ("terminatesession".into(), json!(["s1"])));
	}
}

#[tokio::test]
async fn completed_invocations_cannot_invent_zero_gas() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for state in ["HALT", "FAULT"] {
		for response in [
			json!({"state":state}),
			json!({"state":state, "gasconsumed":null}),
			json!({"state":state, "gasconsumed":false}),
			json!({"state":state, "gasconsumed":[]}),
		] {
			provider.push_result("invokescript", response.clone());
			let err = client.invoke_script_bytes(&[1], &[]).await.expect_err("missing gas");
			assert!(err.to_string().contains("gasconsumed"), "{response}: {err}");
		}
	}
	for amount in [json!(0), json!("0"), json!(9007199254740993_u64), json!("0.00000001")] {
		provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":amount}));
		let result = client.invoke_script_bytes(&[1], &[]).await.unwrap();
		assert_eq!(
			result.gas_consumed,
			amount.as_str().map(str::to_owned).unwrap_or_else(|| amount.to_string())
		);
	}
}

#[tokio::test]
async fn rpc_invocations_never_return_partial_diagnostics_or_notifications() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H160::from_low_u64_be(17);
	for mut response in [
		json!({"state":"HALT","exception":false}),
		json!({"state":"HALT","notifications":[{"eventname":"Missing contract"}]}),
		json!({"state":"HALT","notifications":{}}),
		json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Changed","key":"AQ=="}]}}),
		json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Added","key":"AQ==","value":null}]}}),
		json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Deleted"}]}}),
		json!({"state":"HALT","diagnostics":{"invokedcontracts":[null]}}),
		json!({"state":"HALT","diagnostics":{"invokedcontracts":[{"hash":hash},{"hash":hash}]}}),
		json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Changed"}]}}),
		json!({"state":"HALT","diagnostics":{"invokedcontracts":{"hash":hash,"call":[null]}}}),
		json!({"state":"HALT","diagnostics":{"invokedcontracts":{"hash":hash,"call":[{"hash":hash,"call":[{}]}]}}}),
	] {
		response["gasconsumed"] = json!("1");
		for method in ["invokescript", "invokefunction", "invokecontractverify"] {
			provider.push_result(method, response.clone());
		}
		assert!(client.invoke_script_bytes(&[1], &[]).await.is_err(), "{response}");
		assert!(client.invoke_script_diagnostics_bytes(&[1], &[]).await.is_err());
		assert!(client.invoke_function(&hash, "method".into(), vec![], None).await.is_err());
		assert!(
			client
				.invoke_function_diagnostics(hash, "method".into(), vec![], vec![])
				.await
				.is_err()
		);
		assert!(client.invoke_contract_verify(hash, vec![], vec![]).await.is_err());
	}
}

#[tokio::test]
async fn application_log_rpc_checks_all_triggers_and_rejects_ambiguous_ids() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H256::from_low_u64_be(42);
	let execution = |trigger: &str| json!({"trigger":trigger,"vmstate":"HALT","gasconsumed":"0"});
	let tx = execution("Application");
	let pre = execution("OnPersist");
	let post = execution("PostPersist");
	for response in [
		json!({"txid":hash,"blockhash":hash,"executions":[]}),
		json!({"txid":hash,"executions":[tx,pre]}),
		json!({"txid":hash,"executions":[execution("Verification")]}),
	] {
		provider.push_result("getapplicationlog", response);
		assert_parse_error(
			client.get_application_log(hash).await.unwrap_err(),
			&format!("{hash:#x}"),
		);
	}
	for response in [
		json!({"blockhash":hash,"executions":[pre,tx]}),
		json!({"blockhash":hash,"executions":[execution("All")]}),
	] {
		provider.push_result("getapplicationlog", response);
		assert_parse_error(
			client.get_block_application_log(hash).await.unwrap_err(),
			&format!("{hash:#x}"),
		);
	}
	provider.push_result("getapplicationlog", json!({"blockhash":hash,"executions":[pre,post]}));
	assert_eq!(client.get_block_application_log(hash).await.unwrap().executions.len(), 2);
}

#[tokio::test]
async fn application_log_rpc_checks_identity_even_for_empty_executions() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H256::from_low_u64_be(0x010203);
	for response in [
		json!({"executions":[]}),
		json!({"blockhash":hash,"executions":[]}),
		json!({"txid":H256::zero(),"executions":[]}),
	] {
		provider.push_result("getapplicationlog", response);
		assert_parse_error(
			client.get_application_log(hash).await.unwrap_err(),
			&format!("{hash:#x}"),
		);
	}
	provider.push_result("getapplicationlog", json!({"txid":hash,"executions":[]}));
	assert_eq!(client.get_application_log(hash).await.unwrap().transaction_hash(), Some(hash));
}

#[tokio::test]
async fn application_log_rpc_distinguishes_block_logs_from_transactions() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H256::from_low_u64_be(0x010203);
	for response in
		[json!({"blockhash":H256::zero(),"executions":[]}), json!({"txid":hash,"executions":[]})]
	{
		provider.push_result("getapplicationlog", response);
		assert_parse_error(
			client.get_block_application_log(hash).await.unwrap_err(),
			&format!("{hash:#x}"),
		);
	}
	provider.push_result("getapplicationlog", json!({"blockhash":hash,"executions":[]}));
	assert!(
		client
			.get_block_application_log(hash)
			.await
			.unwrap()
			.transaction_hash()
			.is_none()
	);
}

#[tokio::test]
async fn storage_rpc_rejects_incomplete_or_nonadvancing_pages() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for response in [
		json!({}),
		json!({"truncated":false}),
		json!({"results":[]}),
		json!({"truncated":true,"results":[]}),
		json!({"truncated":true,"results":[],"next":8}),
		json!({"truncated":true,"results":[],"next":7}),
		json!({"truncated":false,"results":[{"key":"!","value":"AA=="}]}),
		json!({"truncated":false,"results":[{"key":"AA==","value":"?"}]}),
	] {
		provider.push_result("findstorage", response.clone());
		assert!(client.find_storage(H160::zero(), "", 8).await.is_err(), "{response}");
		assert!(client.find_storage_with_id(-5, "", 8).await.is_err(), "{response}");
	}
}

#[tokio::test]
async fn block_hash_lookups_require_a_full_hex_string() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let digits = "AB".repeat(32);
	for value in [
		json!(format!("{}  ", "12".repeat(31))),
		json!(vec![1u8; 32]),
		json!(format!("0x0x{digits}")),
		json!("0x12"),
	] {
		provider.push_result("getblockhash", value.clone());
		provider.push_result("getbestblockhash", value.clone());
		assert!(client.get_block_hash(42).await.is_err(), "{value}");
		assert!(client.get_best_block_hash().await.is_err(), "{value}");
	}
	for prefix in ["", "0x", "0X"] {
		let value = json!(format!("{prefix}{digits}"));
		provider.push_result("getblockhash", value.clone());
		provider.push_result("getbestblockhash", value);
		assert_eq!(client.get_block_hash(42).await.unwrap(), H256::repeat_byte(0xab));
		assert_eq!(client.get_best_block_hash().await.unwrap(), H256::repeat_byte(0xab));
	}
}

#[tokio::test]
async fn mempool_hashes_match_block_hash_format_without_losing_entries() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let id = H256::from_low_u64_be(0xabcdef);
	let upper = format!("{id:#x}").to_uppercase();
	provider.push_result("getrawmempool", json!([upper]));
	assert_eq!(client.get_raw_mem_pool().await.unwrap(), [id]);
	provider.push_result("getrawmempool", json!({"height":1,"verified":[upper],"unverified":[]}));
	assert_eq!(
		client.get_mem_pool().await.unwrap().verified,
		[crate::neo_types::uint256_from_h256(&id)]
	);
	let bad = format!("{}  ", "ab".repeat(31));
	provider.push_result("getrawmempool", json!([id, bad]));
	assert!(client.get_raw_mem_pool().await.is_err());
	provider.push_result("getrawmempool", json!({"height":1,"verified":[id],"unverified":[bad]}));
	assert!(client.get_mem_pool().await.is_err());
}

fn verbose_block() -> serde_json::Value {
	json!({
		"index":42, "hash":H256::from_low_u64_be(17), "size":120, "version":0,
		"previousblockhash":H256::zero(), "merkleroot":H256::zero(), "time":1,
		"nonce":"01", "nextconsensus":"test", "confirmations":1, "tx":[]
	})
}

#[tokio::test]
async fn verbose_block_and_header_must_match_the_requested_identifier() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let hash = H256::from_low_u64_be(17);
	provider.push_result("getblock", verbose_block());
	let mut header = verbose_block();
	header.as_object_mut().unwrap().remove("tx");
	provider.push_result("getblockheader", header);
	for full in [true, false] {
		assert_eq!(client.get_block(hash, full).await.unwrap().index, 42);
		assert_eq!(client.get_block_by_index(42, full).await.unwrap().hash, hash);
		assert_parse_error(client.get_block(H256::zero(), full).await.unwrap_err(), "hash");
		assert_parse_error(client.get_block_by_index(41, full).await.unwrap_err(), "41");
	}
	assert!(client.get_block_header(hash).await.unwrap().transactions.is_none());
}

#[tokio::test]
async fn verbose_block_hashes_check_merkle_order_and_duplicate_leaves() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let [a, b, c] = [1, 2, 3].map(H256::from_low_u64_be);
	// Independent vector: reverse display hashes, SHA256d each pair,
	// duplicate the odd leaf, SHA256d the parents and reverse for display.
	let root = "0xe9ffb584c62449f157c8be88257bd1eebb2d8ef824f5c86b43c4f8fd9e800d6a";
	let block = |ids: &[H256]| json!({"index":42,"merkleroot":root,"tx":ids.iter().map(|hash|json!({"hash":hash})).collect::<Vec<_>>()});
	provider.push_result("getblock", block(&[a, b, c]));
	assert_eq!(client.get_block_transaction_hashes(42).await.unwrap(), [a, b, c]);
	for bad in [block(&[a, c, b]), block(&[a, b, c, c]), block(&[]), json!({"index":42,"tx":[]})] {
		provider.push_result("getblock", bad);
		assert!(client.get_block_transaction_hashes(42).await.is_err());
	}
}

#[tokio::test]
async fn verbose_block_rejects_an_inconsistent_merkle_root() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut block = verbose_block();
	block["merkleroot"] = json!(H256::repeat_byte(1));
	provider.push_result("getblock", block);
	assert!(client.get_block_by_index(42, true).await.is_err());
}

#[tokio::test]
async fn a_verbose_block_requires_an_explicit_transaction_list() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut block = verbose_block();
	for tx in [Some(serde_json::Value::Null), None] {
		match tx {
			Some(value) => block["tx"] = value,
			None => {
				block.as_object_mut().unwrap().remove("tx");
			},
		}
		provider.push_result("getblock", block.clone());
		assert_parse_error(client.get_block_by_index(42, true).await.unwrap_err(), "transaction");
	}
}

fn raw_transaction_fixture() -> Transaction<'static, MockProvider> {
	let mut tx = Transaction::<MockProvider>::new();
	tx.script = vec![0x40];
	tx.valid_until_block = 50;
	tx.signers
		.push(AccountSigner::none_hash160(H160::from_low_u64_be(1)).unwrap().into());
	tx.witnesses.push(crate::builder::Witness::default());
	tx
}

#[tokio::test]
async fn verified_transaction_reads_preserve_wire_encoding_and_request_parameters() {
	let provider = MockProvider::new();
	let tx = raw_transaction_fixture();
	let hash = tx.tx_id().unwrap();
	let bytes = tx.try_to_array().unwrap();
	let client = RpcClient::new(provider.clone());
	provider.push_result("getrawtransaction", json!(bytes.to_base64()));
	assert_eq!(client.get_raw_transaction(hash).await.unwrap(), bytes.to_base64());
	assert_eq!(client.get_transaction_bytes(hash).await.unwrap(), bytes);
	let parsed = client.get_decoded_transaction(hash).await.unwrap();
	assert_eq!(parsed.tx_id().unwrap(), hash);
	assert_eq!(parsed.try_to_array().unwrap(), bytes);
	assert!(parsed.network.is_none());
	for _ in 0..3 {
		provider
			.assert_request("getrawtransaction", json!([hex::encode(hash), 0]))
			.unwrap();
	}
}

#[tokio::test]
async fn raw_transaction_rejects_incorrect_identity_and_malformed_wire_payloads() {
	let provider = MockProvider::new();
	let tx = raw_transaction_fixture();
	let hash = tx.tx_id().unwrap();
	let client = RpcClient::new(provider.clone());
	let mut bytes = tx.try_to_array().unwrap();
	provider.push_result("getrawtransaction", json!(bytes.to_base64()));
	assert_parse_error(client.get_raw_transaction(H256::zero()).await.unwrap_err(), "hash");
	let truncated = (&bytes[..bytes.len() - 1]).to_base64();
	bytes.push(0);
	for bad in ["!invalid!".to_owned(), String::new(), truncated, bytes.to_base64()] {
		provider.push_result("getrawtransaction", json!(bad));
		assert!(matches!(
			client.get_raw_transaction(hash).await,
			Err(ProviderError::ParseError(_))
		));
	}
}

#[tokio::test]
async fn verbose_transaction_must_match_the_requested_hash() {
	let provider = MockProvider::new();
	let hash = H256::from_low_u64_be(0x010203);
	provider.push_result(
		"getrawtransaction",
		json!({
			"hash":hash,"size":1,"version":0,"nonce":0,"sender":"test",
			"sysfee":"0","netfee":"0","validuntilblock":100,"script":"AQ=="
		}),
	);
	let client = RpcClient::new(provider);
	assert_eq!(client.get_transaction(hash).await.unwrap().hash, hash);
	assert_parse_error(client.get_transaction(H256::zero()).await.unwrap_err(), "hash");
}

fn invalid_signer() -> Signer {
	let account =
		Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ").unwrap();
	let mut signer = AccountSigner::called_by_entry(&account).unwrap();
	signer.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
	Signer::from(signer)
}

#[tokio::test]
async fn get_storage_rejects_invalid_hex_key_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client.get_storage(H160::zero(), "not-hex").await.unwrap_err();
	assert_parse_error(err, "storage key");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn network_fee_quotes_preserve_integer_precision_and_range() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for expected in [0, 9007199254740993, i64::MAX] {
		for raw in [json!(expected), json!(expected.to_string())] {
			provider.push_result("calculatenetworkfee", json!({"networkfee":raw}));
			assert_eq!(
				client.calculate_network_fee_bytes(&[1]).await.unwrap().network_fee,
				expected
			);
			assert_eq!(
				client.calculate_network_fee("01".into()).await.unwrap().network_fee,
				expected
			);
		}
	}
	for raw in [
		json!(1.25),
		json!(-1),
		json!("-1"),
		json!(u64::MAX),
		json!("9223372036854775808"),
		json!(true),
	] {
		provider.push_result("calculatenetworkfee", json!({"networkfee":raw}));
		assert!(client.calculate_network_fee_bytes(&[1]).await.is_err(), "{raw}");
		assert!(client.calculate_network_fee("01".into()).await.is_err(), "{raw}");
	}
}

#[tokio::test]
async fn mempool_preserves_both_lists_or_rejects_the_whole_response() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let first = H256::from_low_u64_be(1);
	let second = H256::from_low_u64_be(2);
	provider.push_result(
		"getrawmempool",
		json!({"height":"42","verified":[first,second],"unverified":[second]}),
	);
	let pool = client.get_mem_pool().await.unwrap();
	assert_eq!(pool.height, 42);
	assert_eq!(
		pool.verified
			.iter()
			.map(crate::neo_types::h256_from_uint256)
			.collect::<Vec<_>>(),
		[first, second]
	);
	assert_eq!(crate::neo_types::h256_from_uint256(&pool.unverified[0]), second);
	for raw in [
		json!({"height":1,"verified":[first,"broken",second],"unverified":[]}),
		json!({"height":1,"verified":[],"unverified":[null]}),
		json!({"height":1,"verified":[]}),
		json!({"height":-1,"verified":[],"unverified":[]}),
		json!({"height":0.1,"verified":[],"unverified":[]}),
		json!({"height":4294967296_u64,"verified":[],"unverified":[]}),
	] {
		provider.push_result("getrawmempool", raw.clone());
		assert!(client.get_mem_pool().await.is_err(), "{raw}");
	}
}

#[tokio::test]
async fn address_validation_requires_the_requested_address_and_a_boolean() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let address = "not-an-address";
	provider.push_result("validateaddress", json!({"address":address,"isvalid":false}));
	assert!(!client.validate_address(address).await.unwrap().is_valid);
	for raw in [
		json!({"address":"another","isvalid":true}),
		json!({"address":address,"isvalid":"false"}),
		json!({"address":address,"isvalid":1}),
		json!({"address":address,"isvalid":null}),
	] {
		provider.push_result("validateaddress", raw.clone());
		assert!(client.validate_address(address).await.is_err(), "{raw}");
	}
}

#[tokio::test]
async fn bytes_and_hex_requests_have_the_same_wire_representation() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let script = &[0, 255, 1];
	let hex = hex::encode(script);
	provider.push_result(
		"invokescript",
		json!({"state":"HALT", "gasconsumed":"12", "script":"AP8B", "stack":[]}),
	);
	provider.push_result("calculatenetworkfee", json!({"networkfee":12}));
	provider.push_result("sendrawtransaction", json!(RawTransaction::new(H256::zero())));
	client.invoke_script(hex.clone(), vec![]).await.unwrap();
	client.invoke_script_bytes(script, &[]).await.unwrap();
	client.invoke_script_diagnostics(hex.clone(), vec![]).await.unwrap();
	client.invoke_script_diagnostics_bytes(script, &[]).await.unwrap();
	client.calculate_network_fee(hex.clone()).await.unwrap();
	client.calculate_network_fee_bytes(script).await.unwrap();
	client.send_raw_transaction(hex).await.unwrap();
	client.send_raw_transaction_bytes(script).await.unwrap();
	for (method, params) in [
		("invokescript", json!(["AP8B", []])),
		("invokescript", json!(["AP8B", [], true])),
		("calculatenetworkfee", json!(["AP8B"])),
		("sendrawtransaction", json!(["AP8B"])),
	] {
		provider.assert_request(method, &params).unwrap();
		provider.assert_request(method, &params).unwrap();
	}
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn raw_transaction_submission_respects_the_network_pin() {
	let provider = MockProvider::new();
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["network"] = json!(5);
	provider.push_result("getversion", version);
	let client = RpcClient::new(provider.clone()).with_expected_network_magic(6);
	assert_parse_error(
		client.send_raw_transaction("invalid".into()).await.unwrap_err(),
		"raw transaction",
	);
	assert!(provider.take_requests().is_empty());
	let hex = client.send_raw_transaction("00".into()).await;
	let bytes = client.send_raw_transaction_bytes(&[0]).await;
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(methods, ["getversion", "getversion"]);
	assert_parse_error(hex.unwrap_err(), "node reported 5");
	assert_parse_error(bytes.unwrap_err(), "node reported 5");
}

#[tokio::test]
async fn send_raw_transaction_rejects_invalid_hex_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client.send_raw_transaction("not-hex".to_string()).await.unwrap_err();
	assert_parse_error(err, "raw transaction");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn verify_proof_rejects_invalid_hex_proof_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client.verify_proof(H256::zero(), "xyz").await.unwrap_err();
	assert_parse_error(err, "proof");
	assert!(provider.take_requests().is_empty());
}

fn encodable_test_nef() -> NefFile {
	NefFile::new("test-compiler".to_string(), vec![0x11, 0x40])
}

fn named_test_manifest() -> ContractManifest {
	ContractManifest::new("test-contract".to_string())
}

#[tokio::test]
async fn create_contract_deployment_transaction_rejects_invalid_nef_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nef = encodable_test_nef();
	nef.compiler = "x".repeat(65);

	let err = client
		.create_contract_deployment_transaction(nef, named_test_manifest(), vec![])
		.await
		.unwrap_err();
	assert_parse_error(err, "NEF");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn create_contract_update_transaction_rejects_invalid_nef_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nef = encodable_test_nef();
	nef.compiler = "x".repeat(65);

	let err = client
		.create_contract_update_transaction(H160::zero(), nef, named_test_manifest(), vec![])
		.await
		.unwrap_err();
	assert_parse_error(err, "NEF");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn send_transaction_rejects_invalid_transaction_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut tx = Transaction::<MockProvider>::new();
	// Canonical oracle results are raw bytes, so the old invalid-base64
	// failure mode is gone; an oversized result still fails validation.
	tx.attributes = vec![TransactionAttribute::OracleResponse(OracleResponse::new(
		1,
		OracleResponseCode::Success,
		vec![0_u8; u16::MAX as usize + 1],
	))];

	let err = client.send_transaction(tx).await.unwrap_err();
	assert_parse_error(err, "transaction");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn find_states_rejects_invalid_start_key_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client
		.find_states(H256::zero(), H160::zero(), "01", Some("xyz"), None)
		.await
		.unwrap_err();
	assert_parse_error(err, "start key");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn invocation_rejects_invalid_raw_signer_sets_without_network_calls() {
	use crate::builder::SignerTrait;
	use crate::config::NeoConstants;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let valid = TransactionSigner::new(H160::zero(), WitnessScope::NONE).unwrap();
	let mut invalid = valid.clone();
	invalid.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
	let mut oversized = valid.clone();
	oversized.scope = WitnessScope::CUSTOM_CONTRACTS;
	oversized
		.get_allowed_contracts_mut()
		.resize(NeoConstants::MAX_SIGNER_SUBITEMS as usize + 1, H160::zero());
	let valid = Signer::TransactionSigner(valid);
	for signers in [
		vec![Signer::TransactionSigner(invalid)],
		vec![Signer::TransactionSigner(oversized)],
		vec![valid.clone(), valid],
	] {
		assert!(client.invoke_script_bytes(&[1], &signers).await.is_err());
		assert!(
			client
				.invoke_function(&H160::zero(), "name".into(), vec![], Some(signers))
				.await
				.is_err()
		);
		assert!(provider.take_requests().is_empty());
	}
}

#[tokio::test]
async fn invoke_script_rejects_invalid_signer_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client
		.invoke_script("0102".to_string(), vec![invalid_signer()])
		.await
		.unwrap_err();
	assert_illegal_state(err, "Global scope cannot be combined with other scopes");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn invoke_function_rejects_invalid_signer_before_request() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());

	let err = client
		.invoke_function(&H160::zero(), "symbol".to_string(), vec![], Some(vec![invalid_signer()]))
		.await
		.unwrap_err();
	assert_illegal_state(err, "Global scope cannot be combined with other scopes");
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn create_deployment_and_update_transactions_include_syscall_and_client() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider);
	let nef = encodable_test_nef();
	let manifest = named_test_manifest();

	let deploy_builder = client
		.create_contract_deployment_transaction(nef.clone(), manifest.clone(), vec![])
		.await
		.unwrap();
	assert!(deploy_builder.client.is_some());
	let deploy_script = deploy_builder.script().as_ref().unwrap();
	assert!(deploy_script.windows(6).any(|w| w == b"deploy"));

	let contract_hash = H160::repeat_byte(0x12);
	let update_builder = client
		.create_contract_update_transaction(contract_hash, nef, manifest, vec![])
		.await
		.unwrap();
	assert!(update_builder.client.is_some());
	let update_script = update_builder.script().as_ref().unwrap();
	assert!(update_script.windows(6).any(|w| w == b"update"));
}

#[tokio::test]
async fn submit_block_and_get_nep11_properties_format_wire_params() {
	let provider = MockProvider::new();
	provider.push_result("submitblock", json!(true));
	provider.push_result("getnep11properties", json!({ "name": "Token" }));
	let client = RpcClient::new(provider.clone());

	let submitted = client.submit_block("deadbeef".to_string()).await.unwrap();
	assert!(submitted);

	let contract_hash = H160::repeat_byte(0xab);
	let props = client.get_nep11_properties(contract_hash, "01").await.unwrap();
	assert_eq!(props.get("name").map(String::as_str), Some("Token"));

	let requests = provider.take_requests();
	assert_eq!(requests[0].0, "submitblock");
	assert_eq!(requests[0].1, json!(["3q2+7w=="]));
	assert_eq!(requests[1].0, "getnep11properties");
	assert_eq!(requests[1].1, json!([contract_hash.to_hex(), "01"]));
}

#[tokio::test]
async fn send_transaction_returns_exact_hash_from_node() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = raw_transaction_fixture();
	let expected_hash = tx.tx_id().unwrap();
	let params = json!([tx.try_to_array().unwrap().to_base64()]);
	provider.push_result("getblockcount", json!(50));
	provider.push_result_with_params(
		"sendrawtransaction",
		params.clone(),
		json!({"hash":expected_hash}),
	);
	assert_eq!(client.send_transaction(tx.clone()).await.unwrap(), expected_hash);
	let other = H256::repeat_byte(0xab);
	provider.push_result_with_params("sendrawtransaction", params, json!({"hash":other}));
	let err = client.send_transaction(tx).await.unwrap_err().to_string();
	assert!(
		err.contains(&format!("{expected_hash:#x}")) && err.contains(&format!("{other:#x}")),
		"{err}"
	);
	let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
	assert_eq!(
		methods,
		["getblockcount", "sendrawtransaction", "getblockcount", "sendrawtransaction"]
	);
}

#[tokio::test]
async fn wire_exact_rpc_methods_decode_real_neo_n3_payloads() {
	assert_eq!(neo3_protocol::ProtocolSettings::default().address_version, 0x35);

	let provider = MockProvider::new();
	provider.push_result(
		"getversion",
		json!({
			"tcpport": 10333,
			"wsport": 10334,
			"nonce": 123456789,
			"useragent": "/Neo:3.7.4/",
			"protocol": {
				"network": 860833102,
				"validatorscount": 7,
				"msperblock": 15000,
				"maxvaliduntilblockincrement": 5760,
				"maxtraceableblocks": 2102400,
				"addressversion": 53,
				"maxtransactionsperblock": 512,
				"memorypoolmaxtransactions": 50000,
				"initialgasdistribution": 5200000000000000_i64,
				"hardforks": [
					{ "name": "HF_Aspidochelone", "blockheight": 1730000 }
				],
				"seedlist": ["seed1.neo.org:10333"],
				"standbycommittee": []
			},
			"rpc": {
				"maxiteratorresultitems": 100,
				"sessionenabled": true
			}
		}),
	);
	provider.push_result("calculatenetworkfee", json!({ "networkfee": "1230610" }));

	let nep17_fixture: serde_json::Value = serde_json::from_str(include_str!(
		"../../../../test_resources/responses/getnep17balances_ofDefaultAccount.json"
	))
	.unwrap();
	provider.push_result("getnep17balances", nep17_fixture["result"].clone());

	provider.push_result(
		"getnep17transfers",
		json!({
			"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"sent": [{
				"timestamp": 1700000000000_u64,
				"assethash": "0xd2a4cff31913016155e38e474a2c06d08be276cf",
				"transferaddress": "NWcx4EfYdfqn5jNjDz8AHE6hWtWdUGDdmy",
				"amount": "100000000",
				"blockindex": 1200,
				"transfernotifyindex": 0,
				"txhash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"
			}],
			"received": []
		}),
	);
	provider.push_result(
		"getnep11balances",
		json!({
			"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"balance": [{
				"assethash": "0x0102030405060708090a0b0c0d0e0f1011121314",
				"name": "NeoNFT",
				"symbol": "NNFT",
				"decimals": "0",
				"tokens": [{
					"tokenid": "010203",
					"amount": "1",
					"lastupdatedblock": 99
				}]
			}]
		}),
	);
	provider.push_result(
		"getnep11transfers",
		json!({
			"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"sent": [],
			"received": [{
				"timestamp": 1700000001000_u64,
				"assethash": "0x0102030405060708090a0b0c0d0e0f1011121314",
				"transferaddress": "NWcx4EfYdfqn5jNjDz8AHE6hWtWdUGDdmy",
				"amount": "1",
				"blockindex": 1201,
				"transfernotifyindex": 1,
				"txhash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
				"tokenid": "010203"
			}]
		}),
	);
	provider.push_result(
		"getnextblockvalidators",
		json!([{
			"publickey": "03b209fd4f53a7170ea4444e0cb0a6bb6a53c2bd016926989cf85f9b0fba17a70c",
			"votes": "1234567890",
			"active": true
		}]),
	);
	provider.push_result(
		"getrawmempool",
		json!({
			"height": 500,
			"verified": ["0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"],
			"unverified": []
		}),
	);
	provider.push_result(
		"validateaddress",
		json!({
			"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"isvalid": true
		}),
	);
	provider.push_result(
		"getstateroot",
		json!({
			"version": 0,
			"index": 100,
			"roothash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
			"witnesses": [{
				"invocation": "AQ==",
				"verification": "Ag=="
			}]
		}),
	);
	provider.push_result(
		"findstates",
		json!({
			"truncated": false,
			"results": [{ "key": "AQ==", "value": "Ag==" }],
			"firstProof": "Aw==",
			"lastProof": "BA=="
		}),
	);
	provider.push_result(
		"findstorage",
		json!({
			"truncated": true,
			"next": 10,
			"results": [{ "key": "AQID", "value": "BAUG" }]
		}),
	);

	let client = RpcClient::new(provider);

	let version = client.get_version().await.unwrap();
	assert_eq!(version.protocol.network, 860833102);
	assert_eq!(version.protocol.hardforks.get("HF_Aspidochelone"), Some(&1730000));

	let fee = client.calculate_network_fee("0102".to_string()).await.unwrap();
	assert_eq!(fee.network_fee, 1230610);

	let user = H160::from_address("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K").unwrap();
	let nep17 = client.get_nep17_balances(user).await.unwrap();
	assert_eq!(nep17.balances.len(), 2);

	let nep17_tx = client.get_nep17_transfers(user).await.unwrap();
	assert_eq!(nep17_tx.sent.len(), 1);

	let nep11 = client.get_nep11_balances(user).await.unwrap();
	assert_eq!(nep11.balances[0].symbol, "NNFT");
	assert_eq!(nep11.balances[0].tokens[0].token_id, vec![1, 2, 3]);

	let nep11_tx = client.get_nep11_transfers(user).await.unwrap();
	assert_eq!(nep11_tx.received.len(), 1);

	let validators = client.get_next_block_validators().await.unwrap();
	assert_eq!(validators.len(), 1);
	assert!(validators[0].active);

	let mempool = client.get_mem_pool().await.unwrap();
	assert_eq!(mempool.height, 500);
	assert_eq!(mempool.verified.len(), 1);

	let validated = client.validate_address("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K").await.unwrap();
	assert!(validated.is_valid);

	let state_root = client.get_state_root(100).await.unwrap();
	assert_eq!(state_root.index, 100);
	assert!(state_root.witness.is_some());

	let states = client.find_states(H256::zero(), H160::zero(), "01", None, None).await.unwrap();
	assert_eq!(states.results, vec![(vec![1], vec![2])]);

	let storage = client.find_storage(H160::zero(), "01", 0).await.unwrap();
	assert!(storage.truncated);
	assert_eq!(storage.next, 10);
	assert_eq!(storage.results[0].key_bytes().unwrap(), vec![1, 2, 3]);
}

#[tokio::test]
async fn pinned_network_cannot_reuse_a_conflicting_cached_version() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["network"] = json!(5);
	provider.push_result("getversion", version);
	assert_eq!(client.network().await.unwrap(), 5);
	let pinned = client.clone().with_expected_network_magic(6);
	assert_parse_error(pinned.network().await.unwrap_err(), "node reported 5");
	assert_eq!(client.network().await.unwrap(), 5);
	assert_eq!(provider.take_requests().len(), 2);
}

#[test]
fn node_version_preserves_gas_and_rejects_ambiguous_hardforks() {
	let mut version = crate::neo_clients::node_version_json();
	version["wsport"] = json!("1234");
	version["protocol"]["initialgasdistribution"] = json!(9_007_199_254_740_993_i64);
	let parsed = decode_node_version(version.clone()).unwrap();
	assert_eq!(parsed.ws_port, Some(1234));
	assert_eq!(parsed.protocol.initial_gas_distribution, 9_007_199_254_740_993);
	let fork = json!({"name":"Huyao","blockheight":123});
	for invalid in [
		json!([fork, fork]),
		json!([null]),
		json!([{"name":"a","blockheight":1.5}]),
		json!({"b":-1}),
	] {
		version["protocol"]["hardforks"] = invalid;
		assert!(decode_node_version(version.clone()).is_err());
	}
}

#[test]
fn node_ports_must_fit_the_wire_range() {
	let mut version = crate::neo_clients::node_version_json();
	for field in ["tcpport", "wsport"] {
		for bad in [json!(-1), json!(65536), json!("65536")] {
			version[field] = bad;
			assert_parse_error(decode_node_version(version.clone()).unwrap_err(), field);
		}
		version[field] = json!(65535);
		decode_node_version(version.clone()).unwrap();
	}
	version["wsport"] = json!(null);
	assert_eq!(decode_node_version(version).unwrap().ws_port, None);
}

#[tokio::test]
async fn peer_validation_checks_each_group() {
	for group in ["unconnected", "connected", "bad"] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut peers = json!({"unconnected":[],"bad":[],"connected":[]});
		for (address, port) in [(" ", 53), ("::1", -1), ("localhost", 65536)] {
			peers[group] = json!([{"address":address,"port":port}]);
			provider.push_result("getpeers", peers.clone());
			assert!(client.get_peers().await.is_err());
		}
		peers[group] = json!([{"address":"localhost","port":65535}]);
		provider.push_result("getpeers", peers);
		client.get_peers().await.unwrap();
	}
}

#[tokio::test]
async fn node_version_rejects_invalid_protocol_numbers_before_caching() {
	for (field, value) in [
		("network", json!(-1)),
		("network", json!(1.5)),
		("network", json!(4_294_967_296_u64)),
		("msperblock", json!(0)),
		("maxvaliduntilblockincrement", json!(0)),
		("maxvaliduntilblockincrement", json!(2.9)),
		("addressversion", json!(256)),
	] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["msperblock"] = json!(3000);
		version["protocol"]["maxvaliduntilblockincrement"] = json!(120);
		let mut invalid = version.clone();
		invalid["protocol"][field] = value;
		provider.push_result("getversion", invalid);
		assert_parse_error(client.get_node_version().await.unwrap_err(), field);
		provider.push_result("getversion", version);
		assert_eq!(client.get_node_version().await.unwrap().protocol.milliseconds_per_block, 3000);
	}
}

#[tokio::test]
async fn block_height_uses_one_count_request_and_rejects_an_empty_chain() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	for count in [1, 42, u32::MAX] {
		provider.push_result("getblockcount", json!(count));
		assert_eq!(client.get_block_height().await.unwrap(), count - 1);
		provider.assert_request("getblockcount", json!([])).unwrap();
		assert!(provider.take_requests().is_empty());
	}
	provider.push_result("getblockcount", json!(0));
	assert_parse_error(client.get_block_height().await.unwrap_err(), "zero block count");
}

#[tokio::test]
async fn node_version_cache_shares_timing_and_respects_the_polling_override() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["msperblock"] = json!(3000);
	version["protocol"]["maxvaliduntilblockincrement"] = json!(123);
	provider.push_result("getversion", version);
	let clone = client.clone().interval(Duration::from_millis(25));
	let (first, second) = tokio::join!(client.get_node_version(), clone.get_node_version());
	first.unwrap();
	second.unwrap();
	assert_eq!(provider.take_requests().len(), 1);
	assert_eq!(client.block_interval(), 3000);
	assert_eq!(client.max_valid_until_block_increment(), 123);
	assert_eq!(clone.block_interval(), 3000);
	assert_eq!(clone.polling_interval(), 25);
	assert_eq!(client.polling_interval(), 3000);
}

#[tokio::test]
async fn node_info_checks_extensions_network_and_cache_independently() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone()).with_expected_network_magic(4567);
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["network"] = json!(4567);
	version["application"] =
		json!({"saveinvocations":true,"removeuntraceableblocks":false,"future":7});
	provider.push_result("getversion", version.clone());
	let info = client.get_node_info().await.unwrap();
	assert_eq!(info.version.protocol.network, 4567);
	let flags = info.application.unwrap();
	assert_eq!(flags.save_invocations, Some(true));
	assert_eq!(flags.keep_only_latest_state, None);
	assert_eq!(flags.remove_untraceable_blocks, Some(false));
	provider.assert_request("getversion", json!([])).unwrap();
	assert!(client.node_version.get().is_none());
	for invalid in [json!([]), json!(false), json!({"saveinvocations":"false"})] {
		version["application"] = invalid;
		provider.push_result("getversion", version.clone());
		assert!(matches!(client.get_node_info().await, Err(ProviderError::ParseError(_))));
		assert!(client.get_version().await.is_ok());
	}
	version["application"] = json!(null);
	provider.push_result("getversion", version.clone());
	assert!(client.get_node_info().await.unwrap().application.is_none());
	version["protocol"]["network"] = json!(123);
	provider.push_result("getversion", version);
	assert!(matches!(client.get_node_info().await, Err(ProviderError::ParseError(_))));
}

#[tokio::test]
async fn get_version_accepts_legacy_hardforks_map_and_numeric_fee() {
	let provider = MockProvider::new();
	provider.push_result(
		"getversion",
		json!({
			"tcpport": 10333,
			"nonce": 1,
			"useragent": "/Neo:3.5.0/",
			"protocol": {
				"network": 5195086,
				"validatorscount": 1,
				"msperblock": 1000,
				"maxvaliduntilblockincrement": 5760,
				"maxtraceableblocks": 2102400,
				"addressversion": 53,
				"maxtransactionsperblock": 512,
				"memorypoolmaxtransactions": 50000,
				"initialgasdistribution": 5200000000000000_i64,
				"hardforks": { "HF_Aspidochelone": 0 },
				"seedlist": [],
				"standbycommittee": []
			}
		}),
	);
	provider.push_result("calculatenetworkfee", json!({ "networkfee": 1230610 }));
	let client = RpcClient::new(provider);

	let version = client.get_version().await.unwrap();
	assert_eq!(version.protocol.hardforks.get("HF_Aspidochelone"), Some(&0));

	let fee = client.calculate_network_fee("0102".to_string()).await.unwrap();
	assert_eq!(fee.network_fee, 1230610);
}
