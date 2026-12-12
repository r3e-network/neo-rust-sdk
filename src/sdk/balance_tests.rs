use super::test_rpc::Request;
use super::*;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const ACCOUNT: &str = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";

async fn setup() -> (Neo, TcpListener) {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let endpoint = format!("http://{}", listener.local_addr().unwrap());
	let provider = HttpProvider::loopback(url::Url::parse(&endpoint).unwrap());
	let neo = Neo {
		client: Arc::new(RpcClient::new(provider)),
		network: Network::Custom(endpoint.clone()),
		endpoint,
		config: SdkConfig { retries: 0, ..Default::default() },
		cache: Some(RpcCache::new_rpc_cache()),
		fee_policy: FeePolicy::default(),
	};
	(neo, listener)
}

fn stack(kind: &str, value: Value) -> Value {
	json!({"script":"","state":"HALT","gasconsumed":"0","stack":[{"type":kind,"value":value}]})
}

async fn balances(listener: &TcpListener, assets: &[ScriptHash]) {
	for _ in 0..3 {
		let request = Request::read(listener).await;
		let response = match request.body["method"].as_str().unwrap() {
			"getnep17balances" => {
				assert_eq!(request.body["params"][0], ACCOUNT);
				let rows = assets
					.iter()
					.map(
						|hash| json!({"assethash":hash,"amount":"1234567890123456789012","lastupdatedblock":1}),
					)
					.collect::<Vec<_>>();
				json!({"address":ACCOUNT,"balance":rows})
			},
			"invokefunction" => {
				assert_eq!(request.body["params"][1], "balanceOf");
				stack("Integer", json!("1"))
			},
			method => panic!("unexpected method {method}"),
		};
		request.respond(response).await;
	}
}

#[tokio::test]
async fn partial_token_balances_are_not_cached() {
	let (neo, listener) = setup().await;
	let asset = ScriptHash::repeat_byte(9);
	let serve = async {
		balances(&listener, &[asset]).await;
		for _ in 0..2 {
			let request = Request::read(&listener).await;
			let reply = match request.body["params"][1].as_str().unwrap() {
				"decimals" => stack("Integer", json!("256")),
				"symbol" => stack("ByteString", json!("QUJD")),
				method => panic!("unexpected method {method}"),
			};
			request.respond(reply).await;
		}
	};
	let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
		tokio::join!(neo.get_balance(ACCOUNT), serve)
	})
	.await
	.unwrap();
	let balance = result.unwrap();
	assert!(balance.tokens.is_empty());
	let cache = neo.cache.as_ref().unwrap();
	assert_eq!(cache.get(&format!("balance:{ACCOUNT}")).await, None);
}

#[test]
fn native_balances_reject_values_coercible_to_an_integer() {
	for item in [StackItem::Boolean(true), StackItem::Pointer(1), StackItem::ByteString(vec![1])] {
		assert!(parse_balance_stack_item_u64(&item, "NEO").is_err(), "{item:?}");
	}
	assert_eq!(parse_balance_stack_item_u64(&StackItem::Integer(42), "NEO").unwrap(), 42);
}

#[tokio::test]
async fn balance_report_preserves_order_and_recovers_missing_metadata() {
	use crate::neo_types::ScriptHashExtension;
	let (neo, listener) = setup().await;
	let assets = [5, 1, 4, 2, 3].map(ScriptHash::repeat_byte);
	let serve = async {
		balances(&listener, &assets).await;
		// Hold every response until four tokens' metadata calls have arrived.
		// A serial implementation would stall here. Respond in reverse order.
		let mut requests = Vec::new();
		for _ in 0..8 {
			let request = Request::read(&listener).await;
			assert_ne!(request.body["params"][0], assets[4].to_hex());
			requests.push(request);
		}
		for request in requests.into_iter().rev() {
			let params = &request.body["params"];
			let response = match params[1].as_str().unwrap() {
				"decimals" if params[0] == assets[1].to_hex() => stack("Boolean", json!(true)),
				"symbol" if params[0] == assets[2].to_hex() => stack("ByteString", json!("QQpC")),
				"decimals" => stack("Integer", json!("8")),
				"symbol" => stack("ByteString", json!("QUJD")),
				method => panic!("unexpected method {method}"),
			};
			request.respond(response).await;
		}
		for _ in 0..2 {
			let request = Request::read(&listener).await;
			assert_eq!(request.body["params"][0], assets[4].to_hex());
			let response = if request.body["params"][1] == "decimals" {
				stack("Integer", json!("8"))
			} else {
				stack("ByteString", json!("QUJD"))
			};
			request.respond(response).await;
		}
		// Next read should request only the metadata that failed.
		balances(&listener, &assets).await;
		for _ in 0..2 {
			let request = Request::read(&listener).await;
			let response = match request.body["params"][1].as_str().unwrap() {
				"decimals" => {
					assert_eq!(request.body["params"][0], assets[1].to_hex());
					stack("Integer", json!("3"))
				},
				"symbol" => {
					assert_eq!(request.body["params"][0], assets[2].to_hex());
					stack("ByteString", json!("REVG"))
				},
				method => panic!("unexpected method {method}"),
			};
			request.respond(response).await;
		}
	};
	let verify = async {
		let first = neo.get_balance_report(ACCOUNT).await.unwrap();
		assert!(matches!(first.issues.as_slice(),[
			TokenBalanceIssue::DecimalsUnavailable{contract:a,raw_amount,..},
			TokenBalanceIssue::SymbolUnavailable{contract:b,..}
		] if *a==assets[1] && *b==assets[2] && raw_amount=="1234567890123456789012"));
		let tokens = first.balance.tokens;
		assert_eq!(
			tokens.iter().map(|b| b.contract).collect::<Vec<_>>(),
			[assets[0], assets[2], assets[3], assets[4]]
		);
		assert_eq!(tokens[1].symbol, assets[2].to_hex());
		let second = neo.get_balance_report(ACCOUNT).await.unwrap();
		assert!(second.issues.is_empty());
		assert_eq!(second.balance.tokens.iter().map(|b| b.contract).collect::<Vec<_>>(), assets);
		assert_eq!(second.balance.tokens[1].amount.to_fixed_string(), "1234567890123456789.012");
		assert_eq!(second.balance.tokens[2].symbol, "DEF");
		// No server response remains. The complete result is cached.
		assert_eq!(neo.get_balance(ACCOUNT).await.unwrap().tokens.len(), 5);
	};
	tokio::time::timeout(Duration::from_secs(8), async { tokio::join!(serve, verify) })
		.await
		.unwrap();
}
