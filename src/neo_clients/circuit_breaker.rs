#![allow(deprecated)]
use crate::neo_error::{Neo3Error, Neo3Result};
use std::{
	sync::{Mutex, MutexGuard},
	time::{Duration, Instant},
};

/// Circuit breaker states
#[derive(Debug, Clone, PartialEq, Default)]
pub enum CircuitState {
	/// Circuit is closed, requests flow normally
	#[default]
	Closed,
	/// Circuit is open, requests are rejected immediately
	Open,
	/// Circuit is half-open, testing if service has recovered
	HalfOpen,
}

/// Circuit breaker configuration
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CircuitBreakerConfig {
	/// Number of failures before opening the circuit
	pub failure_threshold: u32,
	/// Time to wait before transitioning from Open to HalfOpen
	pub timeout: Duration,
	/// Number of successful requests needed to close the circuit from HalfOpen
	pub success_threshold: u32,
	/// Time window for counting failures
	pub failure_window: Duration,
	/// Maximum number of simultaneous recovery probes. Zero disables automatic recovery.
	pub half_open_max_requests: u32,
}

impl CircuitBreakerConfig {
	/// Creates a new builder for the configuration
	#[must_use]
	pub fn builder() -> CircuitBreakerConfigBuilder {
		CircuitBreakerConfigBuilder::default()
	}
}

/// Builder for `CircuitBreakerConfig`
#[derive(Debug, Default, Clone)]
pub struct CircuitBreakerConfigBuilder {
	failure_threshold: Option<u32>,
	timeout: Option<Duration>,
	success_threshold: Option<u32>,
	failure_window: Option<Duration>,
	half_open_max_requests: Option<u32>,
}

impl CircuitBreakerConfigBuilder {
	/// Sets the failure threshold
	#[must_use]
	pub fn failure_threshold(mut self, val: u32) -> Self {
		self.failure_threshold = Some(val);
		self
	}

	/// Sets the timeout
	#[must_use]
	pub fn timeout(mut self, val: Duration) -> Self {
		self.timeout = Some(val);
		self
	}

	/// Sets the success threshold
	#[must_use]
	pub fn success_threshold(mut self, val: u32) -> Self {
		self.success_threshold = Some(val);
		self
	}

	/// Sets the failure window
	#[must_use]
	pub fn failure_window(mut self, val: Duration) -> Self {
		self.failure_window = Some(val);
		self
	}

	/// Sets the maximum number of requests allowed in HalfOpen state
	#[must_use]
	pub fn half_open_max_requests(mut self, val: u32) -> Self {
		self.half_open_max_requests = Some(val);
		self
	}

	/// Builds the `CircuitBreakerConfig`
	pub fn build(self) -> CircuitBreakerConfig {
		let default = CircuitBreakerConfig::default();
		CircuitBreakerConfig {
			failure_threshold: self.failure_threshold.unwrap_or(default.failure_threshold),
			timeout: self.timeout.unwrap_or(default.timeout),
			success_threshold: self.success_threshold.unwrap_or(default.success_threshold),
			failure_window: self.failure_window.unwrap_or(default.failure_window),
			half_open_max_requests: self
				.half_open_max_requests
				.unwrap_or(default.half_open_max_requests),
		}
	}
}

impl Default for CircuitBreakerConfig {
	fn default() -> Self {
		Self {
			failure_threshold: 5,
			timeout: Duration::from_secs(60),
			success_threshold: 3,
			failure_window: Duration::from_secs(60),
			half_open_max_requests: 3,
		}
	}
}

/// Circuit breaker statistics
#[derive(Debug, Default, Clone)]
pub struct CircuitBreakerStats {
	/// Total number of requests seen by the breaker
	pub total_requests: u64,
	/// Number of requests that completed successfully
	pub successful_requests: u64,
	/// Number of requests that failed
	pub failed_requests: u64,
	/// Number of requests rejected due to an open circuit
	pub rejected_requests: u64,
	/// Number of state transitions performed
	pub state_transitions: u64,
	/// Current state of the circuit
	pub current_state: CircuitState,
	/// Timestamp of the most recent failure
	pub last_failure_time: Option<Instant>,
	/// Timestamp of the most recent success
	pub last_success_time: Option<Instant>,
}

/// Circuit breaker implementation for protecting against cascading failures
pub struct CircuitBreaker {
	config: CircuitBreakerConfig,
	// All updates are synchronous and short. Never hold this lock across user code or I/O.
	inner: Mutex<BreakerState>,
}

#[derive(Default)]
struct BreakerState {
	stats: CircuitBreakerStats,
	failures: u32,
	successes: u32,
	probes: u32,
	opened_at: Option<Instant>,
	generation: u64,
	reset_id: u64,
}

impl BreakerState {
	fn transition(&mut self, next: CircuitState) {
		if self.stats.current_state != next {
			self.stats.state_transitions += 1;
			self.stats.current_state = next;
			self.generation = self.generation.wrapping_add(1);
			self.probes = 0;
			self.failures = 0;
			self.successes = 0;
		}
	}

	fn open(&mut self, now: Instant) {
		self.opened_at = Some(now);
		self.transition(CircuitState::Open);
	}
}

// An old request may finish after a reset or even during another half-open period.
// Only a probe from the current generation may return a slot to that generation.
struct Admission<'a> {
	breaker: &'a CircuitBreaker,
	generation: u64,
	reset_id: u64,
	probe: bool,
}

impl Drop for Admission<'_> {
	fn drop(&mut self) {
		if self.probe {
			let mut inner = self.breaker.lock();
			if inner.generation == self.generation {
				inner.probes -= 1;
			}
		}
	}
}

impl CircuitBreaker {
	/// Create a new circuit breaker with the given configuration
	pub fn new(config: CircuitBreakerConfig) -> Self {
		Self { config, inner: Mutex::default() }
	}

	fn lock(&self) -> MutexGuard<'_, BreakerState> {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn admit(&self) -> Option<Admission<'_>> {
		let mut inner = self.lock();
		inner.stats.total_requests += 1;
		if inner.stats.current_state == CircuitState::Open {
			if self.config.half_open_max_requests == 0
				|| !inner.opened_at.is_some_and(|at| at.elapsed() >= self.config.timeout)
			{
				inner.stats.rejected_requests += 1;
				return None;
			}
			inner.transition(CircuitState::HalfOpen);
		}
		let probe = inner.stats.current_state == CircuitState::HalfOpen;
		if probe {
			if inner.probes >= self.config.half_open_max_requests {
				inner.stats.rejected_requests += 1;
				return None;
			}
			inner.probes += 1;
		}
		Some(Admission {
			breaker: self,
			generation: inner.generation,
			reset_id: inner.reset_id,
			probe,
		})
	}

	/// Execute a request through the circuit breaker
	pub async fn call<F, T>(&self, operation: F) -> Neo3Result<T>
	where
		F: std::future::Future<Output = Neo3Result<T>>,
	{
		self.call_if_allowed(operation, |_| true)
			.await
			.unwrap_or(Err(Neo3Error::Network(crate::neo_error::NetworkError::RateLimitExceeded)))
	}

	// Separate rejection from an operation that returned its own rate limit error.
	pub(super) async fn call_if_allowed<F, T>(
		&self,
		operation: F,
		counts_as_failure: impl FnOnce(&Neo3Error) -> bool,
	) -> Option<Neo3Result<T>>
	where
		F: std::future::Future<Output = Neo3Result<T>>,
	{
		let admission = self.admit()?;
		let result = operation.await;
		self.finish(admission, !result.as_ref().is_err_and(counts_as_failure));
		Some(result)
	}

	fn finish(&self, mut admission: Admission<'_>, success: bool) {
		let mut inner = self.lock();
		if inner.reset_id != admission.reset_id {
			return;
		}

		let now = Instant::now();
		let previous_failure = inner.stats.last_failure_time;
		if success {
			inner.stats.successful_requests += 1;
			inner.stats.last_success_time = Some(now);
		} else {
			inner.stats.failed_requests += 1;
			inner.stats.last_failure_time = Some(now);
		}
		if inner.generation != admission.generation {
			return;
		}

		if admission.probe {
			inner.probes -= 1;
			admission.probe = false;
			if !success {
				inner.open(now);
			} else {
				inner.successes += 1;
				if inner.successes >= self.config.success_threshold {
					inner.transition(CircuitState::Closed);
				}
			}
		} else if success {
			inner.failures = 0;
		} else {
			if previous_failure
				.is_some_and(|at| now.duration_since(at) > self.config.failure_window)
			{
				inner.failures = 0;
			}
			inner.failures += 1;
			if inner.failures >= self.config.failure_threshold {
				inner.open(now);
			}
		}
	}

	/// Get current circuit breaker state
	pub async fn get_state(&self) -> CircuitState {
		self.lock().stats.current_state.clone()
	}

	/// Get circuit breaker statistics
	pub async fn get_stats(&self) -> CircuitBreakerStats {
		self.lock().stats.clone()
	}

	/// Clear counters and close the breaker. Pending calls cannot change the reset state.
	pub async fn reset(&self) {
		let mut inner = self.lock();
		*inner = BreakerState {
			reset_id: inner.reset_id.wrapping_add(1),
			generation: inner.generation.wrapping_add(1),
			..Default::default()
		};
	}

	/// Force the circuit breaker to open state
	pub async fn force_open(&self) {
		let mut inner = self.lock();
		let now = Instant::now();
		inner.stats.last_failure_time = Some(now);
		inner.open(now);
	}

	/// Get failure rate (failures / total requests)
	pub async fn get_failure_rate(&self) -> f64 {
		let inner = self.lock();
		let stats = &inner.stats;
		stats.failed_requests as f64 / stats.total_requests.max(1) as f64
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::time::{Duration, sleep};

	#[tokio::test]
	async fn test_circuit_breaker_closed_state() {
		let config = CircuitBreakerConfig { failure_threshold: 3, ..Default::default() };
		let cb = CircuitBreaker::new(config);

		// Successful requests should keep circuit closed
		for _ in 0..5 {
			let result = cb.call(async { Ok::<(), Neo3Error>(()) }).await;
			assert!(result.is_ok());
		}

		assert_eq!(cb.get_state().await, CircuitState::Closed);
	}

	#[tokio::test]
	async fn test_circuit_breaker_opens_on_failures() {
		let config = CircuitBreakerConfig { failure_threshold: 3, ..Default::default() };
		let cb = CircuitBreaker::new(config);

		// Generate failures to open circuit
		for _ in 0..3 {
			let result = cb
				.call(async {
					Err::<(), Neo3Error>(Neo3Error::Network(
						crate::neo_error::NetworkError::ConnectionFailed("test".to_string()),
					))
				})
				.await;
			assert!(result.is_err());
		}

		assert_eq!(cb.get_state().await, CircuitState::Open);
	}

	#[tokio::test]
	async fn test_circuit_breaker_half_open_transition() {
		let config = CircuitBreakerConfig {
			failure_threshold: 2,
			timeout: Duration::from_millis(100),
			..Default::default()
		};
		let cb = CircuitBreaker::new(config);

		// Open the circuit
		for _ in 0..2 {
			let _ = cb
				.call(async {
					Err::<(), Neo3Error>(Neo3Error::Network(
						crate::neo_error::NetworkError::ConnectionFailed("test".to_string()),
					))
				})
				.await;
		}
		assert_eq!(cb.get_state().await, CircuitState::Open);

		// Wait for timeout
		sleep(Duration::from_millis(150)).await;

		// Next request should transition to half-open
		let result = cb.call(async { Ok::<(), Neo3Error>(()) }).await;
		assert!(result.is_ok());
		assert_eq!(cb.get_state().await, CircuitState::HalfOpen);
	}

	#[tokio::test]
	async fn test_circuit_breaker_stats() {
		let cb = CircuitBreaker::new(CircuitBreakerConfig::default());

		// Make some requests
		let _ = cb.call(async { Ok::<(), Neo3Error>(()) }).await;
		let _ = cb
			.call(async {
				Err::<(), Neo3Error>(Neo3Error::Network(
					crate::neo_error::NetworkError::ConnectionFailed("test".to_string()),
				))
			})
			.await;

		let stats = cb.get_stats().await;
		assert_eq!(stats.total_requests, 2);
		assert_eq!(stats.successful_requests, 1);
		assert_eq!(stats.failed_requests, 1);
	}

	#[tokio::test]
	async fn test_circuit_breaker_failure_window_resets_stale_failures() {
		let config = CircuitBreakerConfig {
			failure_threshold: 2,
			failure_window: Duration::from_millis(40),
			..Default::default()
		};
		let cb = CircuitBreaker::new(config);

		let err = || async {
			Err::<(), Neo3Error>(Neo3Error::Network(
				crate::neo_error::NetworkError::ConnectionFailed("test".to_string()),
			))
		};
		assert!(cb.call(err()).await.is_err());
		sleep(Duration::from_millis(70)).await;
		assert!(cb.call(err()).await.is_err());
		assert_eq!(cb.get_state().await, CircuitState::Closed);
	}

	#[tokio::test]
	async fn test_circuit_breaker_force_open_recovers_after_timeout() {
		let config =
			CircuitBreakerConfig { timeout: Duration::from_millis(40), ..Default::default() };
		let cb = CircuitBreaker::new(config);

		cb.force_open().await;
		assert_eq!(cb.get_state().await, CircuitState::Open);

		sleep(Duration::from_millis(70)).await;
		assert!(cb.call(async { Ok::<(), Neo3Error>(()) }).await.is_ok());
		assert_eq!(cb.get_state().await, CircuitState::HalfOpen);
	}

	#[tokio::test]
	async fn reset_clears_failures_while_closed() {
		let cb = CircuitBreaker::new(CircuitBreakerConfig {
			failure_threshold: 2,
			..Default::default()
		});
		let fail =
			|| async { Err::<(), _>(Neo3Error::Network(crate::neo_error::NetworkError::Timeout)) };
		cb.call(fail()).await.unwrap_err();
		cb.reset().await;
		cb.call(fail()).await.unwrap_err();
		assert_eq!(cb.get_state().await, CircuitState::Closed);
		assert_eq!(cb.get_stats().await.failed_requests, 1);
	}

	#[tokio::test]
	async fn late_success_does_not_undo_force_open() {
		let cb = CircuitBreaker::new(CircuitBreakerConfig::default());
		cb.call(async {
			cb.force_open().await;
			Ok(())
		})
		.await
		.unwrap();
		assert_eq!(cb.get_state().await, CircuitState::Open);
		assert_eq!(cb.get_stats().await.successful_requests, 1);
	}

	#[tokio::test]
	async fn stale_probe_cannot_release_a_new_probe_slot() {
		let cb = CircuitBreaker::new(CircuitBreakerConfig {
			timeout: Duration::ZERO,
			half_open_max_requests: 1,
			..Default::default()
		});
		cb.force_open().await;
		let mut old = Box::pin(cb.call(std::future::pending::<Neo3Result<()>>()));
		assert!(futures_util::poll!(&mut old).is_pending());
		cb.force_open().await;
		let mut new = Box::pin(cb.call(std::future::pending::<Neo3Result<()>>()));
		assert!(futures_util::poll!(&mut new).is_pending());
		drop(old);
		assert!(cb.call(async { Ok(()) }).await.is_err());
		drop(new);
		assert!(cb.call(async { Ok(()) }).await.is_ok());
	}

	#[tokio::test]
	async fn reset_ignores_completions_from_previous_calls() {
		let cb = CircuitBreaker::new(CircuitBreakerConfig::default());
		cb.call(async {
			cb.reset().await;
			Ok(())
		})
		.await
		.unwrap();
		let stats = cb.get_stats().await;
		assert_eq!(stats.total_requests, 0);
		assert_eq!(stats.successful_requests, 0);
		assert_eq!(stats.last_success_time, None);
	}
}
