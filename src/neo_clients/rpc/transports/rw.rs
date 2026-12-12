//! A [JsonRpcProvider] implementation that serves as a wrapper around two different [JsonRpcProvider]
//! and uses a dedicated client for read and the other for write operations

use crate::neo_clients::{JsonRpcProvider, ProviderError};
use async_trait::async_trait;
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Display;
use thiserror::Error;

/// A client containing two clients.
///
/// One is used for _read_ operations
/// One is used for `sendrawtransaction`, `submitblock` and `submitnotaryrequest`.
/// Node wallet RPCs still use the read client. Use a dedicated connection
/// for a node wallet so all its operations target the same node.
/// A batch must target a single client, so mixed batches fail before dispatch.
///
/// **Note**: if the method is unknown this client falls back to the _read_ client
// # Example
#[derive(Debug, Clone)]
pub struct RwClient<Read, Write> {
	/// client used to read
	r: Read,
	/// client used to write
	w: Write,
}

impl<Read, Write> RwClient<Read, Write> {
	/// Creates a new client using two different clients
	///
	/// # Example
	///
	/// ```no_run
	/// use neo3::neo_clients::{HttpProvider, RwClient};
	/// use url::Url;
	///
	/// # #[cfg(feature = "ws")]
	/// async fn t() -> Result<(), Box<dyn std::error::Error>> {
	///     let http = HttpProvider::new(Url::parse("http://localhost:10332").unwrap())?;
	///     # #[cfg(feature = "ws")]
	///     let ws = neo3::neo_clients::Ws::connect("ws://localhost:10334/ws").await?;
	///     # #[cfg(feature = "ws")]
	///     let rw = RwClient::new(http, ws);
	///     Ok(())
	/// }
	/// ```
	pub fn new(r: Read, w: Write) -> RwClient<Read, Write> {
		Self { r, w }
	}

	/// Returns the client used for read operations
	pub fn read_client(&self) -> &Read {
		&self.r
	}

	/// Returns the client used for write operations
	pub fn write_client(&self) -> &Write {
		&self.w
	}

	/// Returns a new `RwClient` with transposed clients
	pub fn transpose(self) -> RwClient<Write, Read> {
		let RwClient { r, w } = self;
		RwClient::new(w, r)
	}

	/// Consumes the client and returns the underlying clients
	pub fn split(self) -> (Read, Write) {
		let RwClient { r, w } = self;
		(r, w)
	}
}

#[derive(Error, Debug)]
/// Error thrown when using either read or write client
pub enum RwClientError<Read, Write>
where
	Read: JsonRpcProvider,
	<Read as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
	Write: JsonRpcProvider,
	<Write as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
{
	/// Thrown if the _read_ request failed
	#[error("Read error: {0}")]
	Read(Read::Error),
	#[error("Write error: {0}")]
	/// Thrown if the _write_ request failed
	Write(Write::Error),
}

impl<Read, Write> From<RwClientError<Read, Write>> for ProviderError
where
	Read: JsonRpcProvider + 'static,
	<Read as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
	Write: JsonRpcProvider + 'static,
	<Write as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
{
	fn from(src: RwClientError<Read, Write>) -> Self {
		match src {
			RwClientError::Read(error) => error.into(),
			RwClientError::Write(error) => error.into(),
		}
	}
}

fn is_write(method: &str) -> bool {
	method.eq_ignore_ascii_case("sendrawtransaction")
		|| method.eq_ignore_ascii_case("submitblock")
		|| method.eq_ignore_ascii_case("submitnotaryrequest")
}

#[cfg_attr(target_arch = "wasm32", async_trait(? Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<Read, Write> JsonRpcProvider for RwClient<Read, Write>
where
	Read: JsonRpcProvider + 'static,
	<Read as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
	Write: JsonRpcProvider + 'static,
	<Write as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
{
	type Error = RwClientError<Read, Write>;

	/// Sends a POST request with the provided method and the params serialized as JSON
	/// over HTTP
	async fn fetch<T, R>(&self, method: &str, params: T) -> Result<R, Self::Error>
	where
		T: std::fmt::Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send,
	{
		if is_write(method) {
			self.w.fetch(method, params).await.map_err(RwClientError::Write)
		} else {
			self.r.fetch(method, params).await.map_err(RwClientError::Read)
		}
	}

	async fn fetch_batch<T, R>(
		&self,
		calls: &[(&str, T)],
	) -> Result<crate::neo_clients::BatchResults<R>, ProviderError>
	where
		T: std::fmt::Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send,
	{
		crate::neo_clients::check_batch(calls)?;
		let Some((method, _)) = calls.first() else { return Ok(Vec::new()) };
		let write = is_write(method);
		if calls.iter().any(|(name, _)| is_write(name) != write) {
			return Err(ProviderError::ParseError("RPC batch mixes read and write clients".into()));
		}
		if write { self.w.fetch_batch(calls).await } else { self.r.fetch_batch(calls).await }
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::MockProvider;

	#[tokio::test]
	async fn split_provider_preserves_rpc_code_and_retry_hints() {
		use crate::neo_clients::{JsonRpcError, RpcClient};
		use serde_json::json;
		let read = MockProvider::new();
		let write = MockProvider::new();
		let client = RpcClient::new(RwClient::new(read.clone(), write.clone()));
		for (provider, method) in [(read, "getblockcount"), (write, "sendrawtransaction")] {
			provider.push_error(
				method,
				JsonRpcError {
					code: 429,
					message: "rate limited".into(),
					data: Some(json!({"rate":{"backoff_seconds":2}})),
				},
			);
			let error = client.request::<_, bool>(method, ()).await.unwrap_err();
			assert!(error.is_rate_limited(), "{error}");
			assert_eq!(error.retry_after(), Some(std::time::Duration::from_secs(2)));
		}
	}

	#[tokio::test]
	async fn signed_submissions_use_the_same_route_in_single_and_mixed_case_calls() {
		let read = MockProvider::new();
		let write = MockProvider::new();
		let client = RwClient::new(read.clone(), write.clone());
		for method in ["sendrawtransaction", "SubmitBlock", "submitnotaryrequest"] {
			write.push_result(method, true.into());
			assert!(client.fetch::<_, bool>(method, ()).await.unwrap());
			assert!(matches!(
				client.fetch_batch::<_, bool>(&[("getblockcount", ()), (method, ())]).await,
				Err(ProviderError::ParseError(_))
			));
		}
		assert_eq!(write.take_requests().len(), 3);
		assert!(read.take_requests().is_empty());
	}
}
