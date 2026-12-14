use super::*;
use crate::neo_clients::MockProvider;
use crate::neo_crypto::KeyPair;
use crate::neo_crypto::KeyPairExt;
use crate::neo_crypto::Secp256r1PublicKeyExt;
use crate::neo_types::Base64Encode;
use serde_json::json;

fn reply(provider: &MockProvider, stack: Vec<StackItem>) {
	provider.push_result("invokefunction", json!({"state":"HALT","stack":stack}));
}

#[tokio::test]
async fn account_state_reads_native_struct_and_checks_each_present_field() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let account = H160::repeat_byte(7);
	let key = KeyPair::generate().unwrap().public_key_ref();
	let fields = vec![
		StackItem::Integer(256),
		StackItem::Integer(u32::MAX.into()),
		StackItem::ByteString(key.get_encoded(true)),
		StackItem::Integer(777),
	];
	reply(&provider, vec![StackItem::Struct(fields.clone())]);
	let state = neo.get_account_state(&account).await.unwrap();
	assert_eq!(state.balance, 256);
	assert_eq!(state.balance_height, Some(u32::MAX.into()));
	assert_eq!(state.public_key, Some(key));
	assert_eq!(state.last_gas_per_vote, Some(777));
	reply(&provider, vec![StackItem::Array(fields[..3].to_vec())]);
	assert!(neo.get_account_state(&account).await.unwrap().last_gas_per_vote.is_none());
	reply(&provider, vec![StackItem::Null]);
	assert_eq!(neo.get_account_state(&account).await.unwrap().balance, 0);
}

#[tokio::test]
async fn exact_account_state_preserves_full_signed_vm_magnitude_and_missing_accounts() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let reward = (BigInt::from(1) << 255usize) - 1u8;
	let account = H160::repeat_byte(3);
	reply(
		&provider,
		vec![StackItem::Struct(vec![
			StackItem::Integer(11),
			StackItem::Integer(9),
			StackItem::Null,
			StackItem::BigInteger(reward.to_signed_bytes_le()),
		])],
	);
	let exact = neo.get_account_state_exact(&account).await.unwrap().unwrap();
	assert_eq!(exact.last_gas_per_vote.as_ref(), Some(&reward));
	assert_eq!(serde_json::to_value(&exact).unwrap()["last_gas_per_vote"], reward.to_string());
	let error = neo.get_account_state(&account).await.unwrap_err();
	assert!(error.to_string().contains("get_account_state_exact"));
	reply(&provider, vec![StackItem::Null]);
	assert!(neo.get_account_state_exact(&account).await.unwrap().is_none());
	reply(&provider, vec![StackItem::Null, StackItem::Null]);
	assert!(neo.get_account_state_exact(&account).await.is_err());
}

#[tokio::test]
async fn candidate_pages_preserve_order_and_close_on_a_short_limit_or_an_invalid_vote() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let key = KeyPair::generate().unwrap().public_key_ref();
	let key2 = KeyPair::generate().unwrap().public_key_ref();
	let pair =
		|votes| StackItem::Struct(vec![StackItem::ByteString(key2.get_encoded(true)), votes]);
	let first = StackItem::Struct(vec![
		StackItem::ByteString(key.get_encoded(true)),
		StackItem::Integer(1),
	]);
	provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"it","iterator":[first]}]}));
	provider.push_result("terminatesession", json!(true));
	assert!(neo.get_all_candidates_up_to(20, 0).await.is_err());
	assert!(neo.get_all_candidates_up_to(0, 10).await.unwrap().is_empty());
	assert!(provider.take_requests().is_empty());
	for votes in [
		StackItem::Integer(0),
		StackItem::Boolean(true),
		StackItem::Integer(-2),
		StackItem::Pointer(6),
	] {
		provider.push_result("traverseiterator", json!([pair(votes.clone())]));
		let result = neo.get_all_candidates_up_to(2, 10).await;
		let calls = provider.take_requests();
		assert_eq!(calls.len(), 3);
		assert_eq!(calls[0].1[1], "getAllCandidates");
		assert_eq!(calls[1], ("traverseiterator".into(), json!(["s", "it", 1])));
		assert_eq!(calls[2], ("terminatesession".into(), json!(["s"])));
		if votes == StackItem::Integer(0) {
			let rows = result.unwrap();
			assert_eq!(rows[0].public_key, key);
			assert_eq!(rows[1].public_key, key2);
			assert_eq!(rows[1].votes, 0);
		} else {
			assert!(result.is_err());
		}
	}
	reply(&provider, vec![StackItem::Interop(0)]);
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Array(vec![pair(StackItem::Integer(16))])]}));
	assert_eq!(neo.get_all_candidates_up_to(1, 1).await.unwrap()[0].votes, 16);
	assert_eq!(provider.take_requests().len(), 2);
}

#[tokio::test]
async fn candidate_snapshot_checks_key_vote_and_record_shape() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let key =
		StackItem::ByteString(KeyPair::generate().unwrap().public_key_ref().get_encoded(true));
	for fields in [
		vec![key.clone()],
		vec![key.clone(), StackItem::Integer(12), StackItem::Null],
		vec![key.clone(), StackItem::Boolean(true)],
		vec![key, StackItem::Integer(-1)],
		vec![StackItem::ByteString(vec![0; 33]), StackItem::Integer(1)],
	] {
		reply(&provider, vec![StackItem::Array(vec![StackItem::Struct(fields)])]);
		assert!(neo.get_candidates().await.is_err());
	}
}
#[tokio::test]
async fn account_state_never_hides_invalid_fields_as_absent() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	for (index, invalid) in [
		(1, StackItem::Null),
		(1, StackItem::Integer(-1)),
		(1, StackItem::Integer(i64::from(u32::MAX) + 1)),
		(0, StackItem::Boolean(true)),
		(0, StackItem::Integer(-1)),
		(2, StackItem::ByteString(vec![0; 33])),
		(3, StackItem::Null),
		(3, StackItem::Pointer(4)),
		(3, StackItem::Integer(-1)),
		(3, StackItem::BigInteger((num_bigint::BigInt::from(1) << 98usize).to_signed_bytes_le())),
	] {
		let mut state = vec![
			StackItem::Integer(9),
			StackItem::Integer(3),
			StackItem::Null,
			StackItem::Integer(1),
		];
		state[index] = invalid;
		reply(&provider, vec![StackItem::Array(state)]);
		assert!(neo.get_account_state(&H160::zero()).await.is_err(), "field {index}");
	}
}

#[tokio::test]
async fn governance_builders_check_native_bounds_before_creating_scripts() {
	let neo = NeoToken::<MockProvider>::new(None);
	for amount in [-1, 1_000_000_001, i64::MAX] {
		assert!(matches!(
			neo.set_gas_per_block(amount).await,
			Err(ContractError::InvalidArgError(_))
		));
	}
	for amount in [0, 1_000_000_000] {
		let tx = neo.set_gas_per_block(amount).await.unwrap();
		assert!(tx.signers().is_empty());
		assert!(
			tx.script()
				.as_ref()
				.unwrap()
				.windows(b"setGasPerBlock".len())
				.any(|s| s == b"setGasPerBlock")
		);
	}
	for price in [i64::MIN, -1, 0] {
		assert!(matches!(
			neo.set_register_price(price).await,
			Err(ContractError::InvalidArgError(_))
		));
	}
	for price in [1, i64::MAX] {
		let tx = neo.set_register_price(price).await.unwrap();
		assert!(tx.signers().is_empty());
		assert!(
			tx.script()
				.as_ref()
				.unwrap()
				.windows(b"setRegisterPrice".len())
				.any(|s| s == b"setRegisterPrice")
		);
	}
}

#[tokio::test]
async fn governance_queries_reject_out_of_range_prices_and_allow_zero_emission() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	for value in [0, 1_000_000_000] {
		reply(&provider, vec![StackItem::Integer(value)]);
		assert_eq!(neo.get_gas_per_block().await.unwrap(), value);
	}
	reply(&provider, vec![StackItem::Integer(1_000_000_001)]);
	assert!(matches!(neo.get_gas_per_block().await, Err(ContractError::InvalidResponse(_))));
	reply(&provider, vec![StackItem::Integer(0)]);
	assert!(matches!(neo.get_register_price().await, Err(ContractError::InvalidResponse(_))));
	reply(&provider, vec![StackItem::Integer(i64::MAX)]);
	assert_eq!(neo.get_register_price().await.unwrap(), i64::MAX);
}

#[tokio::test]
async fn offline_vote_builders_match_scripts_for_both_targets() {
	let neo = NeoToken::<MockProvider>::new(None);
	let voter = H160::repeat_byte(0x23);
	let key = KeyPair::generate().unwrap().public_key_ref();
	let vote = neo.vote(&voter, Some(&key)).await.unwrap();
	let cancel = neo.cancel_vote(&voter).await.unwrap();
	assert_eq!(
		vote.script().as_ref().unwrap(),
		&neo.build_vote_script(&voter, Some(&key)).await.unwrap()
	);
	assert_eq!(
		cancel.script().as_ref().unwrap(),
		&neo.build_vote_script(&voter, None).await.unwrap()
	);
	assert_ne!(vote.script(), cancel.script());
}

#[tokio::test]
async fn next_block_validators_preserve_order_and_report_the_invalid_key_index() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let keys = [
		KeyPair::generate().unwrap().public_key_ref(),
		KeyPair::generate().unwrap().public_key_ref(),
	];
	let mut items: Vec<_> =
		keys.iter().map(|key| StackItem::ByteString(key.get_encoded(true))).collect();
	reply(&provider, vec![StackItem::Array(items.clone())]);
	assert_eq!(neo.get_next_block_validators().await.unwrap(), keys);
	let calls = provider.take_requests();
	assert_eq!(calls.len(), 1);
	assert_eq!(calls[0].1[1], "getNextBlockValidators");
	items[1] = StackItem::Null;
	reply(&provider, vec![StackItem::Array(items)]);
	let error = neo.get_next_block_validators().await.unwrap_err();
	assert!(error.to_string().contains("getNextBlockValidators[1]"));
}

#[tokio::test]
async fn candidate_registration_uses_the_single_key_query_even_for_zero_votes() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	let key = KeyPair::generate().unwrap().public_key_ref();
	for votes in [-1, 0, 77] {
		reply(&provider, vec![StackItem::Integer(votes)]);
		assert_eq!(neo.is_candidate(&key).await.unwrap(), votes >= 0);
		let calls = provider.take_requests();
		assert_eq!(calls.len(), 1);
		assert_eq!(calls[0].1[1], "getCandidateVote");
		assert_eq!(calls[0].1[2][0], ContractParameter::public_key(&key).to_json());
	}
	reply(&provider, vec![StackItem::Integer(-2)]);
	assert!(neo.get_candidate_vote(&key).await.is_err());
}

#[tokio::test]
async fn typed_contract_results_require_one_value_of_the_declared_type() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));
	for stack in [
		vec![StackItem::Boolean(true)],
		vec![StackItem::Pointer(1)],
		vec![StackItem::Integer(1), StackItem::Integer(2)],
	] {
		reply(&provider, stack);
		assert!(neo.get_register_price().await.is_err());
	}
	reply(&provider, vec![StackItem::Integer(-1)]);
	assert!(neo.get_gas_per_block().await.is_err());
	reply(&provider, vec![StackItem::Integer(1)]);
	assert!(neo.call_function_returning_bool("flag", vec![]).await.is_err());
	reply(&provider, vec![StackItem::Integer(1)]);
	assert!(neo.call_function_returning_string("name", vec![]).await.is_err());
	reply(&provider, vec![StackItem::ByteString(vec![0xff])]);
	assert!(neo.call_function_returning_string("name", vec![]).await.is_err());
	reply(&provider, vec![StackItem::ByteString(vec![1; 20]), StackItem::Null]);
	assert!(neo.get_committee_address().await.is_err());
}

#[tokio::test]
async fn get_candidates_and_committee_address_decode_node_stack_items() {
	let kp = KeyPair::generate().unwrap();
	let expected_pk = kp.public_key_ref();
	let expected_hash = H160::repeat_byte(0xcd);
	let mut hash_le = expected_hash.as_bytes().to_vec();
	hash_le.reverse();

	let provider = MockProvider::new();
	provider.push_result(
		"invokefunction",
		json!({
			"script": "",
			"state": "HALT",
			"gasconsumed": "100000",
			"stack": [{
				"type": "Array",
				"value": [{
					"type": "Struct",
					"value": [
						{ "type": "ByteString", "value": expected_pk.get_encoded(true).to_base64() },
						{ "type": "Integer", "value": "12345" }
					]
				}]
			}]
		}),
	);
	let client = RpcClient::new(provider.clone());
	let neo = NeoToken::new(Some(&client));

	let candidates = neo.get_candidates().await.unwrap();
	assert_eq!(candidates.len(), 1);
	assert_eq!(candidates[0].public_key, expected_pk);
	assert_eq!(candidates[0].votes, 12345);

	provider.push_result(
		"invokefunction",
		json!({
			"script": "",
			"state": "HALT",
			"gasconsumed": "100000",
			"stack": [{
				"type": "ByteString",
				"value": hash_le.to_base64()
			}]
		}),
	);
	let committee_addr = neo.get_committee_address().await.unwrap();
	assert_eq!(committee_addr, expected_hash);
}
