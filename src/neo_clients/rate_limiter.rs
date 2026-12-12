#![allow(dead_code)]
#![allow(deprecated)]

use crate::neo_error::{Neo3Error, NetworkError};
#[cfg(test)]
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};
use tokio::time::sleep;

/// Rate limiter for RPC calls to prevent overwhelming the network
pub struct RateLimiter {
	/// Maximum requests per window
	max_requests: u32,
	/// Time window for rate limiting
	window: Duration,
	/// Semaphore for concurrent request limiting
	semaphore: Semaphore,
	/// Token bucket for rate limiting
	bucket: Mutex<TokenBucket>,
}

/// Token bucket implementation for rate limiting
struct TokenBucket {
	/// Maximum number of tokens
	capacity: u32,
	/// Current number of tokens
	tokens: f64,
	/// Last refill time
	last_refill: Instant,
	/// Refill rate (tokens per second)
	refill_rate: f64,
}

impl TokenBucket {
	fn refill(&mut self) {
		let now = Instant::now();
		let elapsed = now.duration_since(self.last_refill).as_secs_f64();
		self.tokens = (self.tokens + elapsed * self.refill_rate).min(self.capacity as f64);
		self.last_refill = now;
	}

	fn take(&mut self) -> bool {
		self.refill();
		if self.tokens < 1.0 {
			return false;
		}
		self.tokens -= 1.0;
		true
	}
}

impl RateLimiter {
	/// Create a new rate limiter
	///
	/// # Arguments
	/// * `max_requests` - Maximum requests per window
	/// * `window` - Time window for rate limiting
	/// * `max_concurrent` - Maximum concurrent requests, capped at the semaphore limit.
	///   Setting either limit to zero rejects requests immediately.
	pub fn new(max_requests: u32, window: Duration, max_concurrent: usize) -> Self {
		let effective_window = window.max(Duration::from_nanos(1));
		let refill_rate = max_requests as f64 / effective_window.as_secs_f64();
		let semaphore = Semaphore::new(max_concurrent.min(Semaphore::MAX_PERMITS));
		if max_requests == 0 || max_concurrent == 0 {
			semaphore.close();
		}

		Self {
			max_requests,
			window,
			semaphore,
			bucket: Mutex::new(TokenBucket {
				capacity: max_requests,
				tokens: max_requests as f64,
				last_refill: Instant::now(),
				refill_rate,
			}),
		}
	}

	/// Acquire a permit to make a request
	///
	/// This will wait if rate limit is exceeded
	pub async fn acquire(&self) -> Result<RateLimitPermit<'_>, Neo3Error> {
		loop {
			// Consume a token only when we can start work. A cancelled waiter
			// must not spend tokens, or reserve one across a long queue delay.
			let permit = self
				.semaphore
				.acquire()
				.await
				.map_err(|_| Neo3Error::Network(NetworkError::RateLimitExceeded))?;
			let wait = {
				let mut bucket = self.bucket.lock().await;
				if bucket.take() {
					return Ok(RateLimitPermit { _semaphore: permit });
				}
				let seconds = (1.0 - bucket.tokens) / bucket.refill_rate;
				Duration::try_from_secs_f64(seconds.max(0.001)).unwrap_or(Duration::MAX)
			};
			drop(permit);
			sleep(wait).await;
		}
	}

	/// Try to acquire a permit without waiting for a token or concurrency slot.
	pub async fn try_acquire(&self) -> Result<RateLimitPermit<'_>, Neo3Error> {
		let permit = self
			.semaphore
			.try_acquire()
			.map_err(|_| Neo3Error::Network(NetworkError::RateLimitExceeded))?;
		if self.bucket.lock().await.take() {
			Ok(RateLimitPermit { _semaphore: permit })
		} else {
			Err(Neo3Error::Network(NetworkError::RateLimitExceeded))
		}
	}

	/// Get current available tokens
	pub async fn available_tokens(&self) -> f64 {
		let mut bucket = self.bucket.lock().await;
		bucket.refill();
		bucket.tokens
	}

	/// Reset the rate limiter
	pub async fn reset(&self) {
		let mut bucket = self.bucket.lock().await;
		bucket.tokens = bucket.capacity as f64;
		bucket.last_refill = Instant::now();
	}
}

/// Permit for rate-limited operation
pub struct RateLimitPermit<'a> {
	_semaphore: tokio::sync::SemaphorePermit<'a>,
}

/// Builder for configuring rate limiter
pub struct RateLimiterBuilder {
	max_requests: u32,
	window: Duration,
	max_concurrent: usize,
}

impl RateLimiterBuilder {
	/// Create a new builder with defaults
	pub fn new() -> Self {
		Self { max_requests: 100, window: Duration::from_secs(1), max_concurrent: 10 }
	}

	/// Set maximum requests per window
	#[must_use]
	pub fn max_requests(mut self, max: u32) -> Self {
		self.max_requests = max;
		self
	}

	/// Set time window
	#[must_use]
	pub fn window(mut self, window: Duration) -> Self {
		self.window = window;
		self
	}

	/// Set maximum concurrent requests
	#[must_use]
	pub fn max_concurrent(mut self, max: usize) -> Self {
		self.max_concurrent = max;
		self
	}

	/// Build the rate limiter
	pub fn build(self) -> RateLimiter {
		RateLimiter::new(self.max_requests, self.window, self.max_concurrent)
	}
}

impl Default for RateLimiterBuilder {
	fn default() -> Self {
		Self::new()
	}
}

/// Rate limiter presets for common scenarios
pub struct RateLimiterPresets;

impl RateLimiterPresets {
	/// Conservative rate limiting for public APIs
	pub fn conservative() -> RateLimiter {
		RateLimiterBuilder::new()
			.max_requests(10)
			.window(Duration::from_secs(1))
			.max_concurrent(5)
			.build()
	}

	/// Standard rate limiting for authenticated APIs
	pub fn standard() -> RateLimiter {
		RateLimiterBuilder::new()
			.max_requests(100)
			.window(Duration::from_secs(1))
			.max_concurrent(20)
			.build()
	}

	/// Aggressive rate limiting for internal APIs
	pub fn aggressive() -> RateLimiter {
		RateLimiterBuilder::new()
			.max_requests(1000)
			.window(Duration::from_secs(1))
			.max_concurrent(100)
			.build()
	}

	/// Custom rate limiting for specific needs
	pub fn custom(requests_per_second: u32, max_concurrent: usize) -> RateLimiter {
		RateLimiterBuilder::new()
			.max_requests(requests_per_second)
			.window(Duration::from_secs(1))
			.max_concurrent(max_concurrent)
			.build()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn test_rate_limiter_basic() {
		let limiter = RateLimiter::new(5, Duration::from_secs(1), 2);

		// Should allow 5 requests
		for _ in 0..5 {
			assert!(limiter.try_acquire().await.is_ok());
		}

		// 6th request should fail
		assert!(limiter.try_acquire().await.is_err());
	}

	#[tokio::test]
	async fn test_rate_limiter_refill() {
		let limiter = RateLimiter::new(2, Duration::from_secs(1), 10);

		// Use all tokens
		assert!(limiter.try_acquire().await.is_ok());
		assert!(limiter.try_acquire().await.is_ok());
		assert!(limiter.try_acquire().await.is_err());

		// Wait for refill
		sleep(Duration::from_millis(600)).await;

		// Should have ~1 token refilled
		assert!(limiter.try_acquire().await.is_ok());
	}

	#[tokio::test]
	async fn test_concurrent_limiting() {
		let limiter = Arc::new(RateLimiter::new(100, Duration::from_secs(1), 2));

		// Start 3 concurrent tasks
		let mut handles = vec![];
		for _ in 0..3 {
			let limiter = limiter.clone();
			handles.push(tokio::spawn(async move {
				// Acquire and immediately drop permit
				limiter.acquire().await.is_ok()
			}));
		}

		// Wait for all tasks to complete
		let results = futures_util::future::join_all(handles).await;
		// All tasks should complete successfully, with at most 2 running concurrently
		assert!(results.into_iter().all(|r| r.unwrap_or(false)));

		// Tokens should have been consumed
		let tokens = limiter.available_tokens().await;
		assert!(tokens < 100.0); // Some tokens consumed
	}

	#[test]
	fn test_builder() {
		let limiter = RateLimiterBuilder::new()
			.max_requests(50)
			.window(Duration::from_secs(2))
			.max_concurrent(15)
			.build();

		assert_eq!(limiter.max_requests, 50);
		assert_eq!(limiter.window, Duration::from_secs(2));
	}

	#[tokio::test]
	async fn test_rate_limiter_zero_requests_returns_error() {
		let limiter = RateLimiter::new(0, Duration::from_secs(1), 1);
		assert!(limiter.acquire().await.is_err());
		assert!(limiter.try_acquire().await.is_err());
	}

	#[tokio::test]
	async fn test_rate_limiter_zero_window_does_not_panic() {
		let limiter = RateLimiter::new(5, Duration::ZERO, 2);
		assert!(limiter.try_acquire().await.is_ok());
	}

	#[tokio::test]
	async fn cancelled_waiter_does_not_spend_a_token() {
		let limiter = RateLimiter::new(2, Duration::from_secs(3600), 1);
		let first = limiter.acquire().await.unwrap();
		let mut queued = Box::pin(limiter.acquire());
		assert!(futures_util::poll!(&mut queued).is_pending());
		drop(queued);
		drop(first);
		assert!(limiter.try_acquire().await.is_ok());
	}

	#[tokio::test]
	async fn concurrency_limits_handle_extremes() {
		let disabled = RateLimiter::new(1, Duration::from_secs(1), 0);
		assert!(matches!(
			futures_util::poll!(Box::pin(disabled.acquire())),
			std::task::Poll::Ready(Err(_))
		));
		assert!(disabled.try_acquire().await.is_err());
		let large = RateLimiter::new(1, Duration::MAX, usize::MAX);
		drop(large.acquire().await.unwrap());
		assert!(futures_util::poll!(Box::pin(large.acquire())).is_pending());
	}
}
