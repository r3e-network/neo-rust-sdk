use super::test_rpc::Request;
use super::*;

#[test]
fn decimal_amount_distinguishes_vm_limits_from_storage_precision() {
	use num_bigint::BigInt;
	let max = (BigInt::from(1) << 255usize) - 1u32;
	let value = DecimalAmount::try_from_raw(max.to_string(), 77).unwrap();
	assert_eq!(value.raw_vm_integer(), Some(max.clone()));
	assert_eq!(value.raw_u128(), None);
	for raw in [(max + 1u32).to_string(), "1".repeat(78), "9".repeat(10000)] {
		let value = DecimalAmount::try_from_raw(&raw, 8).unwrap();
		assert_eq!(value.raw_vm_integer(), None);
		assert_eq!(value.raw(), raw);
	}
	assert_eq!(DecimalAmount::parse("0", 255).unwrap().raw_vm_integer(), Some(BigInt::from(0)));
}

#[test]
fn decimal_amount_scale_and_padding_are_exact() {
	for decimals in 0..=u8::MAX {
		for raw in ["0", "1", "10", "101", "99999999999999999999999999999999999999"] {
			let amount = DecimalAmount::try_from_raw(raw, decimals).unwrap();
			let display = amount.to_fixed_string();
			assert_eq!(amount.to_string(), display);
			assert_eq!(DecimalAmount::parse(&display, decimals).unwrap(), amount);
			let padded = if decimals == 0 {
				format!("+000{display}.000")
			} else {
				format!("+000{display}000")
			};
			assert_eq!(DecimalAmount::parse(&padded, decimals).unwrap(), amount);
		}
	}
	for (text, expected) in [
		(".05", "500"),
		("001.02", "10200"),
		("0.00000", "0"),
		("+0.10100", "1010"),
		("42.", "420000"),
	] {
		assert_eq!(DecimalAmount::parse(text, 4).unwrap().raw(), expected);
	}
	for invalid in ["0.00001", "1.00001", "１.２", "1e3", "1.2.3", "-1", "+."] {
		assert!(DecimalAmount::parse(invalid, 4).is_err(), "{invalid}");
	}
}

#[test]
fn decimal_amount_rejects_invalid_raw_values() {
	assert_eq!(
		DecimalAmount::try_from_raw("not-a-number", 8),
		Err(DecimalAmountParseError::InvalidCharacter)
	);
	assert_eq!(
		DecimalAmount::try_from_raw("-1", 8),
		Err(DecimalAmountParseError::NegativeNotAllowed)
	);
}

#[test]
fn transaction_expiry_uses_height_and_rejects_impossible_windows() {
	assert_eq!(compute_valid_until_block(1, 2400, 1).unwrap(), 1);
	assert_eq!(compute_valid_until_block(42, 10, 100).unwrap(), 51);
	assert_eq!(compute_valid_until_block(u32::MAX, 1, 1).unwrap(), u32::MAX);
	for (count, desired, limit) in [(0, 10, 5), (1, 0, 5), (10, 5, 0), (u32::MAX, 2, 2)] {
		assert!(matches!(
			compute_valid_until_block(count, desired, limit),
			Err(NeoError::Transaction { .. })
		));
	}
}

#[test]
fn decimal_amount_deserialization_validates_raw_value() {
	let error = serde_json::from_str::<DecimalAmount>(r#"{"raw":"invalid","decimals":8}"#)
		.expect_err("invalid raw amounts must not enter the SDK through cached JSON");
	assert!(error.to_string().contains("invalid"));
}

#[test]
#[allow(deprecated)]
fn deprecated_decimal_amount_constructor_preserves_invalid_input_fallback() {
	let amount = DecimalAmount::from_raw("not-a-number", 8);

	assert_eq!(amount.raw(), "0");
	assert_eq!(amount.to_fixed_string(), "0.00000000");
}

async fn neo_with_results(results: Vec<serde_json::Value>) -> (Neo, tokio::task::JoinHandle<()>) {
	let (neo, listener) = neo_with_listener().await;
	let server = tokio::spawn(async move {
		for result in results {
			Request::read(&listener).await.respond(result).await;
		}
	});
	(neo, server)
}

pub(super) async fn neo_with_listener() -> (Neo, tokio::net::TcpListener) {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let endpoint = format!("http://{}", listener.local_addr().unwrap());
	let provider = HttpProvider::loopback(url::Url::parse(&endpoint).unwrap());
	let neo = Neo {
		client: Arc::new(RpcClient::new(provider)),
		network: Network::Custom(endpoint.clone()),
		endpoint,
		config: SdkConfig::default(),
		cache: None,
		fee_policy: FeePolicy::default(),
	};
	(neo, listener)
}

fn version_for_network(magic: u32) -> serde_json::Value {
	let mut version = crate::neo_clients::node_version_json();
	version["protocol"]["network"] = magic.into();
	version["protocol"]["msperblock"] = 3000.into();
	version["protocol"]["maxvaliduntilblockincrement"] = 123.into();
	version
}

#[tokio::test]
async fn node_version_cache_detaches_when_changing_the_url_of_a_clone() {
	let (first, server1) = neo_with_results(vec![version_for_network(1)]).await;
	let (second, server2) = neo_with_results(vec![version_for_network(2)]).await;
	let mut moved = first.client().clone();
	assert_eq!(first.client().get_node_version().await.unwrap().protocol.network, 1);
	*moved.url_mut() = second.client().url().clone();
	assert_eq!(moved.get_node_version().await.unwrap().protocol.network, 2);
	assert_eq!(first.client().get_node_version().await.unwrap().protocol.network, 1);
	server1.await.unwrap();
	server2.await.unwrap();
}

#[tokio::test]
async fn pinned_network_requires_a_matching_version_before_any_other_rpc() {
	use serde_json::json;
	assert_eq!(Network::MainNet.magic(), Some(860_833_102));
	assert_eq!(Network::TestNet.magic(), Some(894_710_606));
	assert!(Network::Custom("http://localhost".into()).magic().is_none());
	let conflict = Neo::builder().network(Network::MainNet).expected_network_magic(1).build().await;
	assert!(matches!(conflict, Err(NeoError::Configuration { .. })));

	let (base, listener) = neo_with_listener().await;
	let server = tokio::spawn(async move {
		for (method, response) in [
			("getversion", version_for_network(7)),
			("getversion", version_for_network(8)),
			("getblockcount", json!(100)),
			("getblockcount", json!(101)),
			("getapplicationlog", json!({"txid":TxHash::zero(),"executions":[]})),
			(
				"getapplicationlog",
				json!({"txid":TxHash::zero(),"executions":[{"trigger":"Application","vmstate":"HALT","gasconsumed":"0"}]}),
			),
		] {
			let request = Request::read(&listener).await;
			assert_eq!(request.body["method"], method);
			request.respond(response).await;
		}
	});
	let builder = || {
		Neo::builder()
			.endpoint(base.endpoint())
			.expected_network_magic(8)
			.timeout(Duration::from_secs(3))
	};
	let mismatch = builder().build().await.unwrap_err();
	assert!(mismatch.to_string().contains("node reported 7"), "{mismatch}");
	let neo = builder().polling_interval(Duration::from_millis(10)).build().await.unwrap();
	assert_eq!(neo.client().network().await.unwrap(), 8);
	assert_eq!(neo.client().polling_interval(), 10);
	assert_eq!(neo.client().max_valid_until_block_increment(), 123);
	assert_eq!(transaction_window(neo.client(), 1, 5760, None).await.unwrap(), (223, 8));
	neo.wait_for_tx(TxHash::zero(), Duration::from_secs(3)).await.unwrap();
	server.await.unwrap();
}

#[tokio::test]
async fn first_transaction_expiry_uses_the_node_limit_without_an_extra_version_lookup() {
	let (neo, server) =
		neo_with_results(vec![version_for_network(42), 100.into(), 101.into()]).await;
	assert_eq!(transaction_window(neo.client(), 1, 5760, None).await.unwrap(), (222, 42));
	assert_eq!(transaction_window(neo.client(), 1, 10, None).await.unwrap(), (110, 42));
	assert_eq!(neo.client().network().await.unwrap(), 42);
	server.await.unwrap();
}

#[tokio::test]
async fn custom_network_diagnostics_only_use_the_endpoint_origin() {
	let url = "https://alice:example@localhost:9999/private-path?key=sample#fragment";
	let (mut neo, _) = neo_with_results(vec![]).await;
	neo.network = Network::Custom(url.into());
	neo.endpoint = url.into();
	assert_eq!(neo.network_label(), "https://localhost:9999");
	for debug in [
		format!("{neo:?}"),
		format!("{:?}", neo.network()),
		format!("{:?}", Neo::builder().endpoint(url)),
	] {
		assert!(debug.contains("localhost"));
		for excluded in ["alice", "example", "private-path", "sample", "fragment"] {
			assert!(!debug.contains(excluded));
		}
	}
	assert_eq!(neo.endpoint(), url);
	assert_eq!(neo.network().rpc_url(), url);
}

#[tokio::test]
async fn block_height_is_the_latest_index_and_count_includes_genesis() {
	let (neo, server) = neo_with_results(vec![42.into(), 42.into(), 1.into(), 0.into()]).await;
	assert_eq!(neo.get_block_count().await.unwrap(), 42);
	assert_eq!(neo.get_block_height().await.unwrap(), 41);
	assert_eq!(neo.get_block_height().await.unwrap(), 0);
	assert!(matches!(neo.get_block_height().await, Err(NeoError::Network { .. })));
	server.await.unwrap();
}

#[tokio::test]
async fn confirmation_distinguishes_a_single_nep17_result_from_vm_success() {
	use serde_json::json;
	let hash = TxHash::from_low_u64_be(42);
	let row =
		|stack| json!({"trigger":"Application","vmstate":"HALT","gasconsumed":"1","stack":stack});
	let accepted = row(json!([{"type":"Boolean","value":true}]));
	let declined = row(json!([{"type":"Boolean","value":false}]));
	let (neo,server) = neo_with_results(vec![
		json!({"txid":hash,"executions":[declined]}),
		json!({"txid":hash,"executions":[accepted]}),
		json!({"txid":hash,"executions":[declined]}),
		json!({"txid":hash,"executions":[row(json!([]))]}),
		json!({"txid":hash,"executions":[row(json!([{"type":"Integer","value":"1"}]))]}),
		json!({"txid":hash,"executions":[row(json!([{"type":"Boolean","value":true},{"type":"Boolean","value":true}]))]}),
		json!({"txid":hash,"executions":[accepted,accepted]}),
		json!({"txid":hash,"executions":[{"trigger":"Application","vmstate":"FAULT","gasconsumed":"1","exception":"abort"}]}),
	]).await;
	let timeout = Duration::from_secs(3);
	neo.wait_for_tx(hash, timeout).await.unwrap();
	neo.wait_for_nep17_transfer(hash, timeout).await.unwrap();
	for reason in ["returned false", "Boolean", "Boolean", "Boolean", "single application", "abort"]
	{
		let error = neo.wait_for_nep17_transfer(hash, timeout).await.unwrap_err();
		let NeoError::Transaction { message, tx_hash, .. } = error else { panic!("{error}") };
		assert!(message.contains(reason), "{message}");
		assert_eq!(tx_hash, Some(format!("{hash:#x}")));
	}
	server.await.unwrap();
}

#[tokio::test]
async fn confirmation_polls_unknown_and_empty_logs_and_returns_the_fault_without_refetching() {
	use serde_json::json;
	let (mut neo, listener) = neo_with_listener().await;
	let hash = TxHash::from_low_u64_be(42);
	let server = tokio::spawn(async move {
		let request = Request::read(&listener).await;
		assert_eq!(request.body["method"], "getapplicationlog");
		let body = json!({"jsonrpc":"2.0","id":request.body["id"],"error":{
			"code":-32602,"message":"Invalid params - Unknown transaction/blockhash -    at Neo.Plugins.ApplicationLogs.LogReader.GetApplicationLog"
		}});
		request.respond_raw("200 OK", &body.to_string()).await;
		Request::read(&listener)
			.await
			.respond(json!({"txid":hash,"executions":[]}))
			.await;
		Request::read(&listener)
			.await
			.respond(json!({"txid":hash,"executions":[
				{"trigger":"Application","vmstate":"HALT","gasconsumed":"1"},
				{"trigger":"Application","vmstate":"FAULT","gasconsumed":"2","exception":"abort"}
			]}))
			.await;
	});
	let cache = RpcCache::new_rpc_cache();
	neo.cache = Some(cache.clone());
	let key = "balance:address".to_string();
	cache.insert(key.clone(), 10.into()).await;
	let log = neo.wait_for_application_log(hash, Duration::from_secs(10)).await.unwrap();
	assert!(!log.is_successful());
	assert_eq!(log.first_failed_execution().unwrap().exception_message.as_deref(), Some("abort"));
	assert!(cache.get(&key).await.is_none());
	server.await.unwrap();
}

#[tokio::test]
async fn tracking_by_hash_handles_pending_and_retries_only_the_failed_block_lookup() {
	use serde_json::json;
	let (mut neo, listener) = neo_with_listener().await;
	let hash = TxHash::from_low_u64_be(42);
	let cache = RpcCache::new_rpc_cache();
	let key = "balance:test".to_string();
	cache.insert(key.clone(), 10.into()).await;
	neo.cache = Some(cache.clone());
	neo.client = Arc::new(neo.client().clone().interval(Duration::from_millis(5)));
	let server = async {
		let pending = Request::read(&listener).await;
		assert_eq!(pending.body["method"], "gettransactionheight");
		let body = json!({"jsonrpc":"2.0","id":pending.body["id"],"error":{"code":-103,"message":"Unknown transaction"}}).to_string();
		pending.respond_raw("200 OK", &body).await;
		let known = Request::read(&listener).await;
		assert_eq!(known.body["method"], "gettransactionheight");
		known.respond(json!(60)).await;
		let block = Request::read(&listener).await;
		assert_eq!(block.body["params"], json!([60, 1]));
		block.respond_raw("503 Service Unavailable", "busy").await;
		let retry = Request::read(&listener).await;
		assert_eq!(retry.body["method"], "getblock");
		assert_eq!(retry.body["params"], json!([60, 1]));
		retry.respond(json!({"index":60,"merkleroot":hash,"tx":[{"hash":hash}]})).await;
	};
	let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
		tokio::join!(neo.wait_for_inclusion(hash, Duration::from_secs(3)), server)
	})
	.await
	.unwrap();
	assert_eq!(result.unwrap(), 60);
	assert!(cache.get(&key).await.is_none());
}

#[tokio::test]
async fn tracking_deadline_covers_rate_limits_and_stalled_block_lookups() {
	use serde_json::json;
	let (neo, listener) = neo_with_listener().await;
	let hash = TxHash::from_low_u64_be(42);
	let limit = Duration::from_millis(250);
	for throttled in [true, false] {
		let server = async {
			let request = Request::read(&listener).await;
			assert_eq!(request.body["method"], "gettransactionheight");
			if throttled {
				let body = json!({"jsonrpc":"2.0","id":request.body["id"],"error":{"code":429,"message":"busy","data":{"rate":{"backoff_seconds":60}}}}).to_string();
				request.respond_raw("200 OK", &body).await;
				None
			} else {
				request.respond(json!(42)).await;
				Some(Request::read(&listener).await)
			}
		};
		let (result, _held) = tokio::time::timeout(Duration::from_secs(3), async {
			tokio::join!(neo.wait_for_inclusion(hash, limit), server)
		})
		.await
		.unwrap();
		assert!(
			matches!(result,Err(NeoError::Timeout{duration,operation,..}) if duration == limit && operation=="wait_for_inclusion")
		);
	}
}

#[tokio::test]
async fn confirmation_timeout_bounds_pending_and_stalled_requests() {
	let (neo, listener) = neo_with_listener().await;
	let hash = TxHash::from_low_u64_be(42);
	let timeout = Duration::from_millis(200);
	for reply in [true, false] {
		let poll = neo.wait_for_application_log(hash, timeout);
		let server = async {
			let request = Request::read(&listener).await;
			if reply {
				request.respond(serde_json::json!({"txid":hash,"executions":[]})).await;
				None
			} else {
				Some(request)
			}
		};
		let (result, _request) =
			tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(poll, server) })
				.await
				.unwrap();
		assert!(matches!(result,Err(NeoError::Timeout{duration,..}) if duration == timeout));
	}
}

#[tokio::test]
async fn confirmation_rejects_persistence_executions_even_when_the_hash_matches() {
	let hash = TxHash::from_low_u64_be(42);
	let (neo, server) = neo_with_results(vec![serde_json::json!({
		"txid":hash,"executions":[{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0"}]
	})])
	.await;
	let error = neo.wait_for_tx(hash, Duration::from_secs(3)).await.unwrap_err();
	assert!(error.to_string().contains(&format!("{hash:#x}")), "{error}");
	server.await.unwrap();
}

#[tokio::test]
async fn confirmation_checks_the_transaction_and_refreshes_pending_balances() {
	use serde_json::json;
	let hash = TxHash::from_low_u64_be(42);
	let log = |txid: TxHash, state: &str| {
		json!({
			"txid":txid,
			"executions":[{"trigger":"Application","vmstate":state,"gasconsumed":"1","stack":[],"notifications":[],"exception":null}],
		})
	};
	let (mut neo, server) = neo_with_results(vec![
		log(TxHash::zero(), "HALT"),
		log(hash, "HALT"),
		log(hash, "FAULT"),
		{
			let mut contradictory = log(hash, "HALT");
			contradictory["executions"][0]["exception"] = json!("unexpected exception");
			contradictory
		},
	])
	.await;
	let cache = RpcCache::new_rpc_cache();
	neo.cache = Some(cache.clone());
	let key = "balance:address".to_string();
	let timeout = Duration::from_secs(3);
	cache.insert(key.clone(), 10.into()).await;
	let err = neo.wait_for_tx(hash, timeout).await.unwrap_err();
	assert!(err.to_string().contains("does not match"), "{err}");
	assert_eq!(cache.get(&key).await, Some(10.into()));
	neo.wait_for_confirmation(&format!("{hash:#x}"), timeout).await.unwrap();
	assert!(cache.get(&key).await.is_none());
	cache.insert(key.clone(), 10.into()).await;
	assert!(matches!(neo.wait_for_tx(hash, timeout).await, Err(NeoError::Transaction { .. })));
	let failure = neo.wait_for_tx(hash, timeout).await.unwrap_err();
	assert!(failure.to_string().contains("unexpected exception"), "{failure}");
	assert!(cache.get(&key).await.is_none());
	server.await.unwrap();
}

fn test_transaction(
	client: &RpcClient<HttpProvider>,
) -> crate::neo_builder::Transaction<'_, HttpProvider> {
	crate::neo_builder::Transaction::<HttpProvider> {
		network: Some(client),
		script: vec![0x40],
		valid_until_block: 200,
		signers: vec![
			crate::builder::AccountSigner::none_hash160(primitive_types::H160::from_low_u64_be(7))
				.unwrap()
				.into(),
		],
		witnesses: vec![crate::builder::Witness::default()],
		..Default::default()
	}
}

#[tokio::test]
async fn tracking_cancelled_broadcast_checks_each_new_block_once() {
	use serde_json::json;
	let (neo, listener) = neo_with_listener().await;
	let client = neo.client().clone().interval(Duration::from_millis(5));
	let mut tx = test_transaction(&client);
	let hash = tx.tx_id().unwrap();

	// Cancel the future exactly when the server has received the request.
	tokio::time::timeout(Duration::from_secs(5), async {
		tokio::select! {
			result = tx.send_tx() => panic!("Unexpected broadcast response {result:?}"),
			request = async {
				let count = Request::read(&listener).await;
				assert_eq!(count.body["method"],"getblockcount");
				count.respond(json!(40)).await;
				Request::read(&listener).await
			} => assert_eq!(request.body["method"],"sendrawtransaction"),
		}
	})
	.await
	.unwrap();
	assert_eq!(tx.submitted_hash(), Some(hash));
	let server = async {
		for index in [40, 41] {
			let count = Request::read(&listener).await;
			assert_eq!(count.body["method"], "getblockcount");
			count.respond(json!(index + 1)).await;
			let block = Request::read(&listener).await;
			assert_eq!(block.body["method"], "getblock");
			assert_eq!(block.body["params"], json!([index, 1]));
			let entries = if index == 40 { json!([]) } else { json!([{"hash":hash}]) };
			block
				.respond(
					json!({"index":index,"merkleroot":if index==40 {TxHash::zero()} else {hash},"tx":entries}),
				)
				.await;
		}
	};
	let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
		tokio::join!(tx.track_tx_with_timeout(2, Duration::from_secs(3)), server)
	})
	.await
	.unwrap();
	assert_eq!(result.unwrap(), 41);
}

async fn transaction_with_broadcast_responses(
	broadcast_responses: Vec<(&'static str, String)>,
	attempts: u32,
) -> (Result<crate::neo_protocol::RawTransaction, NeoError>, primitive_types::H256) {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let address = listener.local_addr().unwrap();
	let server = tokio::spawn(async move {
		for (status, body) in broadcast_responses {
			let count = super::test_rpc::Request::read(&listener).await;
			assert_eq!(count.body["method"], "getblockcount");
			count.respond(serde_json::json!(100)).await;
			let submit = super::test_rpc::Request::read(&listener).await;
			assert_eq!(submit.body["method"], "sendrawtransaction");
			submit.respond_raw(status, &body).await;
		}
	});

	let endpoint = url::Url::parse(&format!("http://{address}")).unwrap();
	let provider = HttpProvider::loopback(endpoint);
	let client = RpcClient::new(provider);
	let mut transaction = test_transaction(&client);
	let expected_hash = transaction.tx_id().unwrap();

	let result = send_tx_with_retry(
		&mut transaction,
		attempts,
		Duration::ZERO,
		"broadcast test transaction",
	)
	.await;

	tokio::time::timeout(Duration::from_secs(5), server)
		.await
		.unwrap_or_else(|_| panic!("expected broadcast requests did not arrive: {result:?}"))
		.unwrap();
	(result, expected_hash)
}

#[tokio::test]
async fn send_retry_crossing_expiry_preserves_the_uncertain_submission() {
	use super::test_rpc::Request;
	let (neo, listener) = neo_with_listener().await;
	let mut tx = test_transaction(neo.client());
	let hash = tx.tx_id().unwrap();
	let server = async {
		let height = Request::read(&listener).await;
		assert_eq!(height.body["method"], "getblockcount");
		height.respond(200.into()).await;
		let submit = Request::read(&listener).await;
		assert_eq!(submit.body["method"], "sendrawtransaction");
		submit.respond_raw("503 Service Unavailable", "lost response").await;
		let next = Request::read(&listener).await;
		assert_eq!(next.body["method"], "getblockcount");
		next.respond(201.into()).await;
	};
	let (response, ()) = tokio::time::timeout(Duration::from_secs(5), async {
		tokio::join!(send_tx_with_retry(&mut tx, 3, Duration::ZERO, "submit"), server)
	})
	.await
	.unwrap();
	let error = response.unwrap_err();
	assert!(
		matches!(&error, NeoError::Transaction{tx_hash:Some(id),..} if id == &format!("{hash:#x}"))
	);
	assert!(error.to_string().contains("submission outcome unknown"), "{error}");
	assert!(error.to_string().contains("height 200"), "{error}");
	assert_eq!(tx.submitted_hash(), Some(hash));
	assert!(!error.is_retryable());
}

#[tokio::test]
async fn send_retry_does_not_report_an_unrelated_transaction_as_success() {
	let response = serde_json::json!({"jsonrpc":"2.0","id":2,"result":{"hash": TxHash::zero()}});
	let (result, expected_hash) =
		transaction_with_broadcast_responses(vec![("200 OK", response.to_string())], 2).await;
	let error = result.unwrap_err();
	assert!(!error.is_retryable());
	assert!(
		matches!(error, NeoError::Transaction { tx_hash: Some(hash), .. } if hash == format!("{expected_hash:#x}"))
	);
}

#[tokio::test]
async fn send_retry_preserves_the_local_id_when_the_response_is_lost() {
	let (result, expected) = transaction_with_broadcast_responses(
		vec![("503 Service Unavailable", "response lost after submission".into())],
		1,
	)
	.await;
	let (mut neo, _) = neo_with_listener().await;
	let cache = RpcCache::new_rpc_cache();
	let key = "balance:test".to_string();
	cache.insert(key.clone(), 10.into()).await;
	neo.cache = Some(cache.clone());
	let error = neo.finish_submission(result).await.unwrap_err();
	assert!(cache.get(&key).await.is_none());
	assert!(
		matches!(&error, NeoError::Transaction{tx_hash:Some(hash),..} if hash == &format!("{expected:#x}")),
		"{error}"
	);
	assert!(!error.is_retryable());
}

#[tokio::test]
async fn send_retry_accepts_transactions_already_known_by_the_node() {
	for code in [-501, -503] {
		let responses = vec![
			("503 Service Unavailable", "response lost after submission".to_string()),
			(
				"200 OK",
				format!(
					r#"{{"jsonrpc":"2.0","id":4,"error":{{"code":{code},"message":"already known","data":null}}}}"#
				),
			),
		];
		let (result, expected_hash) = transaction_with_broadcast_responses(responses, 2).await;
		assert_eq!(result.unwrap().hash, expected_hash);
	}
}

#[tokio::test]
async fn send_retry_classifies_node_rejection_as_transaction_error() {
	let response = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-504,"message":"Insufficient network fee","data":null}}"#;
	let (result, expected_hash) =
		transaction_with_broadcast_responses(vec![("200 OK", response.to_string())], 1).await;

	match result.unwrap_err() {
		NeoError::Transaction { tx_hash, recovery, .. } => {
			assert_eq!(tx_hash.as_deref(), Some(format!("{expected_hash:#x}").as_str()));
			assert!(!recovery.retryable);
		},
		other => panic!("expected transaction rejection, got {other:?}"),
	}
}
use crate::neo_types::StackItem;

#[test]
fn test_builder_configuration() {
	let builder = Neo::builder()
		.network(Network::TestNet)
		.timeout(Duration::from_secs(60))
		.retries(5)
		.cache(true)
		.metrics(false);

	assert_eq!(builder.config.timeout, Duration::from_secs(60));
	assert_eq!(builder.config.retries, 5);
	assert!(builder.config.cache_enabled);
	assert!(!builder.config.metrics_enabled);
}

#[test]
fn network_rpc_urls_preserve_custom_paths_and_distinguish_public_networks() {
	assert_eq!(Network::MainNet.rpc_url(), "https://mainnet1.neo.coz.io:443");
	assert_eq!(Network::TestNet.rpc_url(), "https://testnet1.neo.coz.io:443");
	let endpoint = "http://localhost:10332/CaseSensitive?node=A";
	assert_eq!(Network::Custom(endpoint.into()).rpc_url(), endpoint);
}

#[test]
fn endpoint_shortcut_picks_custom_network() {
	let builder = Neo::builder().endpoint("https://example.com:443");
	match &builder.network {
		Network::Custom(url) => assert_eq!(url, "https://example.com:443"),
		other => panic!("expected Network::Custom, got {other:?}"),
	}
}

#[test]
fn config_setter_replaces_entire_config() {
	let cfg = SdkConfig::builder()
		.timeout(Duration::from_secs(7))
		.retries(2)
		.cache_enabled(false)
		.metrics_enabled(true)
		.build();
	let builder = Neo::builder().config(cfg.clone()).network(Network::TestNet);
	assert_eq!(builder.config.timeout, Duration::from_secs(7));
	assert_eq!(builder.config.retries, 2);
	assert!(!builder.config.cache_enabled);
	assert!(builder.config.metrics_enabled);
}

#[test]
fn token_contract_hash_returns_native_hashes() {
	let neo = Token::NEO.contract_hash();
	let gas = Token::GAS.contract_hash();
	assert_eq!(<[u8; 20]>::from(neo), Token::NEO_HASH);
	assert_eq!(<[u8; 20]>::from(gas), Token::GAS_HASH);
	let custom = ScriptHash::zero();
	assert_eq!(Token::Custom(custom).contract_hash(), custom);
}

#[tokio::test]
async fn invalid_connection_settings_fail_before_http() {
	let err = Neo::connect("ws://localhost:1234/not-for-http").await.unwrap_err();
	assert!(err.to_string().contains("HTTP or HTTPS"));
	for timeout in [Duration::ZERO, Duration::MAX] {
		let err = Neo::builder().timeout(timeout).build().await.unwrap_err();
		assert!(matches!(err,NeoError::Configuration {field:Some(f),..} if f=="timeout"));
	}
}

#[tokio::test]
async fn connect_with_malformed_url_returns_network_error() {
	// "not-a-url" cannot be parsed as a URL, so `build()` reports a Network
	// error (the SDK treats endpoint-parse failures as a network-layer issue).
	let err = Neo::connect("not-a-url").await.unwrap_err();
	assert_eq!(err.kind(), crate::neo_error::unified::NeoErrorKind::Network);
	assert!(err.message().to_lowercase().contains("invalid"));
}

#[test]
fn from_env_selects_network_without_connecting() {
	for value in [Err(std::env::VarError::NotPresent), Ok(String::new())] {
		assert!(matches!(Neo::builder_from_env_url(value).unwrap().network, Network::TestNet));
	}
	let url = "http://localhost:1234/MixedCase";
	let builder = Neo::builder_from_env_url(Ok(url.into())).unwrap();
	assert_eq!(builder.network.rpc_url(), url);
}

#[test]
fn from_env_invalid_unicode_does_not_change_network() {
	let err = Neo::builder_from_env_url(Err(std::env::VarError::NotUnicode("private".into())))
		.unwrap_err();
	assert!(!err.message().contains("private"));
	assert!(
		matches!(err, NeoError::Configuration { field: Some(key), .. } if key == "NEO_RPC_URL")
	);
}

#[tokio::test]
async fn from_env_with_malformed_url_yields_network_error() {
	let builder = Neo::builder_from_env_url(Ok("::::not a url::::".into())).unwrap();
	let err = builder.build().await.expect_err("malformed NEO_RPC_URL must error");
	assert_eq!(err.kind(), crate::neo_error::unified::NeoErrorKind::Network);
}

#[test]
fn balance_reads_require_halted_invocations_even_with_a_populated_stack() {
	for state in ["FAULT", "NONE", "HALT"] {
		let result: InvocationResult = serde_json::from_value(serde_json::json!({
			"state": state, "stack": [{"type":"Integer","value":"42"}],
		}))
		.unwrap();
		assert_eq!(balance_item(&result, "NEO").is_ok(), state == "HALT");
	}
}

#[test]
fn ambiguous_balance_stacks_are_not_cached_as_a_valid_amount() {
	let result =
		InvocationResult::default().with_stack(vec![StackItem::Integer(42), StackItem::Integer(0)]);
	assert!(balance_item(&result, "GAS").is_err());
}

#[test]
fn test_parse_balance_stack_item_u64_rejects_negative_value() {
	let item = StackItem::Integer(-1);
	let err = parse_balance_stack_item_u64(&item, "NEO").unwrap_err();

	match err {
		NeoError::Other { message, .. } => {
			assert!(message.contains("balance cannot be negative"));
		},
		other => panic!("expected balance parsing error, got {other:?}"),
	}
}
