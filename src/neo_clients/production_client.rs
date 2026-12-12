#![allow(deprecated)]
use crate::{
	neo_clients::{
		BlockId, Cache, CacheConfig, CircuitBreaker, CircuitBreakerConfig, ConnectionPool,
		PoolConfig, RpcCache,
	},
	neo_error::{Neo3Error, Neo3Result, NetworkError, SerializationError},
	neo_types::{Base64Encode, TryBase64Encode},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::RwLock;

/// Production-ready RPC client with connection pooling, caching, and circuit breaker
pub struct ProductionRpcClient {
	pool: ConnectionPool,
	cache: RpcCache,
	circuit_breaker: CircuitBreaker,
	config: ProductionClientConfig,
	stats: Arc<RwLock<ProductionClientStats>>,
}

/// Configuration for production RPC client
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProductionClientConfig {
	/// Connection pool configuration
	pub pool_config: PoolConfig,
	/// Cache configuration
	pub cache_config: CacheConfig,
	/// Circuit breaker configuration
	pub circuit_breaker_config: CircuitBreakerConfig,
	/// Enable request/response logging
	pub enable_logging: bool,
	/// Enable metrics collection
	pub enable_metrics: bool,
}

impl ProductionClientConfig {
	/// Creates a new builder for the configuration
	#[must_use]
	pub fn builder() -> ProductionClientConfigBuilder {
		ProductionClientConfigBuilder::default()
	}
}

/// Builder for `ProductionClientConfig`
#[derive(Debug, Default, Clone)]
pub struct ProductionClientConfigBuilder {
	pool_config: Option<PoolConfig>,
	cache_config: Option<CacheConfig>,
	circuit_breaker_config: Option<CircuitBreakerConfig>,
	enable_logging: Option<bool>,
	enable_metrics: Option<bool>,
}

impl ProductionClientConfigBuilder {
	/// Sets the connection pool configuration
	#[must_use]
	pub fn pool_config(mut self, config: PoolConfig) -> Self {
		self.pool_config = Some(config);
		self
	}

	/// Sets the cache configuration
	#[must_use]
	pub fn cache_config(mut self, config: CacheConfig) -> Self {
		self.cache_config = Some(config);
		self
	}

	/// Sets the circuit breaker configuration
	#[must_use]
	pub fn circuit_breaker_config(mut self, config: CircuitBreakerConfig) -> Self {
		self.circuit_breaker_config = Some(config);
		self
	}

	/// Enables or disables request/response logging
	#[must_use]
	pub fn enable_logging(mut self, enable: bool) -> Self {
		self.enable_logging = Some(enable);
		self
	}

	/// Enables or disables metrics collection
	#[must_use]
	pub fn enable_metrics(mut self, enable: bool) -> Self {
		self.enable_metrics = Some(enable);
		self
	}

	/// Builds the `ProductionClientConfig`
	pub fn build(self) -> ProductionClientConfig {
		let default = ProductionClientConfig::default();
		ProductionClientConfig {
			pool_config: self.pool_config.unwrap_or(default.pool_config),
			cache_config: self.cache_config.unwrap_or(default.cache_config),
			circuit_breaker_config: self
				.circuit_breaker_config
				.unwrap_or(default.circuit_breaker_config),
			enable_logging: self.enable_logging.unwrap_or(default.enable_logging),
			enable_metrics: self.enable_metrics.unwrap_or(default.enable_metrics),
		}
	}
}

impl Default for ProductionClientConfig {
	fn default() -> Self {
		Self {
			pool_config: PoolConfig {
				max_connections: 20,
				min_idle: 5,
				max_idle_time: Duration::from_secs(300),
				connection_timeout: Duration::from_secs(30),
				request_timeout: Duration::from_secs(60),
				max_retries: 3,
				retry_delay: Duration::from_millis(1000),
			},
			cache_config: CacheConfig {
				max_entries: 10000,
				default_ttl: Duration::from_secs(30),
				cleanup_interval: Duration::from_secs(60),
				enable_lru: true,
			},
			circuit_breaker_config: CircuitBreakerConfig {
				failure_threshold: 5,
				timeout: Duration::from_secs(60),
				success_threshold: 3,
				failure_window: Duration::from_secs(60),
				half_open_max_requests: 3,
			},
			enable_logging: true,
			enable_metrics: true,
		}
	}
}

/// Production client statistics
#[derive(Debug, Default)]
pub struct ProductionClientStats {
	/// Total number of requests handled by the client
	pub total_requests: u64,
	/// Number of requests served from cache
	pub cache_hits: u64,
	/// Number of requests that missed the cache
	pub cache_misses: u64,
	/// Number of requests rejected by the circuit breaker
	pub circuit_breaker_rejections: u64,
	/// Number of requests that completed successfully
	pub successful_requests: u64,
	/// Number of requests that failed
	pub failed_requests: u64,
	/// Rolling average response time in milliseconds
	pub average_response_time_ms: f64,
}

impl ProductionRpcClient {
	/// Create a new production RPC client
	pub fn new(endpoint: String, config: ProductionClientConfig) -> Self {
		let pool = ConnectionPool::new(endpoint, config.pool_config.clone());
		let cache = Cache::new(config.cache_config);
		let circuit_breaker = CircuitBreaker::new(config.circuit_breaker_config.clone());

		Self {
			pool,
			cache,
			circuit_breaker,
			config,
			stats: Arc::new(RwLock::new(ProductionClientStats::default())),
		}
	}

	/// Execute an RPC call with pooling, caching and circuit breaking.
	/// Known submissions, wallet changes and session mutations are attempted once.
	/// A transport error can mean the node completed the request but lost the reply.
	pub async fn call(&self, method: &str, params: Vec<Value>) -> Neo3Result<Value> {
		self.call_inner(method, params, self.is_cacheable_method(method)).await
	}

	async fn call_inner(
		&self,
		method: &str,
		params: Vec<Value>,
		cacheable: bool,
	) -> Neo3Result<Value> {
		let start_time = std::time::Instant::now();

		if self.config.enable_metrics {
			let mut stats = self.stats.write().await;
			stats.total_requests += 1;
		}

		let cache_key = cacheable
			.then(|| (self.create_cache_key(method, &params), self.cache.invalidation_epoch()));

		// Check cache first for idempotent operations
		if let Some((key, _)) = &cache_key {
			if let Some(cached_result) = self.cache.get(key).await {
				if self.config.enable_metrics {
					let mut stats = self.stats.write().await;
					stats.cache_hits += 1;
					stats.successful_requests += 1;
				}
				return Ok(cached_result);
			} else if self.config.enable_metrics {
				let mut stats = self.stats.write().await;
				stats.cache_misses += 1;
			}
		}

		// Share the payload across attempts instead of cloning the JSON tree.
		let params = Arc::new(params);
		let rpc_method: Arc<str> = Arc::from(method);
		let retries =
			if super::must_not_replay(method) { 0 } else { self.config.pool_config.max_retries };
		let request = self.pool.execute_with_retry_limit(retries, move |client| {
			let params = Arc::clone(&params);
			let method = Arc::clone(&rpc_method);
			Box::pin(async move {
				let value = client
					.request::<_, Value>(&method, params.as_slice())
					.await
					.map_err(|e| Neo3Error::Network(NetworkError::Provider(Box::new(e))))?;
				Self::validate_result(&method, &params, &value)?;
				Ok(value)
			})
		});
		let outcome = self.circuit_breaker.call_if_allowed(request, Self::is_service_failure).await;
		let rejected_by_cb = outcome.is_none();
		let result = outcome.unwrap_or(Err(Neo3Error::Network(NetworkError::RateLimitExceeded)));

		// A lost acknowledgement may still mean the submission took effect.
		if !rejected_by_cb && super::is_submission_method(method) {
			self.cache
				.invalidate_where(|key| {
					key.starts_with("getnep17balances:")
						|| key.starts_with("getcontractstate:")
						|| key.starts_with("getblockcount:")
				})
				.await;
		} else if let Ok(value) = &result
			&& let Some((key, epoch)) = cache_key
			&& let Some(ttl) = self.response_ttl(method, value)
		{
			self.cache.insert_if_current(key, value.clone(), ttl, Some(epoch)).await;
		}

		let elapsed = start_time.elapsed();
		if self.config.enable_metrics {
			let mut stats = self.stats.write().await;
			match &result {
				Ok(_) => {
					stats.successful_requests += 1;
				},
				Err(_) => {
					stats.failed_requests += 1;
					if rejected_by_cb {
						stats.circuit_breaker_rejections += 1;
					}
				},
			}

			// Update average response time for network calls
			let measured_requests = (stats.successful_requests - stats.cache_hits)
				+ (stats.failed_requests - stats.circuit_breaker_rejections);
			if !rejected_by_cb && measured_requests > 0 {
				stats.average_response_time_ms = (stats.average_response_time_ms
					* (measured_requests - 1) as f64
					+ elapsed.as_secs_f64() * 1000.0)
					/ measured_requests as f64;
			}
		}

		if self.config.enable_logging {
			match &result {
				Ok(_) => {
					tracing::info!(
						method = method,
						duration_ms = elapsed.as_millis(),
						"RPC call successful"
					);
				},
				Err(e) => {
					tracing::error!(
						method = method,
						duration_ms = elapsed.as_millis(),
						error = %e,
						"RPC call failed"
					);
				},
			}
		}

		result
	}

	// A deterministic rejection (e.g. invalid parameters) is a valid response
	// from a working service. It must not disable unrelated RPC methods.
	fn is_service_failure(error: &Neo3Error) -> bool {
		if let Neo3Error::Network(NetworkError::Provider(source)) = error
			&& let crate::neo_clients::ProviderError::JsonRpcError(rpc) = source.as_ref()
		{
			return rpc.is_retryable() || rpc.code == -32603;
		}
		true
	}

	/// Get current block count with caching
	pub async fn get_block_count(&self) -> Neo3Result<u64> {
		let result = self.call("getblockcount", vec![]).await?;
		result.as_u64().ok_or_else(|| {
			Neo3Error::Serialization(crate::neo_error::SerializationError::InvalidFormat(
				"Invalid block count format".to_string(),
			))
		})
	}

	/// Get a block by hash or index. Confirmation metadata is cached for five seconds.
	pub async fn get_block(&self, identifier: Value) -> Neo3Result<Value> {
		self.call("getblock", vec![identifier, Value::Bool(true)]).await
	}

	/// Get a transaction. Only confirmed transactions are cached.
	pub async fn get_transaction(&self, tx_hash: String) -> Neo3Result<Value> {
		self.call("getrawtransaction", vec![Value::String(tx_hash), Value::Bool(true)])
			.await
	}

	/// Get contract state with short-term caching
	pub async fn get_contract_state(&self, contract_hash: String) -> Neo3Result<Value> {
		self.call("getcontractstate", vec![Value::String(contract_hash)]).await
	}

	/// Get balance with very short-term caching
	pub async fn get_nep17_balances(&self, address: String) -> Neo3Result<Value> {
		self.call("getnep17balances", vec![Value::String(address)]).await
	}

	/// Submit a signed transaction in hexadecimal, optionally prefixed with 0x.
	/// Invalid hex is rejected locally. The node receives Base64.
	pub async fn send_raw_transaction(&self, transaction_hex: String) -> Neo3Result<Value> {
		let encoded = transaction_hex
			.try_to_base64()
			.map_err(|error| SerializationError::InvalidFormat(error.to_string()))?;
		self.call("sendrawtransaction", vec![Value::String(encoded)]).await
	}

	/// Submit serialized, signed transaction bytes without an intermediate hex string.
	pub async fn send_raw_transaction_bytes(&self, bytes: &[u8]) -> Neo3Result<Value> {
		self.call("sendrawtransaction", vec![Value::String(bytes.to_base64())]).await
	}

	/// Get production client statistics
	pub async fn get_stats(&self) -> ProductionClientStats {
		let stats = self.stats.read().await;
		ProductionClientStats {
			total_requests: stats.total_requests,
			cache_hits: stats.cache_hits,
			cache_misses: stats.cache_misses,
			circuit_breaker_rejections: stats.circuit_breaker_rejections,
			successful_requests: stats.successful_requests,
			failed_requests: stats.failed_requests,
			average_response_time_ms: stats.average_response_time_ms,
		}
	}

	/// Get detailed health information
	pub async fn get_health(&self) -> serde_json::Value {
		let stats = self.get_stats().await;
		let pool_stats = self.pool.get_stats().await;
		let cache_stats = self.cache.stats().await;
		let cb_stats = self.circuit_breaker.get_stats().await;

		serde_json::json!({
			"status": if cb_stats.current_state == crate::neo_clients::CircuitState::Open { "unhealthy" } else { "healthy" },
			"timestamp": time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
			"stats": {
				"total_requests": stats.total_requests,
				"success_rate": if stats.total_requests > 0 {
					stats.successful_requests as f64 / stats.total_requests as f64
				} else { 0.0 },
				"cache_hit_rate": cache_stats.hit_rate(),
				"average_response_time_ms": stats.average_response_time_ms,
				"circuit_breaker_state": format!("{:?}", cb_stats.current_state),
				"pool": {
					"active_connections": pool_stats.current_active_connections,
					"idle_connections": pool_stats.current_idle_connections,
					"total_created": pool_stats.total_connections_created
				}
			}
		})
	}

	/// Probe the node directly without reading or populating the version cache.
	pub async fn health_check(&self) -> Neo3Result<bool> {
		match self.call_inner("getversion", vec![], false).await {
			Ok(_) => Ok(true),
			Err(_) => Ok(false),
		}
	}

	/// Create cache key for method and parameters
	fn create_cache_key(&self, method: &str, params: &[Value]) -> String {
		let params_str = serde_json::to_string(params).unwrap_or_default();
		format!("{}:{}", method, params_str)
	}

	// Reject malformed replies before recording a successful RPC call.
	fn validate_result(method: &str, params: &[Value], value: &Value) -> Neo3Result<()> {
		let verbose = params.get(1).is_some_and(|flag| {
			flag.as_bool() == Some(true) || flag.as_u64().is_some_and(|number| number > 0)
		});
		let valid = match method {
			"getrawtransaction" if !verbose => {
				let Some(hash) = params.first().and_then(Self::lookup_hash) else {
					return Err(SerializationError::InvalidFormat(
						"Invalid transaction hash".into(),
					)
					.into());
				};
				let encoded = value.as_str().ok_or_else(|| {
					SerializationError::InvalidFormat("Expected Base64 transaction".into())
				})?;
				super::rpc::decode_raw_transaction(encoded, hash)
					.map_err(|err| SerializationError::InvalidFormat(err.to_string()))?;
				true
			},
			"getblock" | "getblockheader" if !verbose => {
				let Some(id) = params.first().and_then(Self::block_id) else {
					return Err(SerializationError::InvalidFormat(
						"Invalid block identifier".into(),
					)
					.into());
				};
				let encoded = value.as_str().ok_or_else(|| {
					SerializationError::InvalidFormat(format!("Expected Base64 from {method}"))
				})?;
				id.validate_raw(encoded, method == "getblockheader")
					.map_err(|err| SerializationError::InvalidFormat(err.to_string()))?;
				true
			},
			"getblock" | "getblockheader" | "getrawtransaction" => {
				Self::matches_lookup(method, params.first(), value)
			},
			"getnep17balances" | "getnep11balances" | "getnep17transfers" | "getnep11transfers" => {
				super::token_response::validate_token_result(method, params, value)
					.map_err(SerializationError::InvalidFormat)?;
				true
			},
			"getblockcount"
			| "getblockheadercount"
			| "getconnectioncount"
			| "gettransactionheight" => value.as_u64().is_some_and(|n| u32::try_from(n).is_ok()),
			"getblockhash" | "getbestblockhash" => Self::lookup_hash(value).is_some(),
			"getcontractstate" => {
				super::rpc::contract_reply::validate_contract(params, value)
					.map_err(|e| SerializationError::InvalidFormat(e.to_string()))?;
				true
			},
			"getnativecontracts" => {
				super::rpc::contract_reply::validate_native_contracts(value)
					.map_err(|e| SerializationError::InvalidFormat(e.to_string()))?;
				true
			},
			"getpeers" => {
				use serde::Deserialize;
				let peers = crate::neo_protocol::Peers::deserialize(value)
					.map_err(|e| SerializationError::InvalidFormat(e.to_string()))?;
				super::rpc::check_peers(&peers)
					.map_err(|e| SerializationError::InvalidFormat(e.to_string()))?;
				true
			},
			"getversion" => {
				// Keep the original node JSON (including extension fields) in the cache.
				super::rpc::decode_node_version(value.clone())
					.map_err(|e| SerializationError::InvalidFormat(e.to_string()))?;
				true
			},
			_ => true,
		};
		if !valid {
			return Err(
				SerializationError::InvalidFormat(format!("Invalid {method} result")).into()
			);
		}
		Ok(())
	}

	fn block_id(value: &Value) -> Option<BlockId> {
		if let Some(text) = value.as_str() {
			text.parse().ok()
		} else {
			u32::try_from(value.as_u64()?).ok().map(BlockId::Index)
		}
	}

	fn lookup_hash(value: &Value) -> Option<primitive_types::H256> {
		crate::neo_protocol::parse_rpc_hash(value.as_str()?)
	}

	// Accept the node's optional 0x hash prefix in verbose replies.
	fn matches_lookup(method: &str, requested: Option<&Value>, result: &Value) -> bool {
		let Some(requested) = requested else { return false };
		let Some(actual) = result.get("hash").and_then(Self::lookup_hash) else { return false };
		if method == "getrawtransaction" {
			return Self::lookup_hash(requested) == Some(actual);
		}
		let Some(index) = result
			.get("index")
			.and_then(Value::as_u64)
			.and_then(|index| u32::try_from(index).ok())
		else {
			return false;
		};
		if !Self::block_id(requested).is_some_and(|id| id.check(index, actual).is_ok()) {
			return false;
		}
		if method == "getblockheader" {
			return true;
		}
		let Some(root) = result.get("merkleroot").and_then(Self::lookup_hash) else {
			return false;
		};
		let Some(entries) = result.get("tx").and_then(Value::as_array) else {
			return false;
		};
		let ids = entries
			.iter()
			.map(|entry| Self::lookup_hash(entry.get("hash")?))
			.collect::<Option<Vec<_>>>();
		ids.is_some_and(|ids| {
			crate::neo_protocol::transaction_merkle_root(ids.into_iter()) == Some(root)
		})
	}

	/// Check if a method should be cached
	fn is_cacheable_method(&self, method: &str) -> bool {
		matches!(
			method,
			"getblock"
				| "getrawtransaction"
				| "getcontractstate"
				| "getnep17balances"
				| "getblockcount"
				| "getversion"
				| "getpeers"
				| "getconnectioncount"
		)
	}

	fn response_ttl(&self, method: &str, value: &Value) -> Option<Duration> {
		if value.is_null() || !self.is_cacheable_method(method) {
			return None;
		}
		let ttl = match method {
			"getblock" => RpcCache::block_ttl(value),
			"getrawtransaction" => RpcCache::transaction_ttl(value),
			"getcontractstate" => Duration::from_secs(60),
			"getnep17balances" => Duration::from_secs(10),
			"getblockcount" => Duration::from_secs(5),
			_ => self.config.cache_config.default_ttl,
		};
		(!ttl.is_zero()).then_some(ttl)
	}
}

#[cfg(test)]
mod tests {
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
				let reply =
					b"HTTP/1.1 200 OK\r\nContent-Length: 128\r\nConnection: close\r\n\r\n{}";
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
			test_node(vec![("getpeers", json!([]), bad), ("getpeers", json!([]), good.clone())])
				.await;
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
		let breaker = CircuitBreaker::new(CircuitBreakerConfig {
			failure_threshold: 1,
			..Default::default()
		});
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
		let header =
			json!(STANDARD.encode(&bytes[..sample["header_size"].as_u64().unwrap() as usize]));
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
		assert!(
			ProductionRpcClient::validate_result("getblockcount", &[], &Value::from(42)).is_ok()
		);
	}
}
