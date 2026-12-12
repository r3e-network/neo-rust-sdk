use std::fmt::Debug;

use crate::neo_clients::ProviderError;
use async_trait::async_trait;
use auto_impl::auto_impl;
use serde::{Serialize, de::DeserializeOwned};

/// Maximum number of requests in one HTTP batch, matching NeoGo's limit.
pub const MAX_RPC_BATCH_SIZE: usize = 100;

/// One result per call, in the same order as the requests.
pub type BatchResults<R> = Vec<Result<R, ProviderError>>;

pub(crate) fn check_batch_size(count: usize) -> Result<(), ProviderError> {
	if count > MAX_RPC_BATCH_SIZE {
		return Err(ProviderError::ParseError(format!(
			"RPC batch contains {count} calls, maximum is {MAX_RPC_BATCH_SIZE}"
		)));
	}
	Ok(())
}

pub(crate) fn check_batch<T>(calls: &[(&str, T)]) -> Result<(), ProviderError> {
	check_batch_size(calls.len())?;
	if calls.iter().any(|(method, _)| method.trim().is_empty()) {
		return Err(ProviderError::ParseError("Empty RPC method in batch".into()));
	}
	Ok(())
}

#[cfg_attr(target_arch = "wasm32", async_trait(? Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[auto_impl(&, Box, Arc)]
/// Trait which must be implemented by data transports to be used with the Neo
/// JSON-RPC provider.
pub trait JsonRpcProvider: Debug + Send + Sync {
	/// A JSON-RPC Error
	type Error: Into<ProviderError>;

	/// Sends a request with the provided JSON-RPC and parameters serialized as JSON
	async fn fetch<T, R>(&self, method: &str, params: T) -> Result<R, Self::Error>
	where
		T: Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send;

	/// Send a single JSON-RPC batch. Implementations must correlate by request ID
	/// and return exactly one entry per call in input order. Unsupported transports
	/// reject nonempty batches without sending individual requests.
	async fn fetch_batch<T, R>(&self, calls: &[(&str, T)]) -> Result<BatchResults<R>, ProviderError>
	where
		T: Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send,
	{
		check_batch(calls)?;
		if calls.is_empty() { Ok(Vec::new()) } else { Err(ProviderError::UnsupportedRPC) }
	}
}

/// Backwards-compatible alias for `JsonRpcProvider`.
pub use JsonRpcProvider as JsonRpcClient;
