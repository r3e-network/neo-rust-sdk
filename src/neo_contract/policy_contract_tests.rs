use super::*;
use crate::{
	neo_clients::{MockProvider, RpcClient},
	neo_types::{InvocationResult, StackItem},
};
use neo3_vm::VmState;
use serde_json::json;

fn iterator_invocation_result(session_id: &str, iterator_id: &str) -> InvocationResult {
	InvocationResult::new(
		String::new(),
		VmState::Halt,
		"0".to_string(),
		None,
		vec![],
		None,
		vec![StackItem::Interop(0)],
		None,
		Some(session_id.to_string()),
	)
	.with_iterator_ids(vec![Some(iterator_id.to_string())])
}

#[tokio::test]
async fn offline_policy_proposals_check_bounds_before_script_generation() {
	let p = PolicyContract::<MockProvider>::new(None);
	macro_rules! check_range {
		($method:ident, $min:expr, $max:expr) => {{
			for n in [$min, $max] {
				let tx = p.$method(n).await.unwrap();
				assert!(tx.signers().is_empty());
				assert!(tx.script().is_some());
			}
			for n in [$min - 1, $max + 1] {
				assert!(
					matches!(p.$method(n).await, Err(ContractError::InvalidArgError(_))),
					"{}({n})",
					stringify!($method)
				);
			}
		}};
	}
	check_range!(set_fee_per_byte, 0, 100_000_000);
	check_range!(set_exec_fee_factor, 1, 1_000_000);
	check_range!(set_storage_price, 1, 10_000_000);
	check_range!(set_milliseconds_per_block, 1, 30_000);
	check_range!(set_max_valid_until_block_increment, 1, 86_400);
	check_range!(set_max_traceable_blocks, 1, 2_102_400);
	for n in [0, 1_000_000_000] {
		p.set_attribute_fee(1, n).await.unwrap();
	}
	assert!(p.set_attribute_fee(1, 1_000_000_001).await.is_err());
}

#[tokio::test]
async fn policy_fee_queries_reject_impossible_values_without_rounding_fractional_factors() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let p = PolicyContract::new(Some(&client));
	let reply = |n| {
		provider
			.push_result("invokefunction", json!({"state":"HALT","stack":[StackItem::Integer(n)]}))
	};
	reply(0);
	assert_eq!(p.get_exec_fee_factor().await.unwrap(), 0);
	reply(1);
	assert_eq!(p.get_exec_pico_fee_factor().await.unwrap(), 1);
	for n in [0, 1_000_001] {
		reply(n);
		assert!(p.get_exec_pico_fee_factor().await.is_err());
	}
	reply(101);
	assert!(p.get_exec_fee_factor().await.is_err());
	reply(100_000_001);
	assert!(p.get_fee_per_byte().await.is_err());
	reply(0);
	assert!(p.get_storage_price().await.is_err());
	reply(1_000_000_001);
	assert!(p.get_attribute_fee(1).await.is_err());
}

#[tokio::test]
async fn fixed_fee_builders_allow_wildcard_arity_and_zero_fee_but_reject_invalid_parameters() {
	let p = PolicyContract::<MockProvider>::new(None);
	let h = H160::repeat_byte(1);
	p.set_whitelist_fee_contract(&h, "transfer", -1, 0).await.unwrap();
	p.remove_whitelist_fee_contract(&h, "transfer", -1).await.unwrap();
	assert!(p.set_whitelist_fee_contract(&h, "transfer", 4, -1).await.is_err());
	for (name, count) in [("", 0), ("transfer", -2)] {
		assert!(p.set_whitelist_fee_contract(&h, name, count, 0).await.is_err());
		assert!(p.remove_whitelist_fee_contract(&h, name, count).await.is_err());
	}
}

#[test]
fn test_policy_contract_constants() {
	assert_eq!(PolicyContract::<MockProvider>::DEFAULT_EXEC_FEE_FACTOR, 30);
	assert_eq!(PolicyContract::<MockProvider>::DEFAULT_STORAGE_PRICE, 100000);
	assert_eq!(PolicyContract::<MockProvider>::DEFAULT_FEE_PER_BYTE, 1000);
	assert_eq!(PolicyContract::<MockProvider>::MAX_MILLISECONDS_PER_BLOCK, 30_000);
	assert_eq!(PolicyContract::<MockProvider>::MAX_MAX_VALID_UNTIL_BLOCK_INCREMENT, 86400);
	assert_eq!(PolicyContract::<MockProvider>::MAX_MAX_TRACEABLE_BLOCKS, 2_102_400);
	// Neo v3.11.2 (HF_Huyao): 365 days in milliseconds.
	assert_eq!(PolicyContract::<MockProvider>::MAX_TEMPORARY_STORAGE_MAX_TTL, 31_536_000_000);
}

fn simple_invocation_result(stack: Vec<StackItem>) -> InvocationResult {
	InvocationResult::new(
		String::new(),
		VmState::Halt,
		"0".to_string(),
		None,
		vec![],
		None,
		stack,
		None,
		None,
	)
}

#[tokio::test]
async fn get_hardfork_activation_height_returns_none_for_unscheduled() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));

	provider.push_result(
		"invokefunction",
		serde_json::to_value(simple_invocation_result(vec![StackItem::Null])).unwrap(),
	);

	let result = contract.get_hardfork_activation_height("Iara").await.unwrap();
	assert_eq!(result, None);
}

#[tokio::test]
async fn get_hardfork_activation_height_returns_scheduled_height() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));

	provider.push_result(
		"invokefunction",
		serde_json::to_value(simple_invocation_result(vec![StackItem::Integer(13_000_000)]))
			.unwrap(),
	);

	let result = contract.get_hardfork_activation_height("Iara").await.unwrap();
	assert_eq!(result, Some(13_000_000));
}

#[tokio::test]
async fn activate_hardfork_rejects_zero_delay_without_rpc() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));

	let result = contract.activate_hardfork("Iara", 0).await;

	assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn activate_hardfork_builds_invocation_script() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));

	let builder = contract.activate_hardfork("Iara", 1_000).await.unwrap();
	// Sanity: a builder was produced for the caller to sign and relay.
	let _ = builder;
	// Local script construction only: no RPC round-trip should have happened.
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn set_temporary_storage_max_ttl_rejects_out_of_range_values() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));

	let result = contract
		.set_temporary_storage_max_ttl(
			PolicyContract::<MockProvider>::MAX_TEMPORARY_STORAGE_MAX_TTL + 1,
		)
		.await;

	assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
	assert!(provider.take_requests().is_empty());
}

#[test]
fn test_policy_contract_name() {
	assert_eq!(PolicyContract::<MockProvider>::NAME, "PolicyContract");
}

#[tokio::test]
async fn policy_prefixes_validate_limits_and_expand_only_unavailable_iterators() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let p = PolicyContract::new(Some(&client));
	assert!(p.get_blocked_accounts_up_to(0, 0).await.unwrap().is_empty());
	assert!(p.get_whitelist_fee_contracts_up_to(2, 0).await.is_err());
	assert!(provider.take_requests().is_empty());

	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[{"type":"InteropInterface"}]}),
	);
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Array(vec![StackItem::ByteString(vec![9;20])])]}));
	assert_eq!(p.get_blocked_accounts_up_to(1, 2).await.unwrap(), [H160::repeat_byte(9)]);
	let calls = provider.take_requests();
	assert_eq!(calls.len(), 2);
	assert_eq!(calls[0].1[1], "getBlockedAccounts");
	assert_eq!(calls[1].0, "invokescript");
}

#[tokio::test]
async fn policy_iterators_reject_multiple_results_and_close_session_before_returning() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let p = PolicyContract::new(Some(&client));
	provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"it"},StackItem::Integer(1)]}));
	provider.push_result("terminatesession", json!(true));
	assert!(matches!(
		p.get_whitelist_fee_contracts_up_to(1, 2).await,
		Err(ContractError::InvalidResponse(_))
	));
	let calls = provider.take_requests();
	assert_eq!(calls.len(), 2);
	assert_eq!(calls[1], ("terminatesession".into(), json!(["s"])));
}

#[tokio::test]
async fn expanded_iterator_reads_inline_without_an_rpc_session() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	for values in
		[vec![], vec![StackItem::Integer(1), StackItem::Integer(2), StackItem::Integer(3)]]
	{
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[
				{"type":"InteropInterface","iterator":values}
			]}),
		);
		let iter = contract
			.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
			.await
			.unwrap();
		assert_eq!(iter.collect_all(2).await.unwrap(), values);
		assert_eq!(provider.take_requests().len(), 1);
	}
}

#[tokio::test]
async fn expanded_iterator_preserves_session_prefix_and_remaining_limit() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[
		{"type":"InteropInterface","interface":"IIterator","id":"it","iterator":[StackItem::Integer(1),StackItem::Integer(2)]}
	]}));
	provider.push_result("traverseiterator", json!([StackItem::Integer(3)]));
	provider.push_result("terminatesession", json!(true));
	let iter = contract
		.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
		.await
		.unwrap();
	let values = iter.collect_up_to(3, 10).await.unwrap();
	assert_eq!(values, [StackItem::Integer(1), StackItem::Integer(2), StackItem::Integer(3)]);
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 3);
	assert_eq!(requests[1], ("traverseiterator".into(), json!(["s", "it", 1])));
	assert_eq!(requests[2], ("terminatesession".into(), json!(["s"])));
}

#[tokio::test]
async fn expanded_iterator_truncation_is_not_exhaustion() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[
			{"type":"InteropInterface","iterator":[StackItem::Integer(7)],"truncated":true}
		]}),
	);
	for limit in [1, 2, usize::MAX] {
		let iter = contract
			.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
			.await
			.unwrap();
		assert!(!iter.has_session());
		assert!(iter.is_truncated());
		assert!(iter.traverse(0).await.unwrap().is_empty());
		let result = iter.collect_up_to(limit, 2).await;
		if limit == 1 {
			assert_eq!(result.unwrap(), [StackItem::Integer(7)]);
		} else {
			assert!(matches!(result, Err(ContractError::IteratorTruncated)));
		}
		assert_eq!(provider.take_requests().len(), 1);
	}
}

#[tokio::test]
async fn expanded_iterator_prefix_can_satisfy_a_limit_without_traversal() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","session":"s","stack":[
			{"type":"InteropInterface","id":"i","iterator":[StackItem::Integer(1),StackItem::Integer(2)]}
		]}),
	);
	provider.push_result("terminatesession", json!(true));
	let iter = contract
		.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
		.await
		.unwrap();
	assert!(iter.has_session());
	assert!(!iter.is_truncated());
	assert_eq!(iter.collect_up_to(1, 32).await.unwrap(), [StackItem::Integer(1)]);
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 2);
	assert_eq!(requests[1], ("terminatesession".into(), json!(["s"])));
}

#[tokio::test]
async fn expanded_iterator_invalid_data_closes_session_even_if_cleanup_fails() {
	for (values, truncated) in [
		(json!("bad"), json!(false)),
		(json!([]), json!("true")),
		(json!([{"type":"invalid"}]), json!(false)),
	] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","session":"s","stack":[
				{"type":"InteropInterface","id":"i","iterator":values,"truncated":truncated}
			]}),
		);
		provider.push_result("terminatesession", json!(false));
		let err = contract.get_blocked_accounts().await.unwrap_err();
		assert!(err.to_string().contains("stack[0]"), "{err}");
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[1], ("terminatesession".into(), json!(["s"])));
	}
}

#[tokio::test]
async fn invalid_iterator_response_closes_the_open_session() {
	for id in [None, Some(""), Some("  ")] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		let result = iterator_invocation_result("session", "id")
			.with_iterator_ids(vec![id.map(str::to_owned)]);
		provider.push_result("invokefunction", serde_json::to_value(result).unwrap());
		provider.push_result("terminatesession", json!(true));
		assert!(matches!(
			contract.get_blocked_accounts().await,
			Err(ContractError::InvalidResponse(_))
		));
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[1], ("terminatesession".into(), json!(["session"])));
	}
}

#[tokio::test]
async fn unwrap_iterator_respects_the_limit_before_mapping() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	let empty = contract
		.call_function_and_unwrap_iterator("items", vec![], 0, Ok)
		.await
		.unwrap();
	assert!(empty.is_empty());
	assert!(provider.take_requests().is_empty());
	provider.push_result(
		"invokescript",
		json!({
			"state":"HALT", "gasconsumed":"1", "stack":[StackItem::Array(vec![StackItem::Integer(1),StackItem::Integer(2)])]
		}),
	);
	let result = contract.call_function_and_unwrap_iterator("items", vec![], 1, Ok).await;
	assert!(matches!(result, Err(ContractError::InvalidResponse(_))));
}

#[tokio::test]
async fn test_get_blocked_accounts_iterator_rejects_invalid_items() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	let hash = contract.script_hash();

	provider.push_result_with_params(
		"invokefunction",
		json!([hash.to_hex(), "getBlockedAccounts", [], []]),
		serde_json::to_value(iterator_invocation_result("session-1", "iter-1")).unwrap(),
	);
	provider.push_result_with_params(
		"traverseiterator",
		json!(["session-1", "iter-1", 1]),
		serde_json::to_value(vec![StackItem::Integer(7)]).unwrap(),
	);

	let iterator = contract.get_blocked_accounts().await.unwrap();
	let result = iterator.traverse(1).await;
	assert!(matches!(
		result,
		Err(ContractError::UnexpectedReturnType(message))
			if message.contains("Hash160")
	));
}

#[tokio::test]
async fn test_get_whitelist_fee_contracts_iterator_rejects_invalid_items() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let contract = PolicyContract::new(Some(&client));
	let hash = contract.script_hash();

	provider.push_result_with_params(
		"invokefunction",
		json!([hash.to_hex(), "getWhitelistFeeContracts", [], []]),
		serde_json::to_value(iterator_invocation_result("session-2", "iter-2")).unwrap(),
	);
	provider.push_result_with_params(
		"traverseiterator",
		json!(["session-2", "iter-2", 1]),
		serde_json::to_value(vec![StackItem::Integer(11)]).unwrap(),
	);

	let iterator = contract.get_whitelist_fee_contracts().await.unwrap();
	let result = iterator.traverse(1).await;
	assert!(matches!(
		result,
		Err(ContractError::UnexpectedReturnType(message))
			if message.contains("WhitelistedContract")
	));
}

#[tokio::test]
async fn blocked_accounts_reject_invalid_batch_sizes_before_opening_iterator() {
	for batch_size in [0, i32::MAX as usize + 1] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		let result = contract.get_blocked_accounts_all_with_batch(batch_size).await;

		assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
		assert!(provider.take_requests().is_empty());
	}
}

#[tokio::test]
async fn whitelist_rejects_invalid_batch_sizes_before_opening_iterator() {
	for batch_size in [0, i32::MAX as usize + 1] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		let result = contract.get_whitelist_fee_contracts_all_with_batch(batch_size).await;

		assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
		assert!(provider.take_requests().is_empty());
	}
}
