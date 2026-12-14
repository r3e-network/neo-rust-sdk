use super::*;

async fn test_node(
	replies: Vec<(&'static str, Value, Value)>,
) -> (ProductionRpcClient, tokio::task::JoinHandle<()>) {
	use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let endpoint = format!("http://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move {
		for (method, params, result) in replies {
			let (stream, _) = listener.accept().await.unwrap();
			let mut reader = BufReader::new(stream);
			let mut length = None;
			loop {
				let mut line = String::new();
				assert!(reader.read_line(&mut line).await.unwrap() > 0);
				if line == "\r\n" {
					break;
				}
				if let Some((key, value)) = line.split_once(':')
					&& key.eq_ignore_ascii_case("content-length")
				{
					length = Some(value.trim().parse::<usize>().unwrap());
				}
			}
			let mut body = vec![0; length.unwrap()];
			reader.read_exact(&mut body).await.unwrap();
			let request: Value = serde_json::from_slice(&body).unwrap();
			assert_eq!(request["method"], method);
			assert_eq!(request["params"], params);
			let response =
				serde_json::json!({"jsonrpc":"2.0", "id":request["id"], "result":result})
					.to_string();
			let reply = format!(
				"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
				response.len()
			);
			reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
		}
	});
	let mut config = ProductionClientConfig::default();
	config.pool_config.max_retries = 0;
	config.pool_config.request_timeout = Duration::from_secs(3);
	(ProductionRpcClient::new(endpoint, config), server)
}

#[tokio::test]
async fn production_pool_never_replays_a_truncated_stateful_request() {
	for method in ["traverseiterator", "sendrawtransaction", "sendtoaddress", "SubmitBlock"] {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let endpoint = format!("http://{}", listener.local_addr().unwrap());
		let server = tokio::spawn(async move {
			let (mut stream, _) = listener.accept().await.unwrap();
			let mut buf = [0; 2048];
			assert!(stream.read(&mut buf).await.unwrap() > 0);
			let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 128\r\nConnection: close\r\n\r\n{}";
			stream.write_all(reply).await.unwrap();
		});
		let mut config = ProductionClientConfig::default();
		config.pool_config.max_retries = 1;
		config.pool_config.retry_delay = Duration::ZERO;
		let client = ProductionRpcClient::new(endpoint, config);
		let params = vec!["session".into(), "iterator".into(), 5.into()];
		let key = client.create_cache_key("getnep17balances", &[Value::from("address")]);
		client.cache.insert(key.clone(), Value::from(10)).await;
		assert!(client.call(method, params).await.is_err());
		assert_eq!(client.cache.get(&key).await.is_some(), method == "traverseiterator");
		server.await.unwrap();
		let stats = client.pool.get_stats().await;
		assert_eq!(stats.failed_requests, 1, "{method}");
		assert_eq!(stats.retried_requests, 0, "{method}");
	}
}

#[tokio::test]
async fn production_broadcast_sends_base64_and_rejects_invalid_hex_locally() {
	let (client, server) = test_node(vec![
		(
			"sendrawtransaction",
			serde_json::json!(["AP8B"]),
			serde_json::json!({"hash":"mock"})
		);
		2
	])
	.await;
	assert!(matches!(
		client.send_raw_transaction("not-hex".into()).await,
		Err(Neo3Error::Serialization(_))
	));
	assert_eq!(client.get_stats().await.total_requests, 0);
	let key = client.create_cache_key("getnep17balances", &[Value::from("address")]);
	client.cache.insert(key.clone(), Value::from(10)).await;
	let result = client.send_raw_transaction("0x00ff01".into()).await.unwrap();
	assert!(client.cache.get(&key).await.is_none());
	assert_eq!(result["hash"], "mock");
	assert_eq!(client.send_raw_transaction_bytes(&[0, 255, 1]).await.unwrap(), result);
	tokio::time::timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
	assert_eq!(client.get_stats().await.cache_hits, 0);
}

#[tokio::test]
async fn token_reply_must_be_valid_before_caching() {
	use crate::neo_types::ScriptHashExtension;
	use serde_json::json;
	let address = primitive_types::H160::repeat_byte(1).to_address();
	let other = primitive_types::H160::repeat_byte(2).to_address();
	let valid = json!({"address":address,"balance":[]});
	let (client, server) = test_node(vec![
		("getnep17balances", json!([address]), json!({"address":other,"balance":[]})),
		("getnep17balances", json!([address]), json!({"address":address,"balance":[{}]})),
		("getnep17balances", json!([address]), valid.clone()),
	])
	.await;
	for _ in 0..2 {
		assert!(client.get_nep17_balances(address.clone()).await.is_err());
	}
	for _ in 0..2 {
		assert_eq!(client.get_nep17_balances(address.clone()).await.unwrap(), valid);
	}
	server.await.unwrap();
	let stats = client.get_stats().await;
	assert_eq!(stats.failed_requests, 2);
	assert_eq!(stats.cache_hits, 1);
}

#[tokio::test]
async fn raw_block_cache_rejects_mismatches_before_recording_success() {
	use serde_json::json;
	let samples: Value =
		serde_json::from_str(include_str!("../../tests/fixtures/n3_raw_blocks.json")).unwrap();
	let genesis = samples[0]["block"].clone();
	let (client, server) = test_node(vec![
		("getblock", json!([0, 0]), samples[1]["block"].clone()),
		("getblock", json!([0, 0]), genesis.clone()),
	])
	.await;
	let read = || client.call("getblock", vec![json!(0), json!(0)]);
	assert!(read().await.is_err());
	assert_eq!(read().await.unwrap(), genesis);
	tokio::time::timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
	assert_eq!(read().await.unwrap(), genesis);
	let stats = client.get_stats().await;
	assert_eq!((stats.failed_requests, stats.successful_requests, stats.cache_hits), (1, 2, 1));
}

#[tokio::test]
async fn production_contract_identity_is_checked_before_caching() {
	use serde_json::json;
	let hash = "ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5".to_owned();
	let mut good = json!({"id":-5,"hash":format!("0X{hash}"),"nef":{}, "manifest":{"name":"NeoToken","abi":{"methods":[],"events":[]}}});
	good["extension"] = json!("preserved");
	let mut bad = good.clone();
	bad["hash"] = json!("34".repeat(20));
	let (client, server) = test_node(vec![
		("getcontractstate", json!([hash]), bad),
		("getcontractstate", json!([hash]), good.clone()),
	])
	.await;
	assert!(client.get_contract_state(hash.clone()).await.is_err());
	assert_eq!(client.get_contract_state(hash.clone()).await.unwrap(), good);
	server.await.unwrap();
	assert_eq!(client.get_contract_state(hash).await.unwrap(), good);
	let stats = client.get_stats().await;
	assert_eq!((stats.failed_requests, stats.cache_hits, stats.successful_requests), (1, 1, 2));
}

#[tokio::test]
async fn health_and_cached_version_reject_incomplete_protocols() {
	use serde_json::json;
	let mut good = crate::neo_clients::node_version_json();
	good["wsport"] = json!("10334");
	let mut bad = good.clone();
	bad["protocol"]["msperblock"] = json!(0);
	let (client, server) = test_node(vec![
		("getversion", json!([]), json!({"useragent":"fake","protocol":{}})),
		("getversion", json!([]), bad),
		("getversion", json!([]), good.clone()),
	])
	.await;
	assert!(!client.health_check().await.unwrap());
	assert!(client.call("getversion", vec![]).await.is_err());
	assert_eq!(client.call("getversion", vec![]).await.unwrap(), good);
	server.await.unwrap();
	assert_eq!(client.call("getversion", vec![]).await.unwrap(), good);
	assert_eq!(client.get_stats().await.cache_hits, 1);
}

#[tokio::test]
async fn peer_cache_rejects_invalid_ports_and_keeps_node_extensions() {
	use serde_json::json;
	let good = json!({"unconnected":[],"bad":[],"connected":[{"address":"::1","port":10333,"lastknownheight":12}]});
	let mut bad = good.clone();
	bad["connected"][0]["port"] = json!(65536);
	let (client, server) =
		test_node(vec![("getpeers", json!([]), bad), ("getpeers", json!([]), good.clone())]).await;
	assert!(client.call("getpeers", vec![]).await.is_err());
	assert_eq!(client.call("getpeers", vec![]).await.unwrap(), good);
	server.await.unwrap();
	assert_eq!(client.call("getpeers", vec![]).await.unwrap(), good);
	assert_eq!(client.get_stats().await.cache_hits, 1);
}

#[tokio::test]
async fn mismatched_replies_never_enter_the_production_cache() {
	use serde_json::json;
	let hash = "12".repeat(32);
	let other = "34".repeat(32);
	let good_block = json!({"hash": hash, "index": 42, "merkleroot":"00".repeat(32), "tx":[]});
	let good_tx = json!({"hash":format!("0x{hash}"),"blockhash":other,"confirmations":1});
	let (client, server) = test_node(vec![
		(
			"getblock",
			json!([42, true]),
			json!({"hash":hash,"index":41,"merkleroot":"00".repeat(32),"tx":[]}),
		),
		(
			"getblock",
			json!([42, true]),
			json!({"hash":hash,"index":42,"merkleroot":hash,"tx":[{"hash":other}]}),
		),
		("getblock", json!([42, true]), good_block.clone()),
		(
			"getrawtransaction",
			json!([hash, true]),
			json!({"hash":other,"blockhash":other,"confirmations":1}),
		),
		("getrawtransaction", json!([hash, true]), good_tx.clone()),
	])
	.await;
	assert!(client.get_block(json!(42)).await.is_err());
	assert!(client.get_block(json!(42)).await.is_err());
	assert_eq!(client.get_block(json!(42)).await.unwrap(), good_block);
	assert!(client.get_transaction(hash.clone()).await.is_err());
	assert_eq!(client.get_transaction(hash.clone()).await.unwrap(), good_tx);
	tokio::time::timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
	assert_eq!(client.get_block(json!(42)).await.unwrap(), good_block);
	assert_eq!(client.get_transaction(hash).await.unwrap(), good_tx);
	let stats = client.get_stats().await;
	assert_eq!((stats.failed_requests, stats.cache_hits, stats.successful_requests), (3, 2, 4));
}

#[tokio::test]
async fn test_production_client_creation() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);

	let stats = client.get_stats().await;
	assert_eq!(stats.total_requests, 0);
}

#[tokio::test]
async fn test_cache_key_generation() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);

	let key1 = client.create_cache_key("getblock", &[Value::String("hash1".to_string())]);
	let key2 = client.create_cache_key("getblock", &[Value::String("hash2".to_string())]);

	assert_ne!(key1, key2);
	assert!(key1.contains("getblock"));
}

#[tokio::test]
async fn test_cacheable_methods() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);

	assert!(client.is_cacheable_method("getblock"));
	assert!(client.is_cacheable_method("getrawtransaction"));
	assert!(!client.is_cacheable_method("sendrawtransaction"));
}

#[tokio::test]
async fn test_cache_hit_counts_as_successful_request() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);

	let key = client.create_cache_key("getblockcount", &[]);
	client
		.cache
		.insert_with_ttl(key, Value::from(42u64), Duration::from_secs(10))
		.await;

	let value = client.call("getblockcount", vec![]).await.unwrap();
	assert_eq!(value, Value::from(42u64));

	let stats = client.get_stats().await;
	assert_eq!(stats.total_requests, 1);
	assert_eq!(stats.cache_hits, 1);
	assert_eq!(stats.successful_requests, 1);
}

#[tokio::test]
async fn test_circuit_breaker_rejection_increments_stats() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);
	client.circuit_breaker.force_open().await;

	let res = client.call("getblockcount", vec![]).await;
	assert!(res.is_err());

	let stats = client.get_stats().await;
	assert_eq!(stats.circuit_breaker_rejections, 1);
	assert_eq!(stats.failed_requests, 1);
}

#[test]
fn test_unconfirmed_raw_transaction_not_cached() {
	let config = ProductionClientConfig::default();
	let client = ProductionRpcClient::new("https://testnet.neo.org:443".to_string(), config);

	let unconfirmed = serde_json::json!({ "txid": "0xabc" });
	let confirmed = serde_json::json!({ "txid": "0xabc", "blockhash": "0xdef" });
	assert!(client.response_ttl("getrawtransaction", &unconfirmed).is_none());
	assert!(client.response_ttl("getrawtransaction", &confirmed).is_some());
}

#[tokio::test]
async fn health_probe_bypasses_cached_version() {
	let client = ProductionRpcClient::new("http://localhost".into(), Default::default());
	let key = client.create_cache_key("getversion", &[]);
	client
		.cache
		.insert_with_ttl(key, serde_json::json!({"version": "cached"}), Duration::from_secs(60))
		.await;
	client.circuit_breaker.force_open().await;
	assert!(!client.health_check().await.unwrap());
	assert_eq!(client.get_stats().await.cache_hits, 0);
}

#[tokio::test]
async fn provider_rejection_preserves_error_without_tripping_breaker() {
	use crate::neo_clients::{CircuitState, JsonRpcError, ProviderError};
	let breaker =
		CircuitBreaker::new(CircuitBreakerConfig { failure_threshold: 1, ..Default::default() });
	let error = |code| async move {
		let rpc = JsonRpcError { code, message: "test".into(), data: None };
		Err::<(), _>(Neo3Error::Network(NetworkError::Provider(Box::new(
			ProviderError::JsonRpcError(rpc),
		))))
	};
	let failure = breaker
		.call_if_allowed(error(-32602), ProductionRpcClient::is_service_failure)
		.await
		.unwrap()
		.unwrap_err();
	assert!(!crate::neo_error::unified::NeoError::from(failure).is_retryable());
	assert_eq!(breaker.get_state().await, CircuitState::Closed);
	let failure = breaker
		.call_if_allowed(error(429), ProductionRpcClient::is_service_failure)
		.await
		.unwrap()
		.unwrap_err();
	assert!(crate::neo_error::unified::NeoError::from(failure).is_retryable());
	assert_eq!(breaker.get_state().await, CircuitState::Open);
}

#[test]
fn raw_transaction_result_requires_canonical_bytes_and_correct_id() {
	use serde_json::json;
	// Fixed vector: version 0, expiry 50, account 1, RET, empty witness.
	// The ID is SHA-256 of the first 50 bytes in display order.
	let hash = json!("0X133E0DE691B1709179364C0B7C3B13943F7FC372E1ECB20ADA4036BDF11710A0");
	let raw = json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAMgAAAAEBAAAAAAAAAAAAAAAAAAAAAAAAAAAAAUABAAA=");
	let check = ProductionRpcClient::validate_result;
	for params in
		[vec![hash.clone()], vec![hash.clone(), json!(false)], vec![hash.clone(), json!(0)]]
	{
		assert!(check("getrawtransaction", &params, &raw).is_ok());
		for bad in [json!("AQID"), json!("?"), json!(null), json!({"hash":hash})] {
			assert!(check("getrawtransaction", &params, &bad).is_err());
		}
	}
	for other in [json!("ab".repeat(32)), json!(""), json!(null)] {
		assert!(check("getrawtransaction", &[other, json!(false)], &raw).is_err());
	}
}

#[test]
fn verbose_identity_checks_handle_prefix_case_headers_and_raw_blocks() {
	use serde_json::json;
	let hash = "ab".repeat(32);
	let selector = json!(format!("0X{}", hash.to_uppercase()));
	let header = json!({"hash":hash, "index":42});
	let check = ProductionRpcClient::validate_result;
	assert!(check("getblockheader", &[selector.clone(), json!(1)], &header).is_ok());
	assert!(check("getblock", &[selector.clone(), json!(true)], &header).is_err());
	assert!(check("getblock", &[selector.clone(), json!(false)], &json!("AQID")).is_err());
	assert!(check("getblock", &[selector, json!(true)], &json!("AQID")).is_err());
	assert!(check("getblockheader", &[json!("42"), json!(true)], &header).is_ok());
	assert!(check("getblockheader", &[json!("11".repeat(32)), json!(true)], &header).is_err());
}

#[test]
fn production_block_queries_validate_payload_type_and_range() {
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	use serde_json::json;
	let samples: Value =
		serde_json::from_str(include_str!("../../tests/fixtures/n3_raw_blocks.json")).unwrap();
	let sample = &samples[0];
	let bytes = STANDARD.decode(sample["block"].as_str().unwrap()).unwrap();
	let header = json!(STANDARD.encode(&bytes[..sample["header_size"].as_u64().unwrap() as usize]));
	let check = ProductionRpcClient::validate_result;
	for id in [sample["hash"].clone(), json!(0), json!("0")] {
		let params = [id.clone(), json!(false)];
		assert!(check("getblockheader", &params, &header).is_ok());
		assert!(check("getblockheader", &params, &sample["block"]).is_err());
		assert!(check("getblock", &params, &header).is_err());
		assert!(check("getblock", &[id], &sample["block"]).is_ok());
	}
	for method in
		["getblockcount", "getblockheadercount", "gettransactionheight", "getconnectioncount"]
	{
		assert!(check(method, &[], &json!(u32::MAX)).is_ok());
		assert!(check(method, &[], &json!(u64::from(u32::MAX) + 1)).is_err());
	}
	for method in ["getblockhash", "getbestblockhash"] {
		assert!(check(method, &[], &sample["hash"]).is_ok());
		assert!(check(method, &[], &json!("0xff")).is_err());
	}
}

#[test]
fn malformed_counts_and_versions_are_not_healthy_responses() {
	for value in [
		Value::Null,
		serde_json::json!({}),
		serde_json::json!({"useragent":"node", "protocol":false}),
	] {
		assert!(ProductionRpcClient::validate_result("getversion", &[], &value).is_err());
	}
	assert!(
		ProductionRpcClient::validate_result(
			"getversion",
			&[],
			&crate::neo_clients::node_version_json()
		)
		.is_ok()
	);
	for value in [Value::Null, Value::from(-1), Value::from("unknown")] {
		assert!(ProductionRpcClient::validate_result("getblockcount", &[], &value).is_err());
	}
	assert!(ProductionRpcClient::validate_result("getblockcount", &[], &Value::from(42)).is_ok());
}
