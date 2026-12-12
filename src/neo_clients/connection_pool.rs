#![allow(deprecated)]

use crate::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_error::{Neo3Error, Neo3Result, NetworkError},
};
use std::{
	collections::VecDeque,
	sync::{Arc, Mutex, MutexGuard},
	time::{Duration, Instant},
};
use tokio::sync::{Semaphore, watch};

/// Configuration for connection pool
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PoolConfig {
	/// Maximum concurrent connections. Zero rejects requests immediately.
	pub max_connections: usize,
	/// Minimum idle connections to maintain, limited by available capacity.
	pub min_idle: usize,
	/// Maximum time a connection can be idle before being closed
	pub max_idle_time: Duration,
	/// Connection timeout
	pub connection_timeout: Duration,
	/// Request timeout
	pub request_timeout: Duration,
	/// Maximum number of retries for failed requests
	pub max_retries: u32,
	/// Initial exponential retry delay, capped at 60 seconds including jitter.
	pub retry_delay: Duration,
}

impl PoolConfig {
	/// Creates a new builder for the configuration
	#[must_use]
	pub fn builder() -> PoolConfigBuilder {
		PoolConfigBuilder::default()
	}
}

/// Builder for `PoolConfig`
#[derive(Debug, Default, Clone)]
pub struct PoolConfigBuilder {
	max_connections: Option<usize>,
	min_idle: Option<usize>,
	max_idle_time: Option<Duration>,
	connection_timeout: Option<Duration>,
	request_timeout: Option<Duration>,
	max_retries: Option<u32>,
	retry_delay: Option<Duration>,
}

impl PoolConfigBuilder {
	/// Sets the maximum number of concurrent connections
	#[must_use]
	pub fn max_connections(mut self, val: usize) -> Self {
		self.max_connections = Some(val);
		self
	}

	/// Sets the minimum number of idle connections
	#[must_use]
	pub fn min_idle(mut self, val: usize) -> Self {
		self.min_idle = Some(val);
		self
	}

	/// Sets the maximum idle time
	#[must_use]
	pub fn max_idle_time(mut self, val: Duration) -> Self {
		self.max_idle_time = Some(val);
		self
	}

	/// Sets the connection timeout
	#[must_use]
	pub fn connection_timeout(mut self, val: Duration) -> Self {
		self.connection_timeout = Some(val);
		self
	}

	/// Sets the request timeout
	#[must_use]
	pub fn request_timeout(mut self, val: Duration) -> Self {
		self.request_timeout = Some(val);
		self
	}

	/// Sets the maximum number of retries
	#[must_use]
	pub fn max_retries(mut self, val: u32) -> Self {
		self.max_retries = Some(val);
		self
	}

	/// Sets the retry delay
	#[must_use]
	pub fn retry_delay(mut self, val: Duration) -> Self {
		self.retry_delay = Some(val);
		self
	}

	/// Builds the `PoolConfig`
	pub fn build(self) -> PoolConfig {
		let default = PoolConfig::default();
		PoolConfig {
			max_connections: self.max_connections.unwrap_or(default.max_connections),
			min_idle: self.min_idle.unwrap_or(default.min_idle),
			max_idle_time: self.max_idle_time.unwrap_or(default.max_idle_time),
			connection_timeout: self.connection_timeout.unwrap_or(default.connection_timeout),
			request_timeout: self.request_timeout.unwrap_or(default.request_timeout),
			max_retries: self.max_retries.unwrap_or(default.max_retries),
			retry_delay: self.retry_delay.unwrap_or(default.retry_delay),
		}
	}
}

impl Default for PoolConfig {
	fn default() -> Self {
		Self {
			max_connections: 10,
			min_idle: 2,
			max_idle_time: Duration::from_secs(300), // 5 minutes
			connection_timeout: Duration::from_secs(30),
			request_timeout: Duration::from_secs(60),
			max_retries: 3,
			retry_delay: Duration::from_millis(1000),
		}
	}
}

/// A pooled connection wrapper
#[derive(Debug)]
struct PooledConnection {
	client: RpcClient<HttpProvider>,
	last_used: Instant,
}

impl PooledConnection {
	fn new(endpoint: &str, connection_timeout: Duration) -> Neo3Result<Self> {
		let url = reqwest::Url::parse(endpoint).map_err(|e| {
			Neo3Error::Network(crate::neo_error::NetworkError::ConnectionFailed(e.to_string()))
		})?;
		let builder = reqwest::Client::builder().connect_timeout(connection_timeout);
		#[cfg(test)]
		let builder =
			if url.host_str() == Some("127.0.0.1") { builder.no_proxy() } else { builder };
		let client = builder.build().map_err(|e| {
			Neo3Error::Network(crate::neo_error::NetworkError::ConnectionFailed(e.to_string()))
		})?;
		let provider = HttpProvider::new_with_client(url, client);
		let client = RpcClient::new(provider);

		Ok(Self { client, last_used: Instant::now() })
	}

	fn is_expired(&self, max_idle_time: Duration) -> bool {
		self.last_used.elapsed() >= max_idle_time
	}
}

/// High-performance connection pool for Neo RPC clients
pub struct ConnectionPool {
	inner: Arc<PoolInner>,
}

struct PoolInner {
	config: PoolConfig,
	endpoint: String,
	semaphore: Semaphore,
	shutdown: watch::Sender<bool>,
	state: Mutex<PoolState>,
}

#[derive(Default)]
struct PoolState {
	idle: VecDeque<PooledConnection>,
	stats: PoolStats,
}

/// Connection pool statistics
#[derive(Debug, Default, Clone)]
pub struct PoolStats {
	/// Total number of connections created over the pool's lifetime
	pub total_connections_created: u64,
	/// Total logical requests, including cancelled calls, counted once across attempts
	pub total_requests: u64,
	/// Number of requests that completed successfully
	pub successful_requests: u64,
	/// Number of requests that failed
	pub failed_requests: u64,
	/// Number of additional attempts started after the initial request
	pub retried_requests: u64,
	/// Number of connections currently checked out
	pub current_active_connections: usize,
	/// Number of idle connections currently held by the pool
	pub current_idle_connections: usize,
}

impl ConnectionPool {
	/// Create a new connection pool
	pub fn new(endpoint: String, mut config: PoolConfig) -> Self {
		config.max_connections = config.max_connections.min(Semaphore::MAX_PERMITS);
		config.min_idle = config.min_idle.min(config.max_connections);
		let semaphore = Semaphore::new(config.max_connections);
		let (shutdown, _) = watch::channel(false);
		Self {
			inner: Arc::new(PoolInner {
				config,
				endpoint,
				semaphore,
				shutdown,
				state: Mutex::default(),
			}),
		}
	}

	/// Execute a request, retrying transient network failures only.
	/// Each attempt releases its connection slot before waiting for the next one.
	pub async fn execute<F, T>(&self, operation: F) -> Neo3Result<T>
	where
		F: Fn(
				&RpcClient<HttpProvider>,
			)
				-> std::pin::Pin<Box<dyn std::future::Future<Output = Neo3Result<T>> + Send + '_>>
			+ Send
			+ Sync,
		T: Send,
	{
		self.execute_with_retry_limit(self.inner.config.max_retries, operation).await
	}

	pub(super) async fn execute_with_retry_limit<F, T>(
		&self,
		max_retries: u32,
		operation: F,
	) -> Neo3Result<T>
	where
		F: Fn(
				&RpcClient<HttpProvider>,
			)
				-> std::pin::Pin<Box<dyn std::future::Future<Output = Neo3Result<T>> + Send + '_>>
			+ Send
			+ Sync,
		T: Send,
	{
		let pool = &self.inner;
		pool.state().stats.total_requests += 1;
		let result = async {
			if pool.config.max_connections == 0 {
				return Err(Neo3Error::Config("Pool max_connections must be positive".into()));
			}
			let mut retries = 0;
			loop {
				let permit = pool
					.semaphore
					.acquire()
					.await
					.map_err(|_| Neo3Error::Network(NetworkError::PoolClosed))?;
				if retries > 0 {
					pool.state().stats.retried_requests += 1;
				}
				let connection = pool.get_connection()?;
				let result = tokio::time::timeout(
					pool.config.request_timeout,
					operation(&connection.client),
				)
				.await
				.unwrap_or(Err(Neo3Error::Network(NetworkError::Timeout)));
				match result {
					Ok(value) => {
						pool.put_back(connection);
						return Ok(value);
					},
					Err(error) => {
						if !is_transient(&error) {
							pool.put_back(connection);
							return Err(error);
						}
						if retries == max_retries {
							return Err(error);
						}
						drop(connection);
						drop(permit);
						retries += 1;
						let hint = match &error {
							Neo3Error::Network(NetworkError::Provider(source)) => {
								source.retry_after()
							},
							_ => None,
						};
						let delay = hint.unwrap_or_else(|| {
							super::with_jitter(super::retry_backoff(
								pool.config.retry_delay,
								retries,
							))
						});
						let mut shutdown = pool.shutdown.subscribe();
						tokio::select! {
							_ = shutdown.wait_for(|closed| *closed) => {
								return Err(Neo3Error::Network(NetworkError::PoolClosed));
							},
							_ = tokio::time::sleep(delay) => {},
						}
					},
				}
			}
		}
		.await;
		let mut state = pool.state();
		if result.is_ok() {
			state.stats.successful_requests += 1;
		} else {
			state.stats.failed_requests += 1;
		}
		result
	}

	/// Check idle connections without holding the pool lock across network I/O.
	pub async fn health_check(&self) {
		self.inner.health_check().await;
	}

	/// Get current pool statistics
	pub async fn get_stats(&self) -> PoolStats {
		let state = self.inner.state();
		PoolStats {
			// Permits are released even if a caller drops an in-flight future.
			current_active_connections: self.inner.config.max_connections
				- self.inner.semaphore.available_permits(),
			current_idle_connections: state.idle.len(),
			..state.stats.clone()
		}
	}

	/// Check idle connections and replenish the idle reserve every 30 seconds.
	/// The task exits after the pool is closed or dropped.
	pub fn start_maintenance_task(&self) -> tokio::task::JoinHandle<()> {
		let weak = Arc::downgrade(&self.inner);
		let mut shutdown = self.inner.shutdown.subscribe();
		tokio::spawn(async move {
			let maintain = async {
				while let Some(pool) = weak.upgrade() {
					pool.health_check().await;
					pool.replenish();
					drop(pool);
					tokio::time::sleep(Duration::from_secs(30)).await;
				}
			};
			tokio::select! {
				biased;
				_ = shutdown.wait_for(|closed| *closed) => {},
				_ = maintain => {},
			}
		})
	}

	/// Close the pool, cancelling retry waits and rejecting queued and future calls. In-flight operations may finish.
	pub async fn close(&self) {
		self.inner.semaphore.close();
		self.inner.shutdown.send_replace(true);
		self.inner.state().idle.clear();
	}
}

fn is_transient(error: &Neo3Error) -> bool {
	matches!(error, Neo3Error::Network(error) if error.is_retryable())
}

impl PoolInner {
	fn state(&self) -> MutexGuard<'_, PoolState> {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn get_connection(&self) -> Neo3Result<PooledConnection> {
		{
			let mut state = self.state();
			while let Some(conn) = state.idle.pop_back() {
				if !conn.is_expired(self.config.max_idle_time) {
					return Ok(conn);
				}
			}
		}
		let connection = PooledConnection::new(&self.endpoint, self.config.connection_timeout)?;
		self.state().stats.total_connections_created += 1;
		Ok(connection)
	}

	fn put_back(&self, mut connection: PooledConnection) {
		let mut state = self.state();
		if !self.semaphore.is_closed() && !self.config.max_idle_time.is_zero() {
			connection.last_used = Instant::now();
			state.idle.push_back(connection);
		}
	}

	async fn health_check(&self) {
		let count = self.state().idle.len();
		for _ in 0..count {
			let Ok(_permit) = self.semaphore.try_acquire() else { break };
			let Some(connection) = self.state().idle.pop_front() else { break };
			if connection.is_expired(self.config.max_idle_time) {
				continue;
			}
			let healthy =
				tokio::time::timeout(self.config.request_timeout, connection.client.get_version())
					.await;
			if matches!(healthy, Ok(Ok(_))) && !connection.is_expired(self.config.max_idle_time) {
				// A health probe is not user activity and must not extend the idle lifetime.
				let mut state = self.state();
				if !self.semaphore.is_closed() {
					state.idle.push_back(connection);
				}
			}
		}
	}

	fn replenish(&self) {
		if self.config.max_idle_time.is_zero() {
			return;
		}
		while self.state().idle.len() < self.config.min_idle {
			let Ok(_permit) = self.semaphore.try_acquire() else { break };
			if self.state().idle.len() > self.semaphore.available_permits() {
				break;
			}
			let Ok(conn) = PooledConnection::new(&self.endpoint, self.config.connection_timeout)
			else {
				break;
			};
			let mut state = self.state();
			state.stats.total_connections_created += 1;
			if self.semaphore.is_closed() || state.idle.len() >= self.config.min_idle {
				break;
			}
			state.idle.push_back(conn);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn test_pool_creation() {
		let config = PoolConfig::default();
		let pool = ConnectionPool::new("https://testnet.neo.org:443".to_string(), config);

		let stats = pool.get_stats().await;
		assert_eq!(stats.total_connections_created, 0);
		assert_eq!(stats.current_active_connections, 0);
	}

	#[tokio::test]
	async fn test_pool_stats() {
		let config = PoolConfig { max_connections: 2, ..Default::default() };
		let pool = ConnectionPool::new("https://testnet.neo.org:443".to_string(), config);

		// Execute a simple operation
		let _result = pool.execute(|_client| Box::pin(async move { Ok(()) })).await;

		// Check that stats were updated
		let stats = pool.get_stats().await;
		assert!(stats.total_requests > 0);
	}

	#[tokio::test]
	async fn test_pool_tracks_active_and_idle_connections_on_failure_and_reuse() {
		let config = PoolConfig {
			max_connections: 2,
			max_retries: 1,
			retry_delay: Duration::from_millis(1),
			..Default::default()
		};
		let pool = ConnectionPool::new("https://testnet.neo.org:443".to_string(), config);

		assert!(pool.execute(|_client| Box::pin(async move { Ok(()) })).await.is_ok());
		assert!(pool.execute(|_client| Box::pin(async move { Ok(()) })).await.is_ok());

		let stats = pool.get_stats().await;
		assert_eq!(stats.current_active_connections, 0);
		assert_eq!(stats.current_idle_connections, 1);
		assert_eq!(stats.total_connections_created, 1);

		let err = pool
			.execute(|_client| {
				Box::pin(async move {
					Err::<(), Neo3Error>(Neo3Error::Network(
						crate::neo_error::NetworkError::Timeout,
					))
				})
			})
			.await;
		assert!(err.is_err());

		let stats = pool.get_stats().await;
		assert_eq!(stats.current_active_connections, 0);
		assert_eq!(stats.failed_requests, 1);
		assert_eq!(stats.retried_requests, 1);
		assert_eq!(stats.total_requests, 3);
	}

	#[tokio::test]
	async fn cancellation_releases_active_connection() {
		let config = PoolConfig { max_connections: 1, ..Default::default() };
		let pool = ConnectionPool::new("http://localhost".into(), config);
		let mut pending = Box::pin(pool.execute::<_, ()>(|_| Box::pin(std::future::pending())));
		assert!(futures_util::poll!(&mut pending).is_pending());
		assert_eq!(pool.get_stats().await.current_active_connections, 1);
		drop(pending);
		assert_eq!(pool.get_stats().await.current_active_connections, 0);
		pool.execute(|_| Box::pin(async { Ok(()) })).await.unwrap();
		assert_eq!(pool.get_stats().await.current_idle_connections, 1);
	}

	#[tokio::test]
	async fn retry_sleep_does_not_block_another_request() {
		let config = PoolConfig {
			max_connections: 1,
			max_retries: 1,
			retry_delay: Duration::from_secs(30),
			..Default::default()
		};
		let pool = ConnectionPool::new("http://localhost".into(), config);
		let mut retrying = Box::pin(pool.execute(|_| {
			Box::pin(async {
				Err::<(), _>(Neo3Error::Network(crate::neo_error::NetworkError::Timeout))
			})
		}));
		assert!(futures_util::poll!(&mut retrying).is_pending());
		let second = pool.execute(|_| Box::pin(async { Ok(()) }));
		assert!(matches!(futures_util::poll!(Box::pin(second)), std::task::Poll::Ready(Ok(()))));
	}

	#[tokio::test]
	async fn close_interrupts_retry_backoff_and_maintenance() {
		let pool = ConnectionPool::new(
			"http://localhost".into(),
			PoolConfig {
				min_idle: 0,
				max_retries: 2,
				retry_delay: Duration::from_secs(60),
				..Default::default()
			},
		);
		let maintenance = pool.start_maintenance_task();
		tokio::task::yield_now().await;
		let mut request = Box::pin(pool.execute(|_| {
			Box::pin(async { Err::<(), _>(Neo3Error::Network(NetworkError::Timeout)) })
		}));
		assert!(futures_util::poll!(&mut request).is_pending());
		pool.close().await;
		let result = futures_util::poll!(&mut request);
		assert!(matches!(
			result,
			std::task::Poll::Ready(Err(Neo3Error::Network(NetworkError::PoolClosed)))
		));
		assert!(!NetworkError::PoolClosed.is_retryable());
		tokio::time::timeout(Duration::from_secs(2), maintenance)
			.await
			.unwrap()
			.unwrap();
		let stats = pool.get_stats().await;
		assert_eq!(stats.retried_requests, 0);
		assert_eq!(stats.failed_requests, 1);
	}

	#[tokio::test]
	async fn creation_failure_is_counted() {
		let pool = ConnectionPool::new("invalid endpoint".into(), PoolConfig::default());
		assert!(pool.execute(|_| Box::pin(async { Ok(()) })).await.is_err());
		let stats = pool.get_stats().await;
		assert_eq!(stats.total_requests, 1);
		assert_eq!(stats.failed_requests, 1);
		assert_eq!(stats.current_active_connections, 0);
	}

	#[tokio::test]
	async fn invalid_request_does_not_retry_or_discard_connection() {
		let pool = ConnectionPool::new(
			"http://localhost".into(),
			PoolConfig { retry_delay: Duration::ZERO, ..Default::default() },
		);
		let result = pool
			.execute(|_| {
				Box::pin(async { Err::<(), _>(Neo3Error::Config("invalid input".into())) })
			})
			.await;
		assert!(result.is_err());
		let stats = pool.get_stats().await;
		assert_eq!(stats.failed_requests, 1);
		assert_eq!(stats.retried_requests, 0);
		assert_eq!(stats.current_idle_connections, 1);
	}

	#[tokio::test]
	async fn maintenance_respects_capacity_and_close() {
		let pool = ConnectionPool::new(
			"http://localhost".into(),
			PoolConfig { max_connections: 1, min_idle: 4, ..Default::default() },
		);
		pool.inner.replenish();
		assert_eq!(pool.get_stats().await.current_idle_connections, 1);
		let (tx, rx) = tokio::sync::oneshot::channel::<()>();
		let rx = Mutex::new(Some(rx));
		let mut active = Box::pin(pool.execute(|_| {
			let rx = rx.lock().unwrap().take().unwrap();
			Box::pin(async move {
				rx.await.unwrap();
				Ok(())
			})
		}));
		assert!(futures_util::poll!(&mut active).is_pending());
		pool.inner.replenish();
		assert_eq!(pool.get_stats().await.current_idle_connections, 0);
		let mut queued = Box::pin(pool.execute(|_| Box::pin(async { Ok(()) })));
		assert!(futures_util::poll!(&mut queued).is_pending());
		pool.close().await;
		assert!(queued.await.is_err());
		tx.send(()).unwrap();
		active.await.unwrap();
		let stats = pool.get_stats().await;
		assert_eq!(stats.current_active_connections, 0);
		assert_eq!(stats.current_idle_connections, 0);
		assert_eq!(stats.total_connections_created, 1);
	}

	#[tokio::test]
	async fn zero_capacity_fails_immediately() {
		let pool = ConnectionPool::new(
			"http://localhost".into(),
			PoolConfig { max_connections: 0, ..Default::default() },
		);
		let call = pool.execute(|_| Box::pin(async { Ok(()) }));
		assert!(matches!(
			futures_util::poll!(Box::pin(call)),
			std::task::Poll::Ready(Err(Neo3Error::Config(_)))
		));
	}
}
