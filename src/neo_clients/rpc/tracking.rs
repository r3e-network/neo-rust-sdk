use super::RpcClient;
use crate::{
	neo_builder::TransactionError,
	neo_clients::{APITrait, JsonRpcProvider, ProviderError},
};
use primitive_types::H256;
use std::{future::Future, time::Duration};
use tokio::time::{Instant, sleep, timeout};

/// A single budget covers requests, provider backoff and idle polling.
struct TrackingBudget {
	hash: H256,
	start: Instant,
	limit: Duration,
	interval: Duration,
}

impl TrackingBudget {
	fn new(hash: H256, limit: Duration, interval: Duration) -> Self {
		Self { hash, start: Instant::now(), limit, interval }
	}

	fn expired(&self) -> TransactionError {
		TransactionError::TrackingTimeout { hash: self.hash, timeout: self.limit }
	}

	fn remaining(&self) -> Result<Duration, TransactionError> {
		self.limit
			.checked_sub(self.start.elapsed())
			.filter(|d| !d.is_zero())
			.ok_or_else(|| self.expired())
	}

	async fn pause(&self, hint: Option<Duration>) -> Result<(), TransactionError> {
		let delay = hint.filter(|d| !d.is_zero()).unwrap_or(self.interval);
		sleep(delay.min(self.remaining()?)).await;
		Ok(())
	}

	async fn request<T, F>(&self, mut operation: impl FnMut() -> F) -> Result<T, TransactionError>
	where
		F: Future<Output = Result<T, ProviderError>>,
	{
		loop {
			let response =
				timeout(self.remaining()?, operation()).await.map_err(|_| self.expired())?;
			match response {
				Ok(value) => return Ok(value),
				Err(error) if error.is_retryable() => self.pause(error.retry_after()).await?,
				Err(error) => return Err(error.into()),
			}
		}
	}
}

impl<P: JsonRpcProvider> RpcClient<P> {
	/// Wait for a nonempty application log matching the transaction ID.
	///
	/// The log can contain a fault or a rejected transfer. Check the stack and
	/// VM state, or use [crate::neo_protocol::ApplicationLog::require_transfer_success]
	/// for a single transfer. The timeout covers all RPCs and polling delays.
	/// Requires a node that supports `getapplicationlog`.
	pub async fn wait_for_transaction_log(
		&self,
		hash: H256,
		timeout: Duration,
	) -> Result<crate::neo_protocol::ApplicationLog, TransactionError> {
		let budget = TrackingBudget::new(hash, timeout, self.tracking_interval());
		loop {
			match budget.request(|| self.get_application_log(hash)).await {
				Ok(log) if log.executions.is_empty() => budget.pause(None).await?,
				Ok(log) => return Ok(log),
				Err(TransactionError::ProviderError(err)) if err.is_unknown_transaction() => {
					budget.pause(err.retry_after()).await?;
				},
				Err(err) => return Err(err),
			}
		}
	}

	/// Wait for a transaction by hash and return its verified block index.
	///
	/// Polls `gettransactionheight`, then checks that the reported block contains
	/// the requested ID. This works without a local transaction or the ApplicationLogs
	/// plugin. Inclusion does not imply successful contract execution.
	///
	/// The timeout covers all requests and delays. A timeout leaves the outcome
	/// unknown. You can resume by querying the same hash again.
	pub async fn wait_for_transaction_inclusion(
		&self,
		hash: H256,
		timeout: Duration,
	) -> Result<u32, TransactionError> {
		let budget = TrackingBudget::new(hash, timeout, self.tracking_interval());
		let index = loop {
			match budget.request(|| self.get_transaction_height(hash)).await {
				Ok(height) => break height,
				Err(TransactionError::ProviderError(err)) if err.is_unknown_transaction() => {
					budget.pause(err.retry_after()).await?;
				},
				Err(err) => return Err(err),
			}
		};
		let hashes = budget.request(|| self.get_block_transaction_hashes(index)).await?;
		if !hashes.contains(&hash) {
			return Err(ProviderError::ParseError(format!(
				"Node reported transaction {hash:#x} at block {index}, but it is absent from that block"
			))
			.into());
		}
		Ok(index)
	}

	// Leave room for slower private chains and explicit polling intervals.
	pub(crate) fn tracking_idle_timeout(&self) -> Duration {
		Duration::from_secs(60)
			.max(Duration::from_millis(u64::from(self.block_interval())).saturating_mul(2))
			.max(self.tracking_interval().saturating_mul(2))
	}

	pub(crate) async fn track_blocks(
		&self,
		hash: H256,
		first: u32,
		max_blocks: std::num::NonZeroU32,
		valid_until_block: u32,
		timeout: Option<Duration>,
	) -> Result<u32, TransactionError> {
		let mut budget = TrackingBudget::new(
			hash,
			timeout.unwrap_or_else(|| self.tracking_idle_timeout()),
			self.tracking_interval(),
		);
		let last = first.saturating_add(max_blocks.get() - 1).min(valid_until_block);
		let mut next = first;
		while next <= last {
			let count = budget.request(|| self.get_block_count()).await?;
			if count == 0 {
				return Err(TransactionError::InvalidBlock);
			}
			while next < count && next <= last {
				let hashes = budget.request(|| self.get_block_transaction_hashes(next)).await?;
				if hashes.contains(&hash) {
					return Ok(next);
				}
				next += 1;
				// Only a fully checked block counts as progress. Explicit deadlines
				// never reset, even when the tip keeps advancing.
				if timeout.is_none() {
					budget.start = Instant::now();
				}
			}
			if next <= last {
				budget.pause(None).await?;
			}
		}
		if last == valid_until_block {
			Err(TransactionError::TransactionExpired { hash, valid_until_block })
		} else {
			Err(TransactionError::NotIncluded { hash, first_block: first, last_block: last })
		}
	}
}
