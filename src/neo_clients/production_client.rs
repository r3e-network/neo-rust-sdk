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
#[derive(Debug, Default, Clone)]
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
		self.stats.read().await.clone()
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
#[cfg(test)]
#[path = "production_client_tests.rs"]
mod tests;
