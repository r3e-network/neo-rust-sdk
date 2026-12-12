use super::{test_rpc::Request, tests::neo_with_listener, *};
use crate::{
	neo_builder::Transaction,
	neo_contract::gasless::{GaslessConfig, SponsorPolicy},
	neo_protocol::{Account, AccountTrait},
	neo_types::ScriptHashExtension,
	neo_wallets::WalletTrait,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use num_bigint::BigInt;
use serde_json::{Value, json};

fn test_wallet() -> Wallet {
	Wallet::from_accounts(vec![Account::create().unwrap()]).unwrap()
}

fn payload(req: &Value) -> Vec<u8> {
	STANDARD.decode(req["params"][0].as_str().unwrap()).unwrap()
}

fn invocation(requests: &[Value]) -> &Value {
	let mut calls = requests.iter().filter(|req| req["method"] == "invokescript");
	let only = calls.next().unwrap();
	assert!(calls.next().is_none());
	only
}

fn reply(accepted: bool) -> Value {
	json!({"state":"HALT","gasconsumed":"1","stack":[{"type":"Boolean","value":accepted}]})
}

// Drop the listener as soon as the operation ends. No requests leave loopback.
async fn pricing_server<T>(
	listener: tokio::net::TcpListener,
	reply: Value,
	operation: impl std::future::Future<Output = T>,
) -> (T, Vec<Value>) {
	let mut calls = Vec::new();
	tokio::pin!(operation);
	tokio::time::timeout(Duration::from_secs(15), async {
		loop {
			tokio::select! {
				result = &mut operation => return (result, calls),
				req = Request::read(&listener) => {
					let result = match req.body["method"].as_str().unwrap() {
						"getversion" => crate::neo_clients::node_version_json(),
						"getblockcount" => json!(100),
						"invokescript" => reply.clone(),
						"calculatenetworkfee" => json!({"networkfee":"1000"}),
						"sendrawtransaction" => {
							let tx = Transaction::<HttpProvider>::from_bytes(&payload(&req.body)).unwrap();
							json!({"hash":tx.tx_id().unwrap()})
						},
						unexpected => panic!("unexpected RPC {unexpected}"),
					};
					calls.push(req.body.clone());
					req.respond(result).await;
				}
			}
		}
	})
	.await
	.unwrap()
}

#[tokio::test]
async fn high_level_transfer_rejects_false_before_network_fee() {
	let (neo, listener) = neo_with_listener().await;
	let reply = reply(false);
	let (result, requests) = pricing_server(
		listener,
		reply,
		neo.transfer(&test_wallet(), &ScriptHash::repeat_byte(3).to_address(), 1, Token::GAS),
	)
	.await;
	let err = result.unwrap_err();
	let methods: Vec<_> = requests.iter().map(|r| r["method"].as_str().unwrap()).collect();
	assert_eq!(methods, ["getversion", "getblockcount", "invokescript"], "{err:?}");
	assert!(err.to_string().contains("returned false"), "{err:?}");
}

fn test_contract() -> (Vec<u8>, String) {
	use crate::neo_types::{NefFile, NefFileExt};
	let nef = NefFile::new("test".into(), vec![0x11, 0x40]).try_to_array().unwrap();
	let manifest = json!({
		"name":"Test", "groups":[], "features":{}, "supportedstandards":[],
		"abi":{"methods":[{"name":"test","parameters":[],"returntype":"Integer","offset":0,"safe":true}],"events":[]},
		"permissions":[], "trusts":[], "extra":null
	});
	(nef, manifest.to_string())
}

#[tokio::test]
async fn n3_bridge_checks_the_wallet_network_before_loading_fees() {
	let (neo, listener) = neo_with_listener().await;
	let client = unified::EcosystemClient::new_n3(neo, test_wallet().with_network(42));
	let recipient = format!("{:#x}", ScriptHash::repeat_byte(4));
	let (result, calls) =
		pricing_server(listener, reply(true), client.bridge_with_max_fee(&recipient, "2", "1"))
			.await;
	let error = result.unwrap_err();
	assert!(error.to_string().contains("wallet network"), "{error}");
	assert_eq!(calls.len(), 1);
	assert_eq!(calls[0]["method"], "getversion");
}

#[tokio::test]
async fn wallet_network_applies_to_all_sdk_writes_before_pricing() {
	let wallet = test_wallet().with_network(42);
	let (neo, listener) = neo_with_listener().await;
	let asset = ScriptHash::repeat_byte(4);
	let to = asset.to_address();
	let (nef, manifest) = test_contract();
	let (errors, requests) = pricing_server(listener, reply(true), async {
		[
			neo.transfer(&wallet, &to, 1, Token::GAS).await.unwrap_err(),
			neo.invoke_write(&wallet, &asset, "test", vec![]).await.unwrap_err(),
			neo.deploy_contract(&wallet, nef, manifest).await.unwrap_err(),
			Transfer::new(wallet.clone(), &to, 1, Token::GAS)
				.execute(neo.client())
				.await
				.unwrap_err(),
		]
	})
	.await;
	for err in errors {
		assert!(err.to_string().contains("wallet network"), "{err}");
	}
	let methods: Vec<_> = requests.iter().map(|r| r["method"].as_str().unwrap()).collect();
	assert_eq!(methods, ["getversion"]);
}

#[tokio::test]
async fn preflight_all_writes_before_network_lookup() {
	let asset = ScriptHash::repeat_byte(4);
	let to = asset.to_address();
	let mut locked = Account::create().unwrap();
	locked.is_locked = true;
	let watch = Account::from(ScriptHash::repeat_byte(7));
	let mut keys = [Account::create().unwrap().get_public_key().unwrap()];
	let multi = Account::multi_sig_from_public_keys(&mut keys, 1).unwrap();
	for (account, reason) in
		[(watch, "private key"), (locked, "locked"), (multi, "requires 1 signatures")]
	{
		let wallet = Wallet::from_accounts(vec![account.clone()]).unwrap();
		let (neo, listener) = neo_with_listener().await;
		let (nef, manifest) = test_contract();
		let (errors, requests) = pricing_server(listener, reply(true), async {
			[
				neo.transfer(&wallet, &to, 1, Token::GAS).await.unwrap_err(),
				neo.invoke_write(&wallet, &asset, "test", vec![]).await.unwrap_err(),
				neo.deploy_contract(&wallet, nef, manifest).await.unwrap_err(),
				Transfer::new(test_wallet(), &to, 1, Token::GAS)
					.with_sponsor(&account)
					.execute(neo.client())
					.await
					.unwrap_err(),
			]
		})
		.await;
		for error in errors {
			assert!(error.to_string().contains(reason), "{error}");
		}
		let methods: Vec<_> = requests.iter().map(|r| &r["method"]).collect();
		assert!(methods.is_empty(), "{reason}: {methods:?}");
	}
}

#[tokio::test]
async fn preflight_preserves_deploy_and_write_expiry_fees_and_payloads() {
	let wallet = test_wallet();
	let sender = wallet.default_account().unwrap().get_script_hash();
	let (mut neo, listener) = neo_with_listener().await;
	neo.fee_policy = FeePolicy::fixed(3, 7);
	let (nef, manifest) = test_contract();
	let ((), calls) =
		pricing_server(listener, json!({"state":"HALT","gasconsumed":"2","stack":[]}), async {
			let hash = neo.deploy_contract(&wallet, nef, manifest).await.unwrap();
			neo.invoke_write(&wallet, &hash, "test", vec![]).await.unwrap();
		})
		.await;
	let invoked: Vec<_> =
		calls.iter().filter(|c| c["method"] == "invokescript").map(payload).collect();
	let sent: Vec<_> = calls
		.iter()
		.filter(|c| c["method"] == "sendrawtransaction")
		.map(|r| Transaction::<HttpProvider>::from_bytes(&payload(r)).unwrap())
		.collect();
	assert_eq!(invoked.len(), 2);
	assert_eq!(sent.len(), 2);
	assert_ne!(invoked[0], invoked[1]);
	for (tx, script) in sent.iter().zip(invoked) {
		assert_eq!(tx.script, script);
		assert_eq!(*tx.signers[0].get_signer_hash(), sender);
		assert_eq!(tx.witnesses.len(), 1);
		assert_eq!((tx.sys_fee, tx.net_fee), (5, 1007));
		assert_eq!(
			tx.valid_until_block,
			99 + neo.client().max_valid_until_block_increment().min(2400)
		);
	}
}

#[tokio::test]
async fn preflight_rejects_unrepresentable_fee_policy_locally() {
	let (mut neo, listener) = neo_with_listener().await;
	neo.fee_policy = FeePolicy::fixed(i64::MAX as u64, 1);
	let wallet = test_wallet();
	let to = ScriptHash::repeat_byte(3).to_address();
	let (result, requests) =
		pricing_server(listener, reply(true), neo.transfer(&wallet, &to, 1, Token::GAS)).await;
	let error = result.unwrap_err();
	assert!(error.to_string().contains("Additional fees"), "{error}");
	assert!(requests.is_empty());
}

#[tokio::test]
async fn invalid_amounts_fail_before_rpc() {
	let (neo, listener) = neo_with_listener().await;
	let to = ScriptHash::repeat_byte(3).to_address();
	let wallet = test_wallet();
	let ((), requests) = pricing_server(listener, reply(true), async {
		for units in [BigInt::from(-1), BigInt::from(1) << 255usize] {
			for error in [
				Transfer::new_exact(wallet.clone(), &to, units.clone(), Token::GAS).unwrap_err(),
				neo.transfer_exact(&wallet, &to, units.clone(), Token::GAS).await.unwrap_err(),
				build_and_send_transfer_exact(
					neo.client(),
					wallet.default_account().unwrap(),
					&to,
					units,
					Token::GAS,
					None,
					1,
					FeePolicy::default(),
					None,
				)
				.await
				.unwrap_err(),
			] {
				assert!(
					matches!(error,NeoError::Validation {ref field,value:None,..} if field=="amount")
				);
			}
		}
		let error = unified::EcosystemClient::new_n3(neo, wallet)
			.transfer(&to, &"9".repeat(77))
			.await
			.unwrap_err();
		assert!(matches!(error,NeoError::Validation{ref field,..} if field=="amount"));
	})
	.await;
	assert!(requests.is_empty());
}

#[tokio::test]
async fn watch_only_preview_preserves_max_amount_memo_and_raw_rejection() {
	let (neo, listener) = neo_with_listener().await;
	let sender = ScriptHash::repeat_byte(1);
	let wallet = Wallet::from_accounts(vec![Account::from(sender)]).unwrap();
	let to = ScriptHash::repeat_byte(2);
	let token = ScriptHash::repeat_byte(3);
	let max = (BigInt::from(1) << 255usize) - 1u32;
	let payment = Transfer::new_exact(wallet, to.to_address(), max, Token::Custom(token))
		.unwrap()
		.with_memo("invoice-42");
	let (result, requests) =
		pricing_server(listener, reply(false), payment.simulate(neo.client())).await;
	assert!(result.unwrap().require_transfer_success().is_err());
	assert_eq!(requests.len(), 1);
	let req = invocation(&requests);
	let signers = &req["params"][1];
	assert_eq!(signers.as_array().unwrap().len(), 1);
	assert_eq!(signers[0]["scopes"], "CalledByEntry");
	assert_eq!(signers[0]["account"], format!("{sender:#x}"));
	let script = payload(req);
	let mut max_operand = vec![0xff; 33];
	max_operand[0] = 5; // PUSHINT256
	max_operand[32] = 0x7f;
	for expected in
		[max_operand.as_slice(), b"invoice-42", sender.as_bytes(), to.as_bytes(), token.as_bytes()]
	{
		assert!(script.windows(expected.len()).any(|w| w == expected));
	}
}

#[tokio::test]
async fn preview_checks_pinned_network_before_sending_script() {
	let (neo, listener) = neo_with_listener().await;
	let client = neo.client().clone().with_expected_network_magic(42);
	let payment =
		Transfer::new(test_wallet(), ScriptHash::repeat_byte(2).to_address(), 0, Token::GAS);
	let (result, requests) = pricing_server(listener, reply(true), payment.simulate(&client)).await;
	assert!(result.is_err());
	assert_eq!(requests.len(), 1);
	assert_eq!(requests[0]["method"], "getversion");
}

#[tokio::test]
async fn reject_malformed_and_faulted_transfer_responses_before_pricing() {
	let wallet = test_wallet();
	let to = ScriptHash::repeat_byte(2).to_address();
	let mut fault = reply(true);
	fault["state"] = json!("FAULT");
	let mut exception = reply(true);
	exception["exception"] = json!("sample failure");
	for response in [
		fault,
		exception,
		json!({"state":"HALT","gasconsumed":"1","stack":[]}),
		json!({"state":"HALT","gasconsumed":"1","stack":[{"type":"Integer","value":"1"}]}),
		json!({"state":"HALT","gasconsumed":"1","stack":[{"type":"Boolean","value":true},{"type":"Boolean","value":true}]}),
	] {
		let (neo, listener) = neo_with_listener().await;
		let payment = Transfer::new(wallet.clone(), &to, 1, Token::GAS);
		let (result, requests) =
			pricing_server(listener, response, payment.execute(neo.client())).await;
		assert!(result.is_err());
		assert_eq!(requests.last().unwrap()["method"], "invokescript");
	}
}

#[tokio::test]
async fn sponsor_checks_apply_to_preview_and_submission() {
	let wallet = test_wallet();
	let to = ScriptHash::repeat_byte(2).to_address();
	let sponsor = Account::create().unwrap();
	let payment = || Transfer::new(wallet.clone(), &to, 1, Token::NEO);
	let (neo, listener) = neo_with_listener().await;
	let ((), requests) = pricing_server(listener, reply(true), async {
		for config in [
			GaslessConfig::new(wallet.default_account().unwrap().clone()),
			GaslessConfig::new(sponsor.clone()).with_policy(
				SponsorPolicy::new().with_allowed_contracts(vec![Token::GAS.contract_hash()]),
			),
		] {
			let transfer = payment().with_gasless_config(config);
			assert!(transfer.simulate(neo.client()).await.is_err());
			assert!(transfer.execute_with(&neo).await.is_err());
		}
	})
	.await;
	assert!(requests.is_empty());

	let (neo, listener) = neo_with_listener().await;
	let transfer = payment().with_gasless_config(
		GaslessConfig::new(sponsor).with_policy(SponsorPolicy::new().with_max_fee(1001)),
	);
	let (result, requests) =
		pricing_server(listener, reply(true), transfer.execute_with(&neo)).await;
	let err = result.unwrap_err();
	assert!(err.to_string().contains("max_fee_per_tx"), "{err:?}");
	assert_eq!(requests.last().unwrap()["method"], "calculatenetworkfee");
}

#[tokio::test]
async fn sponsored_submission_matches_preview_and_signs_the_priced_script() {
	let wallet = test_wallet();
	let sender = wallet.default_account().unwrap().get_script_hash();
	let sponsor = Account::create().unwrap();
	let payment = Transfer::new_exact(
		wallet,
		ScriptHash::repeat_byte(2).to_address(),
		BigInt::from(1) << 64usize,
		Token::GAS,
	)
	.unwrap()
	.with_memo("sponsored")
	.with_gasless_config(
		GaslessConfig::new(sponsor.clone()).with_policy(SponsorPolicy::new().with_max_fee(1002)),
	);
	let (neo, listener) = neo_with_listener().await;
	let (result, preview) =
		pricing_server(listener, reply(true), payment.simulate(neo.client())).await;
	result.unwrap().require_transfer_success().unwrap();
	let (neo, listener) = neo_with_listener().await;
	let (result, submitted) =
		pricing_server(listener, reply(true), payment.execute_with(&neo)).await;
	let hash = result.unwrap();
	let req = invocation(&preview);
	assert_eq!(req["params"], invocation(&submitted)["params"]);
	let signers = &req["params"][1];
	assert_eq!(signers[0]["scopes"], "None");
	assert_eq!(signers[1]["scopes"], "CalledByEntry");
	let send = submitted.last().unwrap();
	assert_eq!(send["method"], "sendrawtransaction");
	let tx = Transaction::<HttpProvider>::from_bytes(&payload(send)).unwrap();
	// The default margin rounds up to one unit, even for a one-unit system fee.
	assert_eq!((tx.sys_fee, tx.net_fee), (2, 1000));
	assert_eq!(tx.tx_id().unwrap(), hash);
	assert_eq!(tx.script, payload(req));
	assert_eq!(tx.witnesses.len(), 2);
	assert_eq!(*tx.signers[0].get_signer_hash(), sponsor.get_script_hash());
	assert_eq!(*tx.signers[1].get_signer_hash(), sender);
}

#[tokio::test]
async fn execute_with_honors_fixed_fees_and_invalidates_cached_balances_on_submission() {
	let (mut neo, listener) = neo_with_listener().await;
	neo.fee_policy = FeePolicy::fixed(10, 20);
	let cache = RpcCache::new_rpc_cache();
	let key = "balance:test".to_owned();
	cache.insert(key.clone(), 42.into()).await;
	neo.cache = Some(cache.clone());
	let payment =
		Transfer::new(test_wallet(), ScriptHash::repeat_byte(2).to_address(), u64::MAX, Token::GAS);
	let (result, requests) =
		pricing_server(listener, reply(true), payment.execute_with(&neo)).await;
	let hash = result.unwrap();
	let tx = Transaction::<HttpProvider>::from_bytes(&payload(requests.last().unwrap())).unwrap();
	assert_eq!(tx.tx_id().unwrap(), hash);
	assert_eq!((tx.sys_fee, tx.net_fee), (11, 1020));
	assert_eq!(tx.witnesses.len(), 1);
	assert_eq!(tx.script, payload(invocation(&requests)));
	assert!(cache.get(&key).await.is_none());
}

#[tokio::test]
async fn decimal_n3_gas_and_integer_transfers_use_the_same_script_above_u64() {
	let wallet = test_wallet();
	let to = ScriptHash::repeat_byte(3).to_address();
	let (neo, listener) = neo_with_listener().await;
	let (exact, requests) = pricing_server(
		listener,
		reply(false),
		neo.transfer_exact(&wallet, &to, BigInt::from(1) << 64usize, Token::GAS),
	)
	.await;
	let (neo, listener) = neo_with_listener().await;
	let client = unified::EcosystemClient::new_n3(neo, wallet);
	let (decimal, gas_requests) =
		pricing_server(listener, reply(false), client.transfer(&to, "184467440737.09551616")).await;
	for result in [exact, decimal] {
		assert!(result.unwrap_err().to_string().contains("returned false"));
	}
	assert_eq!(invocation(&requests)["params"], invocation(&gas_requests)["params"]);
}
