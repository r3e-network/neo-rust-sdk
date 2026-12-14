use super::*;
use crate::neo_clients::{MockProvider, RpcClient};
use serde_json::json;

#[tokio::test]
async fn token_iterators_only_accept_binary_token_ids() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));
	provider.push_result("invokefunction", json!({"state":"HALT","stack":[
		{"type":"InteropInterface","iterator":[StackItem::Buffer(vec![1]), StackItem::ByteString(vec![2])]}
	]}));
	assert_eq!(nft.tokens().await.unwrap().collect_all(1).await.unwrap(), [vec![1], vec![2]]);
	provider.push_result(
		"invokefunction",
		json!({"state":"HALT","stack":[
			{"type":"InteropInterface","iterator":[{"type":"Integer","value":"18446744073709551616"}]}
		]}),
	);
	let result = nft.tokens_of(H160::zero()).await.unwrap().collect_all(1).await;
	assert!(matches!(result, Err(ContractError::UnexpectedReturnType(_))), "{result:?}");
}

#[tokio::test]
async fn nft_properties_reject_duplicate_or_non_text_names() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));
	let name = StackItem::ByteString(b"name".to_vec());
	for bad in [
		StackItem::Buffer(b"name".to_vec()),
		name.clone(),
		StackItem::ByteString(vec![0xff]),
		StackItem::Integer(1),
	] {
		let entries = vec![(name.clone(), StackItem::Integer(1)), (bad, StackItem::Integer(2))];
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[StackItem::Map(entries)]}),
		);
		assert!(nft.properties(vec![1]).await.is_err());
	}
}

#[tokio::test]
async fn nft_exact_balances_preserve_vm_integers_and_request_shapes() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nft = NftContract::new(&H160::repeat_byte(5), Some(&client));
	let owner = H160::repeat_byte(7);
	let max = (BigInt::from(1) << 255usize) - 1u32;
	nft.set_decimals(77);
	let response =
		|value: String| json!({"state":"HALT","stack":[{"type":"Integer","value":value}]});
	provider.push_result("invokefunction", response(max.to_string()));
	assert_eq!(nft.balance_of_exact(owner).await.unwrap(), max);
	assert_eq!(nft.balance_of_divisible_exact(owner, vec![0, 255]).await.unwrap(), max);
	let calls = provider.take_requests();
	assert_eq!(calls.len(), 2);
	for (_, args) in &calls {
		assert_eq!(args[1], "balanceOf");
		assert_eq!(args[2][0], json!(ContractParameter::h160(&owner)));
	}
	assert_eq!(calls[0].1[2].as_array().unwrap().len(), 1);
	assert_eq!(calls[1].1[2][1], json!({"type":"ByteArray","value":"AP8="}));
	assert!(nft.balance_of(owner).await.is_err());
	assert!(nft.balance_of_divisible(owner, vec![0, 255]).await.is_err());
	for invalid in ["-1".to_owned(), (max + 1u32).to_string()] {
		provider.push_result("invokefunction", response(invalid));
		assert!(nft.balance_of_exact(owner).await.is_err());
		assert!(nft.balance_of_divisible_exact(owner, vec![0, 255]).await.is_err());
	}
}

#[tokio::test]
async fn divisible_scripts_match_neo_go_for_zero_large_and_maximum_amounts() {
	// Generated independently with NeoGo v0.123.0 smartcontract.CreateCallScript.
	let contract =
		H160::from_slice(&hex::decode("939291908f8e8d8c8b8a89888786858483828180").unwrap());
	let from = H160::from_slice(&hex::decode("131211100f0e0d0c0b0a09080706050403020100").unwrap());
	let to = H160::from_slice(&hex::decode("535251504f4e4d4c4b4a49484746454443424140").unwrap());
	let mut nft = NftContract::<MockProvider>::new(&contract, None);
	nft.set_decimals(77);
	let account = Account::from(from);
	let max = (BigInt::from(1) << 255usize) - 1u32;
	for (units, operand) in [
		(max, "05ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f"),
		(BigInt::from(4_294_967_299u64), "030300000001000000"),
		(BigInt::from(0), "10"),
	] {
		let expected = hex::decode(format!(
			concat!(
				"0c046d656d6f0c0200ff{}",
				"0c14404142434445464748494a4b4c4d4e4f50515253",
				"0c14000102030405060708090a0b0c0d0e0f10111213",
				"15c01f0c087472616e736665720c14808182838485868788898a8b8c8d8e8f9091929341627d5b52"
			),
			operand
		))
		.unwrap();
		let data = Some(ContractParameter::string("memo".into()));
		let raw = nft
			.build_divisible_transfer_script_exact(
				from.to_address(),
				to.to_address(),
				units.clone(),
				vec![0, 255],
				data.clone(),
			)
			.await
			.unwrap();
		assert_eq!(raw, expected);
		let tx = nft
			.transfer_divisible_exact(&account, &to, units, vec![0, 255], data)
			.await
			.unwrap();
		assert_eq!(tx.script().as_ref(), Some(&expected));
		assert_eq!(tx.signers().len(), 1);
		assert_eq!(tx.signers()[0].get_signer_hash(), &from);
	}
}

#[tokio::test]
async fn divisible_limits_apply_before_resolution_and_builder_creation() {
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut nft = NftContract::new(&H160::repeat_byte(5), Some(&client));
	let from = H160::repeat_byte(6);
	let to = H160::repeat_byte(7);
	let account = Account::from(from);
	for invalid in [BigInt::from(-1), BigInt::from(1) << 255usize] {
		assert!(matches!(
			nft.transfer_divisible_from_name_exact(
				&account,
				"neo.com",
				invalid.clone(),
				vec![2],
				None
			)
			.await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(matches!(
			nft.build_divisible_transfer_script_exact(
				from.to_address(),
				to.to_address(),
				invalid.clone(),
				vec![2],
				None
			)
			.await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(matches!(
			nft.transfer_divisible_from_hashes_exact(&from, &to, invalid, vec![2], None)
				.await,
			Err(ContractError::InvalidArgError(_))
		));
	}
	assert!(provider.take_requests().is_empty());
	nft.set_decimals(0);
	assert!(matches!(
		nft.transfer_divisible_exact(&account, &to, 1.into(), vec![2], None).await,
		Err(ContractError::InvalidStateError(_))
	));
	nft.set_decimals(2);
	assert!(
		nft.transfer_divisible_from_hashes(&from, &to, 101, vec![2], None)
			.await
			.is_err()
	);
	assert!(matches!(
		nft.transfer_divisible_to_name(&from, "neo.com", 101, vec![2], None).await,
		Err(ContractError::InvalidArgError(_))
	));
	assert!(provider.take_requests().is_empty());
	let old = nft
		.transfer_divisible_from_hashes(&from, &to, 100, vec![2], None)
		.await
		.unwrap()
		.script()
		.clone();
	let new = nft
		.transfer_divisible_from_hashes_exact(&from, &to, 100.into(), vec![2], None)
		.await
		.unwrap();
	assert_eq!(new.script(), &old);
	assert!(new.signers().is_empty());
	assert!(provider.take_requests().is_empty());
}

#[tokio::test]
async fn nft_transfer_scripts_encode_h160_addresses() {
	let provider = MockProvider::new();
	// throw_if_divisible_nft + throw_if_non_divisible_nft call decimals()
	provider.push_result(
		"invokefunction",
		json!({ "script": "", "state": "HALT", "gasconsumed": "100", "stack": [{ "type": "Integer", "value": "0" }] }),
	);
	let client = RpcClient::new(provider);
	let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));

	let recipient_hash = H160::repeat_byte(0x11);
	let recipient_addr = recipient_hash.to_address();
	let sender_hash = H160::repeat_byte(0x22);
	let sender_addr = sender_hash.to_address();

	let non_divisible = nft
		.build_non_divisible_transfer_script(
			recipient_addr.clone(),
			vec![1, 2],
			ContractParameter::any(),
		)
		.await
		.unwrap();
	assert!(non_divisible.windows(20).any(|w| w == recipient_hash.to_le_vec().as_slice()));

	let divisible = nft
		.build_divisible_transfer_script(sender_addr, recipient_addr, 5, vec![1, 2], None)
		.await
		.unwrap();
	assert!(divisible.windows(20).any(|w| w == sender_hash.to_le_vec().as_slice()));
	assert!(divisible.windows(20).any(|w| w == recipient_hash.to_le_vec().as_slice()));
}
