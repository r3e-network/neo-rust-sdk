use super::*;
use crate::neo_clients::MockProvider;
use serde_json::json;

macro_rules! response {
	($name:literal) => {
		serde_json::from_str::<serde_json::Value>(include_str!(concat!(
			"../../../test_resources/responses/contract/nns_",
			$name,
			".json"
		)))
		.unwrap()["result"]
			.take()
	};
}

#[tokio::test]
async fn name_state_preserves_node_expiration_without_rescaling() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	for (wire, name, expiration) in [
		(response!("getNameState"), "getnamestatewithbytes.neo", 1_698_165_160_330_u64),
		(response!("invokefunction_properties_noAdmin"), "client2.neo", 1_677_933_305_472),
		(response!("invokefunction_properties"), "client1.neo", 1_646_214_292),
	] {
		provider.push_result("invokefunction", wire);
		let state = nns.get_name_state(name).await.unwrap();
		assert_eq!(state.name, name);
		assert_eq!(json!(state.expiration), expiration);
	}
}

#[tokio::test]
async fn resolve_txt_address_from_saved_node_response() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	provider.push_result("invokefunction", response!("resolve_typeTXT"));
	let name = NNSName::new("neow3j.neo").unwrap();
	let hash = nns.resolve_nns_text_record(&name).await.unwrap();
	assert_eq!(hash.to_address(), "NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r");
}

#[tokio::test]
async fn exact_fungible_builders_match_nns_direct_and_legacy_transfers() {
	use crate::{
		neo_contract::{FungibleTokenTrait, GasToken},
		neo_protocol::Account,
	};
	use num_bigint::BigInt;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let token = GasToken::new(Some(&client));
	let name = NNSName::new("neow3j.neo").unwrap();
	let from = H160::repeat_byte(0x42);
	let account = Account::from(from);
	let recipient = H160::from_address("NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r").unwrap();
	let max = (BigInt::from(1) << 255usize) - 1u32;
	for invalid in [BigInt::from(-1), &max + 1u32] {
		assert!(matches!(
			token
				.transfer_from_account_to_nns_exact(&account, &name, invalid.clone(), None)
				.await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(matches!(
			token.transfer_from_account_exact(&account, &recipient, invalid, None).await,
			Err(ContractError::InvalidArgError(_))
		));
	}
	assert!(provider.take_requests().is_empty());
	provider.push_result("invokefunction", response!("resolve_typeTXT"));
	let data = Some(ContractParameter::byte_array(vec![0, 255]));
	let expected = token
		.build_transfer_script_exact(&from, &recipient, max.clone(), data.clone())
		.await
		.unwrap();
	let unsigned = token
		.transfer_from_hash160_to_nns_exact(&from, &name, max.clone(), data.clone())
		.await
		.unwrap();
	assert_eq!(unsigned.script().as_ref(), Some(&expected));
	assert!(unsigned.signers().is_empty());
	for tx in [
		token
			.transfer_from_account_to_nns_exact(&account, &name, max.clone(), data.clone())
			.await
			.unwrap(),
		token
			.transfer_from_account_exact(&account, &recipient, max, data)
			.await
			.unwrap(),
	] {
		assert_eq!(tx.script().as_ref(), Some(&expected));
		assert_eq!(tx.signers().len(), 1);
		assert_eq!(tx.signers()[0].get_signer_hash(), &from);
	}
	assert_eq!(provider.take_requests().len(), 2);
	let offline = GasToken::<MockProvider>::new(None);
	let old = offline
		.transfer_from_account(&account, &recipient, i64::MAX, None)
		.await
		.unwrap();
	let exact = offline
		.transfer_from_account_exact(&account, &recipient, i64::MAX.into(), None)
		.await
		.unwrap();
	assert_eq!(old.script(), exact.script());
	assert_eq!(old.signers(), exact.signers());
}

#[tokio::test]
async fn nns_fungible_transfer_encodes_the_resolved_address() {
	use crate::neo_contract::{FungibleTokenTrait, GasToken};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let token = GasToken::new(Some(&client));
	let name = NNSName::new("neow3j.neo").unwrap();
	let from = H160::repeat_byte(0x42);
	provider.push_result("invokefunction", response!("resolve_typeTXT"));
	let resolved = token.transfer_from_hash160_to_nns(&from, &name, 7, None).await.unwrap();
	let recipient = H160::from_address("NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r").unwrap();
	let direct = token.transfer_from_hash160(&from, &recipient, 7, None).await.unwrap();
	assert_eq!(resolved.script(), direct.script());
	assert_eq!(provider.take_requests().len(), 1);
}

#[tokio::test]
async fn record_methods_and_type_codes_reach_the_selected_contract() {
	let provider = MockProvider::new();
	let resolver = H160(std::array::from_fn(|i| i as u8));
	let base = RpcClient::new(provider.clone());
	let previous = base.nns_resolver();
	let client = base.clone().with_nns_resolver(resolver);
	assert_eq!(base.nns_resolver(), previous);
	assert_eq!(client.clone().nns_resolver(), resolver);
	let nns = NeoNameService::new(Some(&client)).unwrap();
	for (kind, code, raw, stored, via_alias, resolved) in [
		(
			RecordType::A,
			1,
			response!("getRecord_typeA"),
			"127.0.0.1",
			response!("resolve_typeA"),
			"157.0.0.1",
		),
		(
			RecordType::CNAME,
			5,
			response!("getRecord_typeCNAME"),
			"second.client1.neo",
			response!("resolve_typeCNAME"),
			"neow3j.io",
		),
		(
			RecordType::TXT,
			16,
			response!("getRecord_typeTXT"),
			"textRecord",
			response!("resolve_typeTXT"),
			"NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r",
		),
		(
			RecordType::AAAA,
			28,
			response!("getRecord_typeAAAA"),
			"2001:0db8:0000:0000:0000:ff00:0042:8329",
			response!("resolve_typeAAAA"),
			"3001:2:3:4:5:6:7:8",
		),
	] {
		provider.push_result("invokefunction", raw);
		assert_eq!(nns.get_record("sub.alice.neo", kind).await.unwrap().as_deref(), Some(stored));
		provider.push_result("invokefunction", via_alias);
		assert_eq!(nns.resolve("sub.alice.neo.", kind).await.unwrap().as_deref(), Some(resolved));
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		for ((rpc, params), method) in requests.into_iter().zip(["getRecord", "resolve"]) {
			assert_eq!(rpc, "invokefunction");
			assert_eq!(params[0], resolver.to_hex());
			assert_eq!(params[1], method);
			assert_eq!(
				params[2],
				json!([{"type":"String","value":"sub.alice.neo"},{"type":"Integer","value":code.to_string()}])
			);
		}
	}
}

#[tokio::test]
async fn absent_and_faulted_records_are_distinct_from_invalid_addresses() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	provider.push_result("invokefunction", response!("noRecordOfDomain"));
	assert_eq!(nns.get_record("alice.neo", RecordType::A).await.unwrap(), None);
	assert_eq!(nns.resolve("alice.neo", RecordType::TXT).await.unwrap(), None);
	assert!(matches!(
		nns.resolve_address("alice.neo").await,
		Err(ContractError::UnresolvableDomainName(_))
	));
	provider.push_result("invokefunction", response!("getRecord_notRegistered"));
	assert!(matches!(
		nns.get_record("alice.neo", RecordType::TXT).await,
		Err(ContractError::InvocationFailed(_))
	));
	for items in [
		vec![],
		vec![StackItem::Integer(42)],
		vec![StackItem::ByteString(vec![b'a'; 20])],
		vec![StackItem::ByteString(b"NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8s".to_vec())],
		vec![
			StackItem::ByteString(b"NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r".to_vec()),
			StackItem::Null,
		],
	] {
		provider.push_result("invokefunction", json!({"state":"HALT","stack":items}));
		assert!(nns.resolve_address("alice.neo").await.is_err());
	}
}

#[tokio::test]
async fn record_iterator_and_in_vm_expansion_return_same_rows() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	let response = response!("unwrapAllRecords");
	provider.push_result("invokescript", response.clone());
	let records = nns.get_all_records_unwrapped("unwrapallrecords.neo", 2).await.unwrap();
	assert_eq!(
		records,
		[
			RecordState::new("unwrapallrecords.neo".into(), RecordType::CNAME, "neow3j.neo".into()),
			RecordState::new(
				"unwrapallrecords.neo".into(),
				RecordType::TXT,
				"unwrapAllRecordsTXT".into()
			),
		]
	);
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[
			{"type":"InteropInterface","iterator":response["stack"][0]["value"]}
		]}),
	);
	let iter = nns.get_all_records("unwrapallrecords.neo").await.unwrap();
	assert_eq!(iter.collect_all(1).await.unwrap(), records);
	provider.push_result("invokescript", response!("unwrapRoots"));
	assert_eq!(nns.get_roots_unwrapped(2).await.unwrap(), ["eth", "neo"]);
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 3);
	assert_eq!(requests[1].1[1], "getAllRecords");
	assert_eq!(requests[1].1[2][0]["value"], "unwrapallrecords.neo");
}

#[tokio::test]
async fn record_updates_validate_payloads_and_preserve_valid_input() {
	let nns = NeoNameService::<MockProvider>::with_script_hash(H160::repeat_byte(0x11), None);
	for (kind, value) in [
		(RecordType::A, "256.0.0.1"),
		(RecordType::AAAA, "bad:ip"),
		(RecordType::CNAME, "invalid"),
		(RecordType::TXT, "🦀".repeat(64).as_str()),
	] {
		assert!(matches!(
			nns.set_record("alice.neo", kind, value).await,
			Err(ContractError::InvalidArgError(_))
		));
	}
	for (kind, value) in [
		(RecordType::A, "1.2.3.4"),
		(RecordType::AAAA, "2001:db8::1"),
		(RecordType::CNAME, "target.neo"),
		(RecordType::TXT, "a".repeat(255).as_str()),
	] {
		assert!(nns.set_record("sub.alice.neo", kind, value).await.unwrap().script().is_some());
	}
}

#[tokio::test]
async fn invalid_arguments_do_not_issue_rpc_requests() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	assert!(nns.add_root("invalid.root").await.is_err());
	assert!(nns.get_price(0).await.is_err());
	assert!(nns.is_available("sub.alice.neo").await.is_err());
	assert!(nns.renew("alice.neo", 0).await.is_err());
	assert!(nns.renew("alice.neo", 11).await.is_err());
	assert!(nns.set_record("invalid", RecordType::TXT, "test").await.is_err());
	assert!(nns.delete_record("invalid", RecordType::TXT).await.is_err());
	assert!(nns.resolve("alice.neo..", RecordType::TXT).await.is_err());
	assert!(nns.get_name_state("bad.").await.is_err());
	assert!(nns.get_all_records_unwrapped("alice.neo", 0).await.unwrap().is_empty());
	assert!(provider.take_requests().is_empty());
	provider.push_result("invokefunction", response!("invokefunction_getPrice"));
	assert_eq!(nns.get_price(5).await.unwrap(), 1_000_000_000);
	let request = provider.take_requests().pop_front().unwrap().1;
	assert_eq!(request[1], "getPrice");
	assert_eq!(request[2], json!([{"type":"Integer","value":"5"}]));
}

#[tokio::test]
async fn divisible_nns_transfers_preserve_large_amounts_and_signers() {
	use crate::{neo_contract::NftContract, neo_protocol::Account};
	use num_bigint::BigInt;
	let provider = MockProvider::new();
	let resolver = H160::repeat_byte(0x31);
	let client = RpcClient::new(provider.clone()).with_nns_resolver(resolver);
	let mut nft = NftContract::new(&H160::repeat_byte(0x32), Some(&client));
	nft.set_decimals(30);
	let sender = H160::repeat_byte(0x42);
	let account = Account::from(sender);
	let recipient = H160::from_address("NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r").unwrap();
	provider.push_result_with_partial_params(
		"invokefunction",
		json!([resolver.to_hex(), "resolve"]),
		response!("resolve_typeTXT"),
	);
	let units = BigInt::from(1) << 90usize;
	let resolved = nft
		.transfer_divisible_from_name_exact(
			&account,
			"neow3j.neo",
			units.clone(),
			vec![0, 255],
			None,
		)
		.await
		.unwrap();
	assert_eq!(resolved.signers().len(), 1);
	assert_eq!(resolved.signers()[0].get_signer_hash(), &sender);
	let script = resolved.script().clone();
	let direct = nft
		.transfer_divisible_from_hashes_exact(&sender, &recipient, units, vec![0, 255], None)
		.await
		.unwrap();
	assert_eq!(direct.script(), &script);
	assert_eq!(provider.take_requests().len(), 1);
}

#[tokio::test]
async fn nft_account_transfer_supports_both_nns_and_addresses_after_owner_check() {
	use crate::{neo_contract::NftContract, neo_protocol::Account};
	let provider = MockProvider::new();
	let resolver = H160::repeat_byte(0x31);
	let client = RpcClient::new(provider.clone()).with_nns_resolver(resolver);
	let collection = H160::repeat_byte(0x32);
	let mut nft = NftContract::new(&collection, Some(&client));
	nft.set_decimals(0);
	let sender = H160(std::array::from_fn(|i| i as u8));
	let account = Account::from(sender);
	let addr = "NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r";
	provider.push_result_with_partial_params(
		"invokefunction",
		json!([collection.to_hex(), "ownerOf"]),
		json!({"state":"HALT","stack":[StackItem::ByteString(sender.to_le_vec())]}),
	);
	provider.push_result_with_partial_params(
		"invokefunction",
		json!([resolver.to_hex(), "resolve"]),
		response!("resolve_typeTXT"),
	);
	let token_id = vec![0, 255];
	let resolved = nft
		.transfer_from_name(&account, "neow3j.neo", token_id.clone(), None)
		.await
		.unwrap();
	assert_eq!(resolved.signers().len(), 1);
	assert_eq!(resolved.signers()[0].get_signer_hash(), &sender);
	let calls = provider.take_requests();
	assert_eq!(calls.len(), 2);
	assert_eq!(calls[0].1[1], "ownerOf");
	assert_eq!(calls[1].1[1], "resolve");
	let script = resolved.script().clone();
	let direct = nft.transfer_from_name(&account, addr, token_id.clone(), None).await.unwrap();
	assert_eq!(direct.script(), &script);
	assert_eq!(provider.take_requests().len(), 1);
	let other = Account::from(H160::repeat_byte(0x44));
	assert!(
		nft.transfer_from_name(&other, "neow3j.neo", token_id.clone(), None)
			.await
			.is_err()
	);
	assert_eq!(provider.take_requests().len(), 1);
	assert!(nft.transfer_from_name(&account, "broken!", token_id, None).await.is_err());
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn nft_recipient_uses_the_client_resolver_and_bypasses_unrelated_tokens() {
	use crate::neo_contract::NftContract;
	let provider = MockProvider::new();
	let resolver = H160::repeat_byte(0x31);
	let client = RpcClient::new(provider.clone()).with_nns_resolver(resolver);
	let mut nft = NftContract::new(&H160::repeat_byte(0x22), Some(&client));
	nft.set_decimals(0);
	provider.push_result("invokefunction", response!("resolve_typeTXT"));
	let script = nft
		.transfer_to_name("neow3j.neo", vec![2, 3], None)
		.await
		.unwrap()
		.script()
		.clone();
	let recipient = H160::from_address("NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r").unwrap();
	let direct = nft.transfer_inner(recipient, vec![2, 3], None).await.unwrap();
	assert_eq!(&script, direct.script());
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 1);
	assert_eq!(requests[0].1[0], resolver.to_hex());
	let other = H160::repeat_byte(0x12);
	let explicit = NeoNameService::with_script_hash(other, Some(&client));
	assert_eq!(explicit.resolve_address("neow3j.neo").await.unwrap(), recipient);
	assert_eq!(provider.take_requests()[0].1[0], other.to_hex());
}

#[test]
fn name_state_round_trips_with_an_omitted_admin() {
	let state = NameState { name: "alice.neo".into(), expiration: 100, admin: None };
	let value = serde_json::to_value(&state).unwrap();
	assert!(value.get("admin").is_none());
	assert_eq!(serde_json::from_value::<NameState>(value).unwrap(), state);
}

#[tokio::test]
async fn name_state_checks_faults_and_property_types() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::with_script_hash(H160::repeat_byte(0x11), Some(&client));
	let reply = |state: &str, name: StackItem, expiration: StackItem| {
		let map = StackItem::Map(vec![
			(StackItem::ByteString(b"name".to_vec()), name),
			(StackItem::ByteString(b"expiration".to_vec()), expiration),
			(StackItem::ByteString(b"admin".to_vec()), StackItem::Buffer((0..20).collect())),
		]);
		provider.push_result("invokefunction", json!({"state":state, "stack":[map]}));
	};
	let name = StackItem::ByteString(b"alice.neo".to_vec());
	reply("FAULT", name.clone(), StackItem::Integer(42));
	assert!(matches!(
		nns.get_name_state(b"alice.neo").await,
		Err(ContractError::InvocationFailed(_))
	));
	reply("HALT", name.clone(), StackItem::Boolean(true));
	assert!(nns.get_name_state(b"alice.neo").await.is_err());
	reply("HALT", StackItem::Buffer(vec![0xff]), StackItem::Integer(42));
	assert!(nns.get_name_state(b"alice.neo").await.is_err());
	reply("HALT", name, StackItem::Integer(42));
	let state = nns.get_name_state("alice.neo").await.unwrap();
	assert_eq!(state.admin, Some(H160(std::array::from_fn(|i| 19 - i as u8))));
	assert_eq!(serde_json::from_value::<NameState>(json!(state)).unwrap(), state);
}

#[tokio::test]
async fn record_lists_reject_unrelated_domains_including_suffix_matches() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	for name in ["other.neo", "malice.neo", ".alice.neo", "sub..alice.neo"] {
		let row = StackItem::Struct(vec![
			StackItem::ByteString(name.as_bytes().to_vec()),
			StackItem::Integer(16),
			StackItem::ByteString(b"hello".to_vec()),
		]);
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[row]}]}),
		);
		let iter = nns.get_all_records("alice.neo").await.unwrap();
		assert!(iter.collect_all(1).await.is_err(), "{name}");
		provider.push_result(
			"invokescript",
			json!({"gasconsumed":"1","state":"HALT","stack":[StackItem::Array(vec![row])]}),
		);
		assert!(nns.get_all_records_unwrapped("alice.neo", 1).await.is_err(), "{name}");
	}
}

#[tokio::test]
async fn root_iterators_reject_non_root_labels() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	for label in ["", "alice.neo", "-root", "NEO", "1neo"] {
		let row = StackItem::ByteString(label.as_bytes().to_vec());
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[row]}]}),
		);
		assert!(nns.get_roots().await.unwrap().collect_all(1).await.is_err(), "{label}");
		provider.push_result(
			"invokescript",
			json!({"gasconsumed":"1","state":"HALT","stack":[StackItem::Array(vec![row])]}),
		);
		assert!(nns.get_roots_unwrapped(1).await.is_err(), "{label}");
	}
}

#[tokio::test]
async fn unavailable_name_alone_is_insufficient_to_renew_or_assign_an_admin() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	provider.push_result(
		"invokefunction",
		json!({"state":"FAULT","exception":"Name not registered","stack":[]}),
	);
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Integer(-1),StackItem::Boolean(false)]}));
	for result in [
		nns.renew("x.neo", 1).await,
		nns.set_admin("x.neo", H160::repeat_byte(1)).await,
		nns.clear_admin("x.neo").await,
	] {
		assert!(
			matches!(result,Err(ContractError::InvocationFailed(reason)) if reason == "Name not registered")
		);
	}
	provider.push_result("invokefunction", response!("invokefunction_properties"));
	assert!(nns.renew("client1.neo", 1).await.is_ok());
}

#[tokio::test]
async fn registration_quotes_check_shape_and_never_treat_restricted_as_available() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	assert!(nns.get_registration_quote("abc.alice.neo").await.is_err());
	assert!(nns.get_registration("abc.alice.neo").await.is_err());
	assert!(provider.take_requests().is_empty());
	for (price, available) in [(0, true), (-1, false), (50000000, false)] {
		provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Integer(price),StackItem::Boolean(available)]}));
		let quote = nns.get_registration_quote("alice.neo").await.unwrap();
		assert_eq!(
			(quote.price, quote.available, quote.requires_committee()),
			(price, available, price < 0)
		);
		assert_eq!(provider.take_requests().len(), 1);
	}
	for stack in [
		vec![],
		vec![StackItem::Integer(1)],
		vec![StackItem::Boolean(false), StackItem::Boolean(false)],
		vec![StackItem::Integer(1), StackItem::Integer(1)],
		vec![StackItem::Integer(-1), StackItem::Boolean(true)],
		vec![StackItem::Integer(1), StackItem::Boolean(false), StackItem::Null],
	] {
		provider.push_result(
			"invokescript",
			json!({"state":"HALT","gasconsumed":"1","stack":stack,"session":"bad"}),
		);
		provider.push_result("terminatesession", json!(true));
		assert!(nns.get_registration_quote("alice.neo").await.is_err());
		assert_eq!(
			provider.take_requests().back().unwrap(),
			&("terminatesession".into(), json!(["bad"]))
		);
	}
}

#[tokio::test]
async fn registration_matches_token_and_preserves_hash_order_and_expiration() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	let properties = response!("invokefunction_properties_noAdmin")["stack"][0].clone();
	for size in [19, 20] {
		let owner = StackItem::ByteString((0..size).collect());
		provider.push_result(
			"invokescript",
			json!({"state":"HALT","gasconsumed":"1","stack":[owner,properties]}),
		);
		let result = nns.get_registration("client2.neo").await;
		if size == 19 {
			assert!(result.is_err());
			continue;
		}
		let detail = result.unwrap();
		assert_eq!(detail.owner, H160(std::array::from_fn(|i| 19 - i as u8)));
		assert_eq!(detail.state.expiration, 1_677_933_305_472);
		assert_eq!(detail.state.admin, None);
		assert_eq!(detail.state.name, "client2.neo");
		assert!(nns.get_registration("alice.neo").await.is_err());
	}
}

#[tokio::test]
async fn clear_admin_uses_null_and_registration_can_be_built_offline() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Integer(0),StackItem::Boolean(false)]}));
	let script = nns.clear_admin("alice.neo").await.unwrap();
	let bytes = script.script().as_ref().unwrap();
	assert_eq!(bytes[0], 0x0b); // PUSHNULL
	assert!(bytes.windows(8).any(|b| b == b"setAdmin"));
	assert!(script.signers().is_empty());
	let zero = nns.set_admin("alice.neo", H160::zero()).await.unwrap();
	assert_ne!(script.script(), zero.script());
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Integer(0),StackItem::Boolean(true)]}));
	assert!(matches!(
		nns.clear_admin("alice.neo").await,
		Err(ContractError::DomainNameNotRegistered(_))
	));
	let offline = NeoNameService::<MockProvider>::with_script_hash(nns.script_hash(), None);
	let owner = H160::repeat_byte(1);
	assert!(offline.build_registration("sub.alice.neo", owner).await.is_err());
	provider
		.push_result("invokefunction", json!({"state":"HALT","stack":[StackItem::Boolean(true)]}));
	assert_eq!(
		offline.build_registration("alice.neo", owner).await.unwrap().script(),
		nns.register("alice.neo", owner).await.unwrap().script()
	);
}

#[tokio::test]
async fn bounded_nns_queries_expand_only_bare_handles_and_close_failed_sessions() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	assert!(nns.get_roots_up_to(0, 1).await.unwrap().is_empty());
	assert!(nns.get_all_records_up_to("alice.neo", 1, 0).await.is_err());
	assert!(nns.get_all_records_up_to("sub.alice.neo", 0, 1).await.is_err());
	assert!(provider.take_requests().is_empty());
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[{"type":"InteropInterface"}]}),
	);
	provider.push_result("invokescript", response!("unwrapRoots"));
	assert_eq!(nns.get_roots_up_to(2, 1).await.unwrap(), ["eth", "neo"]);
	provider.push_result("invokescript", response!("unwrapAllRecords"));
	assert_eq!(nns.get_all_records_up_to("unwrapallrecords.neo", 2, 1).await.unwrap().len(), 2);
	assert_eq!(provider.take_requests().len(), 4);
	let row = StackItem::Struct(vec![
		StackItem::Buffer(b"sub.alice.neo".to_vec()),
		StackItem::Integer(16),
		StackItem::Buffer(b"txt".to_vec()),
	]);
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[row],"truncated":true}]}),
	);
	assert_eq!(
		nns.get_all_records_up_to("alice.neo", 1, 1).await.unwrap()[0].name,
		"sub.alice.neo"
	);
	assert!(matches!(
		nns.get_all_records_up_to("alice.neo", 2, 1).await,
		Err(ContractError::IteratorTruncated)
	));
	assert_eq!(provider.take_requests().len(), 2);
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"i"}]}),
	);
	provider.push_result("traverseiterator", json!([row]));
	provider.push_result("terminatesession", json!(true));
	assert!(nns.get_all_records_up_to("other.neo", 1, 1).await.is_err());
	let requests = provider.take_requests();
	assert_eq!(requests.len(), 3);
	assert_eq!(requests.back().unwrap(), &("terminatesession".into(), json!(["s"])));
}

#[tokio::test]
async fn previews_use_the_offline_script_and_retain_scope_order() {
	use crate::neo_builder::AccountSigner;
	use NameServiceChange::*;
	use base64::{Engine, engine::general_purpose::STANDARD};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let service = NeoNameService::new(Some(&client)).unwrap();
	let offline = NeoNameService::<MockProvider>::with_script_hash(service.script_hash(), None);
	let name = "rustsdk.neo";
	let owner = H160::repeat_byte(0x11);
	let other = H160::repeat_byte(0x22);
	let signers = [owner, other].map(|h| AccountSigner::called_by_entry_hash160(h).unwrap().into());
	for change in [
		AddRoot("neo"),
		SetPrice(&[100000001, -1, 0, 1]),
		Register { name, owner },
		Renew { name, years: 2 },
		SetAdmin { name, admin: Some(other) },
		SetAdmin { name, admin: None },
		SetRecord { name, record_type: RecordType::TXT, data: "hello" },
		DeleteRecord { name, record_type: RecordType::TXT },
	] {
		let expected = offline.build_change(change).await.unwrap();
		assert!(expected.signers().is_empty());
		let (stack, expiration) = match change {
			Register { .. } => (vec![StackItem::Boolean(true)], None),
			Renew { .. } => (vec![StackItem::Integer(1822053833652)], Some(1822053833652u64)),
			_ => (vec![StackItem::Null], None),
		};
		provider.push_result(
			"invokescript",
			json!({
				"state":"HALT","stack":stack,"gasconsumed":"2.00000001","session":"s"
			}),
		);
		provider.push_result("terminatesession", json!(true));
		let preview = service.preview_change(change, &signers).await.unwrap();
		assert_eq!(preview.expiration, expiration);
		assert_eq!(preview.gas_consumed, 200000001);
		assert_eq!(expected.script().as_ref(), Some(&preview.script));
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[0].0, "invokescript");
		let args = &requests[0].1;
		assert_eq!(args[0], STANDARD.encode(&preview.script));
		for (index, account) in [owner, other].iter().enumerate() {
			assert_eq!(args[1][index]["account"], json!(account));
			assert_eq!(args[1][index]["scopes"], "CalledByEntry");
		}
		assert_eq!(requests[1], ("terminatesession".into(), json!(["s"])));
	}
}

#[tokio::test]
async fn changes_check_the_method_result_and_propagate_faults_even_on_cleanup_failure() {
	use NameServiceChange::*;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let service = NeoNameService::new(Some(&client)).unwrap();
	let name = "rustsdk.neo";
	let register = Register { name, owner: H160::repeat_byte(1) };
	let renew = Renew { name, years: 1 };
	let clear = SetAdmin { name, admin: None };
	for (change, stack) in [
		(register, vec![]),
		(register, vec![StackItem::Null]),
		(register, vec![StackItem::Integer(1)]),
		(register, vec![StackItem::Boolean(true), StackItem::Null]),
		(renew, vec![]),
		(renew, vec![StackItem::Boolean(true)]),
		(renew, vec![StackItem::Integer(0)]),
		(renew, vec![StackItem::Integer(-1)]),
		(renew, vec![StackItem::BigInteger(vec![1; 10])]),
		(clear, vec![StackItem::Boolean(false)]),
		(clear, vec![StackItem::Integer(1)]),
		(clear, vec![StackItem::Null, StackItem::Null]),
	] {
		provider.push_result(
			"invokescript",
			json!({
				"state":"HALT","stack":stack,"session":"closed","gasconsumed":"1"
			}),
		);
		provider.push_result("terminatesession", json!(true));
		assert!(service.preview_change(change, &[]).await.is_err(), "{change:?}: {stack:?}");
		assert_eq!(provider.take_requests().back().unwrap().0, "terminatesession");
	}
	provider.push_result(
		"invokescript",
		json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Boolean(false)]}),
	);
	assert!(
		matches!(service.preview_change(register,&[]).await,Err(ContractError::DomainNameNotAvailable(n)) if n==name)
	);
	provider.push_result("invokescript",json!({
		"state":"FAULT","stack":[StackItem::Boolean(true)],"exception":"No authorization","gasconsumed":"1","session":"s"
	}));
	provider.push_result("terminatesession", json!(false));
	assert!(
		matches!(service.preview_change(register,&[]).await,Err(ContractError::InvocationFailed(s)) if s=="No authorization")
	);
	assert_eq!(provider.take_requests().back().unwrap().0, "terminatesession");
}

#[tokio::test]
async fn price_schedule_and_offline_change_validation_precede_rpc() {
	use NameServiceChange::*;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::new(Some(&client)).unwrap();
	let max = NeoNameService::<MockProvider>::MAX_ANNUAL_PRICE;
	for invalid in [vec![], vec![-1], vec![0, -2], vec![max + 1], vec![1, max + 1]] {
		assert!(nns.set_price(&invalid).await.is_err());
		assert!(nns.preview_change(SetPrice(&invalid), &[]).await.is_err());
	}
	assert!(nns.set_price(&[max, -1, 0, max]).await.is_ok());
	for change in [
		AddRoot("alice.neo"),
		Renew { name: "rustsdk.neo", years: 11 },
		SetAdmin { name: "sub.rustsdk.neo", admin: None },
		SetRecord { name: "rustsdk.neo", record_type: RecordType::CNAME, data: "-bad.neo" },
		DeleteRecord { name: "", record_type: RecordType::TXT },
	] {
		assert!(nns.build_change(change).await.is_err());
		assert!(nns.preview_change(change, &[]).await.is_err());
	}
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn root_iterator_requires_utf8_bytes() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::with_script_hash(H160::zero(), Some(&client));
	for invalid in [StackItem::Integer(1), StackItem::ByteString(vec![0xff])] {
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[
				{"type":"InteropInterface","iterator":[invalid]}
			]}),
		);
		assert!(nns.get_roots().await.unwrap().collect_all(1).await.is_err());
	}
}

#[tokio::test]
async fn get_name_state_accepts_null_admin_and_set_admin_allows_registered_domain() {
	let provider = MockProvider::new();
	provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Integer(1),StackItem::Boolean(false)]}));
	let client = RpcClient::new(provider.clone());
	let nns = NeoNameService::with_script_hash(H160::repeat_byte(0x11), Some(&client));
	let builder = nns.set_admin("alice.neo", H160::repeat_byte(0x22)).await.unwrap();
	assert!(builder.script().is_some());

	provider.push_result(
		"invokefunction",
		json!({
			"script": "",
			"state": "HALT",
			"gasconsumed": "100000",
			"stack": [{
				"type": "Map",
				"value": [
					{ "key": { "type": "ByteString", "value": "bmFtZQ==" }, "value": { "type": "ByteString", "value": "YWxpY2UubmVv" } },
					{ "key": { "type": "ByteString", "value": "ZXhwaXJhdGlvbg==" }, "value": { "type": "Integer", "value": "9999999" } },
					{ "key": { "type": "ByteString", "value": "YWRtaW4=" }, "value": { "type": "Any" } }
				]
			}]
		}),
	);
	let state = nns.get_name_state(b"alice.neo").await.unwrap();
	assert_eq!(state.name, "alice.neo");
	assert_eq!(state.admin, None);
}
