#![allow(clippy::type_complexity)]
#![deny(unsafe_code)]

//! # Neo Clients
//!
//! Client interfaces for interacting with Neo N3 blockchain nodes.
//!
//! ## Overview
//!
//! The neo_clients module provides a comprehensive set of client interfaces for connecting to
//! and interacting with Neo N3 blockchain nodes. It includes:
//!
//! - RPC clients for making JSON-RPC calls to Neo nodes
//! - Multiple transport providers (HTTP, WebSocket, IPC)
//! - Subscription support for real-time blockchain events
//! - Mock clients for testing
//! - Extension traits for domain-specific functionality
//! - Error handling for network and protocol issues
//!
//! The module is designed to be flexible, allowing developers to choose the appropriate
//! client implementation and transport mechanism for their specific use case.
//!
//! ## Examples
//!
//! ### Connecting to a Neo N3 node using HTTP
//!
//! ```rust,no_run
//! use neo3::neo_clients::{HttpProvider, RpcClient, APITrait};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Create an HTTP provider connected to a Neo N3 TestNet node
//!     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
//!     
//!     // Create an RPC client with the provider
//!     let client = RpcClient::new(provider);
//!     
//!     // Get the current block count
//!     let block_count = client.get_block_count().await?;
//!     println!("Current block count: {}", block_count);
//!     
//!     // Get information about the blockchain
//!     let version = client.get_version().await?;
//!     println!("Node version: {}", version.user_agent);
//!     
//!     Ok(())
//! }
//! ```
//!
//! ### Query a node over WebSocket
//!
//! Enable the `ws` feature and pass your node's WebSocket URL.
//!
//! ```rust,no_run
//! # #[cfg(feature = "ws")]
//! async fn show_node(url: &str) -> Result<(), Box<dyn std::error::Error>> {
//!     use neo3::neo_clients::{APITrait, RpcClient, Ws};
//!
//!     let client = RpcClient::new(Ws::connect(url).await?);
//!     let count = client.get_block_count().await?;
//!     let version = client.get_version().await?;
//!     println!("{} reports {count} blocks", version.user_agent);
//!     Ok(())
//! }
//! ```

use lazy_static::lazy_static;

use crate::config::NeoConstants;

/// Common interface for JSON-RPC transport errors so callers can inspect structured responses.
pub trait RpcError: std::error::Error + Send + Sync {
	/// Returns the underlying JSON-RPC error if available.
	fn as_error_response(&self) -> Option<&rpc::JsonRpcError> {
		None
	}

	/// Returns the underlying serde_json error if available.
	fn as_serde_error(&self) -> Option<&serde_json::Error> {
		None
	}
}
pub use api_trait::*;
pub use cache::{Cache, CacheConfig, CacheStats, RpcCache};
pub use circuit_breaker::{
	CircuitBreaker, CircuitBreakerConfig, CircuitBreakerStats, CircuitState,
};
pub use connection_pool::{ConnectionPool, PoolConfig, PoolStats};
pub use errors::ProviderError;
pub(crate) use errors::is_retryable_http_error;
pub use ext::*;
#[cfg(any(test, feature = "mock"))]
pub use mock_client::{MockClient, node_version_json};
pub use production_client::{ProductionClientConfig, ProductionClientStats, ProductionRpcClient};
pub use rate_limiter::{RateLimitPermit, RateLimiter, RateLimiterBuilder, RateLimiterPresets};
pub use rpc::*;
#[deprecated(
	note = "Use `HttpProvider::new(...)`/`RpcClient::new(...)` or the high-level `sdk::Neo` builder instead.",
	since = "1.0.1"
)]
pub use test_provider::{MAINNET, TESTNET};
pub use utils::*;

mod api_trait;
mod cache;
mod circuit_breaker;
mod connection_pool;
/// Errors
mod errors;
mod ext;
mod mock_blocks;
#[cfg(any(test, feature = "mock"))]
mod mock_client;
mod production_client;
mod rate_limiter;
mod rpc;
mod rx;
mod token_response;
/// Crate utilities and type aliases
mod utils;

// A lost reply cannot distinguish a rejected operation from one that already
// changed node state. In particular, repeating a wallet send can create a new
// transaction, and repeating a traversal can skip an entire page.
fn is_submission_method(method: &str) -> bool {
	[
		"sendrawtransaction",
		"submitblock",
		"submitnotaryrequest",
		"broadcasttransaction",
		"broadcastblock",
		"canceltransaction",
		"sendfrom",
		"sendtoaddress",
		"sendmany",
	]
	.iter()
	.any(|name| method.eq_ignore_ascii_case(name))
}

fn must_not_replay(method: &str) -> bool {
	is_submission_method(method)
		|| [
			"traverseiterator",
			"terminatesession",
			"subscribe",
			"unsubscribe",
			"openwallet",
			"closewallet",
			"getnewaddress",
			"importprivkey",
			"broadcastaddr",
			"broadcastgetblocks",
		]
		.iter()
		.any(|name| method.eq_ignore_ascii_case(name))
}

fn rpc_client_from_parsed_url(url: url::Url) -> RpcClient<Http> {
	let http_provider = match Http::new(url) {
		Ok(provider) => provider,
		Err(never) => match never {},
	};
	RpcClient::new(http_provider)
}

fn default_http_provider_client() -> RpcClient<Http> {
	let url =
		url::Url::parse(NeoConstants::SEED_1).expect("NeoConstants::SEED_1 must be a valid URL");
	rpc_client_from_parsed_url(url)
}

/// Create an RPC client from an endpoint URL string.
///
/// Parses `endpoint` as a URL and returns an [`RpcClient`] backed by an HTTP provider.
///
/// # Arguments
/// * `endpoint` - The node endpoint URL (e.g. `http://localhost:10332/`).
///
/// # Returns
/// An [`RpcClient<Http>`] on success, or a [`ProviderError::ParseError`] if the URL is invalid.
pub fn try_http_provider_from_endpoint(endpoint: &str) -> Result<RpcClient<Http>, ProviderError> {
	let url = parse_http_endpoint(endpoint).map_err(ProviderError::ParseError)?;
	Ok(rpc_client_from_parsed_url(url))
}

// Shared with NeoBuilder. Never echo the input URL in errors or fallback logs.
pub(crate) fn parse_http_endpoint(endpoint: &str) -> Result<url::Url, String> {
	let url =
		url::Url::parse(endpoint).map_err(|err| format!("Invalid RPC endpoint URL: {err}"))?;
	if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
		return Err("Invalid RPC endpoint URL, expected an HTTP or HTTPS host".into());
	}
	Ok(url)
}

/// Create an RPC client from the `ENDPOINT` environment variable, falling back to the default seed.
///
/// # Returns
/// An [`RpcClient<Http>`] built from `ENDPOINT` (or `NeoConstants::SEED_1` if unset), or a
/// [`ProviderError`] if the URL is invalid.
pub fn try_http_provider_from_env() -> Result<RpcClient<Http>, ProviderError> {
	http_provider_from_env_value(std::env::var("ENDPOINT"))
}

fn http_provider_from_env_value(
	value: Result<String, std::env::VarError>,
) -> Result<RpcClient<Http>, ProviderError> {
	match value {
		Ok(endpoint) => try_http_provider_from_endpoint(&endpoint),
		Err(std::env::VarError::NotPresent) => Ok(default_http_provider_client()),
		Err(std::env::VarError::NotUnicode(_)) => {
			Err(ProviderError::ParseError("ENDPOINT is not valid Unicode".into()))
		},
	}
}

lazy_static! {
	/// Lazily-initialized default HTTP RPC client built from `ENDPOINT` (or the default seed).
	pub static ref HTTP_PROVIDER: RpcClient<Http> =
		try_http_provider_from_env().unwrap_or_else(|err| {
			tracing::warn!(
				error = %err,
				"Failed to create HTTP provider from ENDPOINT; falling back to default seed URL"
			);
			default_http_provider_client()
		});
}

#[allow(missing_docs)]
/// Deprecated pre-instantiated providers for quick-start/testing.
///
/// Prefer explicit configuration via `HttpProvider::new(...)`, `RpcClient::new(...)`,
/// or the high-level `sdk::Neo` builder.
mod test_provider {
	use std::{iter::Cycle, slice::Iter, sync::Mutex};

	use once_cell::sync::Lazy;

	use super::*;

	// Public endpoints to rotate through to reduce rate limit pressure.
	//
	// These are best-effort defaults intended for local development and examples.
	const MAINNET_ENDPOINTS: &[&str] = &[
		NeoConstants::SEED_1,
		NeoConstants::SEED_2,
		NeoConstants::SEED_3,
		NeoConstants::SEED_4,
		NeoConstants::SEED_5,
	];
	const TESTNET_ENDPOINTS: &[&str] =
		&[crate::sdk::Network::TestNet.rpc_url(), "https://testnet2.neo.coz.io:443"];

	/// Lazy mainnet `TestProvider` that rotates through the public mainnet seeds.
	pub static MAINNET: Lazy<TestProvider> =
		Lazy::new(|| TestProvider::new(MAINNET_ENDPOINTS, "mainnet"));

	/// Lazy testnet `TestProvider` that rotates through the public testnet endpoints.
	pub static TESTNET: Lazy<TestProvider> =
		Lazy::new(|| TestProvider::new(TESTNET_ENDPOINTS, "testnet"));

	/// Deprecated test provider that rotates through a list of public endpoints.
	#[derive(Debug)]
	pub struct TestProvider {
		network: String,
		endpoints: Mutex<Cycle<Iter<'static, &'static str>>>,
	}

	impl TestProvider {
		/// Create a new `TestProvider` from a static endpoint list and a network name.
		pub fn new(endpoints: &'static [&'static str], network: impl Into<String>) -> Self {
			Self { endpoints: endpoints.iter().cycle().into(), network: network.into() }
		}

		/// Return the next endpoint URL, rotating through the configured list.
		pub fn url(&self) -> String {
			let Self { network, endpoints } = self;
			let endpoint = endpoints.lock().unwrap_or_else(|e| e.into_inner()).next().copied();
			match endpoint {
				Some(endpoint) => endpoint.to_string(),
				None => {
					tracing::warn!(
						network = %network,
						"Endpoint list is empty; falling back to default seed URL"
					);
					NeoConstants::SEED_1.to_string()
				},
			}
		}

		/// Build an HTTP [`RpcClient<Http>`] from the next rotated endpoint.
		pub fn provider(&self) -> RpcClient<Http> {
			let url_str = self.url();
			try_http_provider_from_endpoint(&url_str).unwrap_or_else(|err| {
				tracing::warn!(
					error = %err,
					"Failed to create HTTP provider; falling back to default seed URL"
				);
				default_http_provider_client()
			})
		}

		/// Connect a WebSocket [`RpcClient<Ws>`] using the next rotated endpoint (upgrading the scheme).
		#[cfg(feature = "ws")]
		pub async fn ws(&self) -> Result<RpcClient<Ws>, ProviderError> {
			let url_str = self.url();
			let mut url = url::Url::parse(&url_str).unwrap_or_else(|e| {
				tracing::warn!(
					error = %e,
					"Failed to parse endpoint URL; falling back to default seed URL"
				);
				url::Url::parse(NeoConstants::SEED_1)
					.expect("NeoConstants::SEED_1 must be a valid URL")
			});

			let scheme = match url.scheme() {
				"https" => "wss",
				"http" => "ws",
				"wss" => "wss",
				"ws" => "ws",
				_ => "ws",
			};
			url.set_scheme(scheme).map_err(|_| {
				ProviderError::ParseError("Unsupported WebSocket endpoint scheme".into())
			})?;
			if url.path() == "/" {
				url.set_path("/ws");
			}

			RpcClient::connect(url.as_str()).await
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn http_endpoint_rejects_other_transports_and_omits_input_from_errors() {
		for value in [
			"ws://localhost:10332/path",
			"file:///rpc",
			"ftp://example.org",
			"invalid/path?key=example",
		] {
			match try_http_provider_from_endpoint(value) {
				Err(ProviderError::ParseError(msg)) => assert!(!msg.contains(value), "{msg}"),
				_ => panic!("expected a URL error"),
			}
		}
	}

	#[test]
	fn test_try_http_provider_from_endpoint_rejects_invalid_url() {
		assert!(matches!(
			try_http_provider_from_endpoint("not-a-url"),
			Err(ProviderError::ParseError(message)) if message.contains("Invalid RPC endpoint URL")
		));
	}

	#[test]
	fn http_endpoint_uses_the_default_only_when_unset() {
		let default = http_provider_from_env_value(Err(std::env::VarError::NotPresent)).unwrap();
		assert_eq!(default.url().as_str().trim_end_matches('/'), NeoConstants::SEED_1);
		let bad = std::env::VarError::NotUnicode("private".into());
		assert!(matches!(http_provider_from_env_value(Err(bad)),
            Err(ProviderError::ParseError(msg)) if msg.contains("ENDPOINT") && !msg.contains("private")));
		let custom = "https://localhost:1234/MixedPath?x=AbC";
		assert_eq!(http_provider_from_env_value(Ok(custom.into())).unwrap().url().as_str(), custom);
	}

	#[test]
	fn test_try_http_provider_from_endpoint_accepts_valid_url() {
		let client = try_http_provider_from_endpoint("http://localhost:10332/").unwrap();
		assert_eq!(client.url().as_str(), "http://localhost:10332/");
	}
}
