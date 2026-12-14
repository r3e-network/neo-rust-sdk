//! Network, configuration, builder, and native token identifiers for the Neo SDK.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hex_literal::hex;

use super::{
	Neo,
	fee::FeePolicy,
	retry::{DEFAULT_RETRY_DELAY, retry_network},
};
use crate::{
	neo_clients::{APITrait, HttpProvider, RpcCache, RpcClient},
	neo_error::unified::{ErrorRecovery, NeoError},
	neo_types::ScriptHash,
};

/// Network configuration
#[derive(Clone)]
#[non_exhaustive]
pub enum Network {
	/// Neo MainNet
	MainNet,
	/// Neo TestNet
	TestNet,
	/// Custom network with RPC endpoint
	Custom(String),
}

impl fmt::Debug for Network {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::MainNet => f.write_str("MainNet"),
			Self::TestNet => f.write_str("TestNet"),
			Self::Custom(endpoint) => {
				f.debug_tuple("Custom").field(&sanitize_endpoint_label(endpoint)).finish()
			},
		}
	}
}

impl Network {
	/// Network magic for a built-in network. A custom URL alone does not identify a chain.
	#[must_use]
	pub fn magic(&self) -> Option<u32> {
		match self {
			Self::MainNet => Some(crate::config::NeoNetwork::MainNet.to_magic()),
			Self::TestNet => Some(crate::config::NeoNetwork::TestNet.to_magic()),
			Self::Custom(_) => None,
		}
	}

	/// The public COZ RPC endpoint for built-in networks or the exact custom URL.
	pub const fn rpc_url(&self) -> &str {
		match self {
			Self::MainNet => "https://mainnet1.neo.coz.io:443",
			Self::TestNet => "https://testnet1.neo.coz.io:443",
			Self::Custom(endpoint) => endpoint.as_str(),
		}
	}
}

/// SDK configuration options
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SdkConfig {
	/// Request timeout
	pub timeout: Duration,
	/// Delay between checks for a pending transaction. Defaults to one second.
	pub polling_interval: Duration,
	/// Number of retries for failed requests
	pub retries: u32,
	/// Enable caching
	pub cache_enabled: bool,
	/// Enable metrics collection
	pub metrics_enabled: bool,
}

impl SdkConfig {
	/// Creates a new builder for the configuration
	#[must_use]
	pub fn builder() -> SdkConfigBuilder {
		SdkConfigBuilder::default()
	}
}

/// Builder for `SdkConfig`
#[derive(Debug, Default, Clone)]
pub struct SdkConfigBuilder {
	timeout: Option<Duration>,
	polling_interval: Option<Duration>,
	retries: Option<u32>,
	cache_enabled: Option<bool>,
	metrics_enabled: Option<bool>,
}

impl SdkConfigBuilder {
	/// Sets the request timeout
	#[must_use]
	pub fn timeout(mut self, val: Duration) -> Self {
		self.timeout = Some(val);
		self
	}

	/// Set the pending transaction poll interval, with a minimum of one millisecond.
	#[must_use]
	pub fn polling_interval(mut self, interval: Duration) -> Self {
		self.polling_interval = Some(interval.max(Duration::from_millis(1)));
		self
	}

	/// Sets the number of retries
	#[must_use]
	pub fn retries(mut self, val: u32) -> Self {
		self.retries = Some(val);
		self
	}

	/// Enables or disables caching
	#[must_use]
	pub fn cache_enabled(mut self, val: bool) -> Self {
		self.cache_enabled = Some(val);
		self
	}

	/// Enables or disables metrics
	#[must_use]
	pub fn metrics_enabled(mut self, val: bool) -> Self {
		self.metrics_enabled = Some(val);
		self
	}

	/// Builds the `SdkConfig`
	pub fn build(self) -> SdkConfig {
		let default = SdkConfig::default();
		SdkConfig {
			timeout: self.timeout.unwrap_or(default.timeout),
			polling_interval: self.polling_interval.unwrap_or(default.polling_interval),
			retries: self.retries.unwrap_or(default.retries),
			cache_enabled: self.cache_enabled.unwrap_or(default.cache_enabled),
			metrics_enabled: self.metrics_enabled.unwrap_or(default.metrics_enabled),
		}
	}
}

impl Default for SdkConfig {
	fn default() -> Self {
		Self {
			timeout: Duration::from_secs(30),
			polling_interval: Duration::from_secs(1),
			retries: 3,
			cache_enabled: true,
			metrics_enabled: false,
		}
	}
}

/// Transaction hash type (canonical `H256`, re-exported from `neo_types`).
pub type TxHash = crate::neo_types::TxHash;

/// Common tokens
#[derive(Debug, Clone)]
pub enum Token {
	/// Native NEO token
	NEO,
	/// Native GAS token
	GAS,
	/// Custom NEP-17 token
	Custom(ScriptHash),
}

impl Token {
	/// Native NEO governance token script hash.
	pub const NEO_HASH: [u8; 20] = hex!("ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5");
	/// Native GAS utility token script hash.
	pub const GAS_HASH: [u8; 20] = hex!("d2a4cff31913016155e38e474a2c06d08be276cf");

	/// Returns the on-chain script hash for this token.
	pub fn contract_hash(&self) -> ScriptHash {
		match self {
			Token::NEO => ScriptHash::from(Self::NEO_HASH),
			Token::GAS => ScriptHash::from(Self::GAS_HASH),
			Token::Custom(hash) => *hash,
		}
	}
}

/// Sanitizes an endpoint URL for telemetry labels, keeping only `scheme://host[:port]`.
pub(super) fn sanitize_endpoint_label(endpoint: &str) -> String {
	match reqwest::Url::parse(endpoint) {
		Ok(url) => match url.host_str() {
			Some(host) => match url.port() {
				Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
				None => format!("{}://{}", url.scheme(), host),
			},
			None => url.scheme().to_string(),
		},
		Err(_) => "<invalid-endpoint>".to_string(),
	}
}

/// Builder for configuring the Neo SDK
#[derive(Debug)]
pub struct NeoBuilder {
	pub(super) network: Network,
	expected_network_magic: Option<u32>,
	pub(super) config: SdkConfig,
	fee_policy: FeePolicy,
}

impl Default for NeoBuilder {
	fn default() -> Self {
		Self {
			network: Network::TestNet,
			expected_network_magic: None,
			config: SdkConfig::default(),
			fee_policy: FeePolicy::default(),
		}
	}
}

impl NeoBuilder {
	/// Set the network to connect to
	#[must_use]
	pub fn network(mut self, network: Network) -> Self {
		self.network = network;
		self
	}

	/// Override the RPC endpoint with a custom URL.
	///
	/// Shorthand for `.network(Network::Custom(endpoint.into()))`. Useful when
	/// pointing the SDK at a private node, local sandbox, or load balancer.
	#[must_use]
	pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
		self.network = Network::Custom(endpoint.into());
		self
	}

	/// Check the chain identity advertised by a custom endpoint during connection.
	/// Built-in networks already enforce their N3 magic. A conflicting value
	/// fails before making an RPC request.
	#[must_use]
	pub fn expected_network_magic(mut self, magic: u32) -> Self {
		self.expected_network_magic = Some(magic);
		self
	}

	/// Set the delay between transaction confirmation checks. The default
	/// is one second and the minimum is one millisecond.
	#[must_use]
	pub fn polling_interval(mut self, interval: Duration) -> Self {
		self.config.polling_interval = interval.max(Duration::from_millis(1));
		self
	}

	/// Replace the entire [`SdkConfig`] in one shot.
	///
	/// Use this when you have a pre-built `SdkConfig` (e.g. constructed from
	/// shared application settings) and want to apply it wholesale. Subsequent
	/// builder methods like [`timeout`](Self::timeout) override fields on the
	/// supplied config.
	#[must_use]
	pub fn config(mut self, config: SdkConfig) -> Self {
		self.config = config;
		self
	}

	/// Set the request timeout
	#[must_use]
	pub fn timeout(mut self, timeout: Duration) -> Self {
		self.config.timeout = timeout;
		self
	}

	/// Set the number of retries for failed requests
	#[must_use]
	pub fn retries(mut self, retries: u32) -> Self {
		self.config.retries = retries;
		self
	}

	/// Enable or disable caching
	#[must_use]
	pub fn cache(mut self, enabled: bool) -> Self {
		self.config.cache_enabled = enabled;
		self
	}

	/// Enable or disable metrics collection
	#[must_use]
	pub fn metrics(mut self, enabled: bool) -> Self {
		self.config.metrics_enabled = enabled;
		self
	}

	/// Set the fee estimation policy.
	///
	/// By default dynamic gas estimation is used with a Medium priority margin.
	/// Use this to switch to a different priority (Low/Medium/High) or to lock
	/// fixed additional fees that will be applied on top of the builder's estimates.
	#[must_use]
	pub fn fee_policy(mut self, fee_policy: FeePolicy) -> Self {
		self.fee_policy = fee_policy;
		self
	}

	/// Build a connected SDK client. Built-in and explicitly pinned networks
	/// check `getversion` before the block count. Unpinned custom endpoints
	/// only need `getblockcount` to connect. Set [`Self::expected_network_magic`]
	/// to detect an unexpected chain before issuing application requests.
	pub async fn build(self) -> Result<Neo, NeoError> {
		let preset = self.network.magic();
		if let (Some(required), Some(expected)) = (preset, self.expected_network_magic)
			&& required != expected
		{
			return Err(NeoError::Configuration {
				message: format!(
					"Expected network magic {expected} conflicts with the selected network ({required})"
				),
				field: Some("expected_network_magic".into()),
				recovery: ErrorRecovery::new()
					.suggest("Choose the matching network or specify a custom endpoint"),
			});
		}
		let endpoint = self.network.rpc_url().to_owned();

		let url = crate::neo_clients::parse_http_endpoint(&endpoint).map_err(|message| {
			NeoError::Network {
				message,
				source: None,
				recovery: ErrorRecovery::new().suggest("Use an http:// or https:// RPC endpoint"),
			}
		})?;
		if self.config.timeout.is_zero()
			|| std::time::Instant::now().checked_add(self.config.timeout).is_none()
		{
			return Err(NeoError::Configuration {
				message: "The HTTP timeout must be positive and fit the platform clock".into(),
				field: Some("timeout".into()),
				recovery: ErrorRecovery::new().suggest("Use a finite timeout such as 30 seconds"),
			});
		}
		let http_client =
			reqwest::Client::builder().timeout(self.config.timeout).build().map_err(|e| {
				NeoError::Network {
					message: format!("Failed to build HTTP client: {}", e),
					source: None,
					recovery: ErrorRecovery::new()
						.suggest("Check your TLS configuration")
						.suggest("Verify system root certificates are available"),
				}
			})?;

		let provider = HttpProvider::new_with_client(url, http_client);
		let mut client = RpcClient::new(provider).interval(self.config.polling_interval);
		let max_attempts = self.config.retries.saturating_add(1);
		if let Some(magic) = preset.or(self.expected_network_magic) {
			client = client.with_expected_network_magic(magic);
			retry_network("verify Neo network", max_attempts, DEFAULT_RETRY_DELAY, || {
				client.verify_expected_network()
			})
			.await?;
		}
		let client = Arc::new(client);
		retry_network("connect to Neo network", max_attempts, DEFAULT_RETRY_DELAY, || async {
			client.get_block_count().await
		})
		.await?;

		let cache = self.config.cache_enabled.then(RpcCache::new_rpc_cache);

		Ok(Neo {
			client,
			network: self.network,
			endpoint,
			cache,
			config: self.config,
			fee_policy: self.fee_policy,
		})
	}
}
