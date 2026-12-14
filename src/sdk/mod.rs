#![deny(missing_docs)]
//! High-level, AWS-style entrypoint for Neo N3.
//!
//! The `sdk` module is the recommended starting point for application code.
//! It exposes a small, opinionated surface ([`Neo`], [`NeoBuilder`],
//! [`SdkConfig`], [`Token`], [`Balance`], …) that handles boilerplate the
//! lower-level modules leave to the caller: endpoint selection, retry,
//! caching, error normalization, and decimal-safe balance handling.
//!
//! ## Quick start
//!
//! ```no_run
//! use neo3::sdk::Neo;
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Connect to TestNet with sensible defaults (30s timeout, 3 retries, caching on).
//! let neo = Neo::testnet().await?;
//!
//! // Connect to any RPC endpoint (private nodes, load balancers, sandboxes).
//! let neo = Neo::connect("https://my-node.example.com:443").await?;
//!
//! // Or honour `NEO_RPC_URL` from the environment for 12-factor deployments.
//! let neo = Neo::from_env().await?;
//! # Ok(()) }
//! ```
//!
//! ## Builder pattern
//!
//! When defaults don't fit (longer timeouts, more retries, custom endpoints,
//! disabling cache), reach for the builder:
//!
//! ```no_run
//! use neo3::sdk::{Neo, Network};
//! use std::time::Duration;
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let neo = Neo::builder()
//!     .network(Network::MainNet)
//!     .timeout(Duration::from_secs(60))
//!     .retries(5)
//!     .cache(true)
//!     .build()
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! ## Error handling
//!
//! Every fallible method returns the unified
//! [`crate::neo_error::unified::NeoError`] type. It supports
//! AWS-SDK-style classification:
//!
//! ```no_run
//! use neo3::sdk::Neo;
//! use neo3::neo_error::unified::{NeoError, NeoErrorKind};
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), NeoError> {
//! let neo = Neo::testnet().await?;
//! if let Err(err) = neo.get_block_height().await {
//!     if err.is_retryable() {
//!         tracing::warn!(kind = ?err.kind(), "transient failure; retrying");
//!     } else {
//!         tracing::error!(?err, "fatal");
//!     }
//!     match err.kind() {
//!         NeoErrorKind::RateLimit => { /* back off */ }
//!         NeoErrorKind::Network   => { /* health-check endpoint */ }
//!         _ => {}
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! ## Sub-modules
//!
//! - [`hd_wallet`] — BIP-39/44 hierarchical deterministic wallets.
//! - [`transaction_simulator`] — preview VM state, gas, and effects before
//!   submitting a transaction.
//! - [`unified`] — cross-chain [`EcosystemClient`](unified::EcosystemClient)
//!   bridging Neo N3 ↔ Neo X (EVM).
//! - `websocket` — push-based event subscriptions (requires `ws` feature).

mod balance;
mod config;
mod decimal;
pub mod fee;
pub mod hd_wallet;
mod retry;
mod submission;
pub mod transaction_simulator;
mod transfer;
/// Cross-chain unified client bridging Neo N3 and Neo X (EVM).
///
/// See [`unified::EcosystemClient`] for the entry point. This is currently
/// the SDK's Alloy-backed cross-chain wrapper.
pub mod unified;
#[cfg(feature = "ws")]
pub mod websocket;

pub use self::balance::{Balance, BalanceReport, TokenBalance, TokenBalanceIssue};
pub use self::config::{NeoBuilder, Network, SdkConfig, SdkConfigBuilder, Token, TxHash};
pub use self::decimal::{DecimalAmount, DecimalAmountParseError};
pub use self::fee::{FeeAdjustment, FeePolicy, FeePriority};
pub use self::transfer::{Transfer, build_and_send_transfer, build_and_send_transfer_exact};

use self::submission::{send_tx_with_retry, wallet_network};
#[cfg(test)]
use self::{
	balance::{balance_item, parse_balance_stack_item_u64},
	submission::{compute_valid_until_block, transaction_window},
};
#[cfg(test)]
use crate::{
	neo_clients::APITrait,
	neo_types::{InvocationResult, ScriptHash, StackItem},
	neo_wallets::wallet::Wallet,
};
#[cfg(test)]
use std::time::Duration;

use std::fmt;
use std::sync::Arc;

use crate::{
	neo_clients::{HttpProvider, RpcCache, RpcClient},
	neo_error::unified::{ErrorRecovery, NeoError},
};

/// Main entry point for the Neo SDK
///
/// Provides high-level, user-friendly methods for common blockchain operations
/// while maintaining access to lower-level APIs when needed.
///
/// # Examples
///
/// ```no_run
/// use neo3::sdk::Neo;
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     // Quick connection to testnet
///     let neo = Neo::testnet().await?;
///     
///     // Check balance
///     let balance = neo.get_balance("NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc").await?;
///     println!("Balance: {} GAS", balance.gas);
///     
///     Ok(())
/// }
/// ```
pub struct Neo {
	pub(super) client: Arc<RpcClient<HttpProvider>>,
	pub(super) network: Network,
	pub(super) endpoint: String,
	pub(super) cache: Option<RpcCache>,
	pub(super) config: SdkConfig,
	/// Fee strategy applied to transactions built by the send flow.
	///
	/// The default policy adds a medium priority margin to the builder's system fee.
	/// Configure the policy with
	/// [`NeoBuilder::fee_policy`] or [`Neo::with_fee_policy`].
	pub(super) fee_policy: FeePolicy,
}

impl fmt::Debug for Neo {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("Neo")
			.field("network", &self.network)
			.field("config", &self.config)
			.field("fee_policy", &self.fee_policy)
			.finish_non_exhaustive()
	}
}

/// Recovery hints shared by every "no default account configured" error.
pub(crate) fn no_default_account_error() -> NeoError {
	NeoError::Wallet {
		message: "No default account set in wallet".to_string(),
		source: None,
		recovery: ErrorRecovery::new()
			.suggest("Set a default account using set_default_account()")
			.suggest("Add an account to the wallet first"),
	}
}

/// Validation error helper for address-shaped inputs.
pub(super) fn invalid_address_error<E: fmt::Display>(field: &str, value: &str, err: E) -> NeoError {
	NeoError::Validation {
		message: format!("Invalid {} address: {}", field, err),
		field: field.to_string(),
		value: Some(value.to_string()),
		recovery: ErrorRecovery::new()
			.suggest("Check the address format")
			.suggest("Ensure it's a valid Neo N3 address"),
	}
}

impl Neo {
	/// Connect to Neo TestNet with default configuration
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn testnet() -> Result<Self, NeoError> {
		Self::builder().network(Network::TestNet).build().await
	}

	/// Connect to Neo MainNet with default configuration
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::mainnet().await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn mainnet() -> Result<Self, NeoError> {
		Self::builder().network(Network::MainNet).build().await
	}

	/// Connect to a custom RPC endpoint with default configuration.
	///
	/// Convenience for `Neo::builder().network(Network::Custom(...)).build()`,
	/// modeled after the AWS SDK's `Client::from_conf` quick path. Useful for
	/// private networks, local dev nodes, and load-balanced endpoints.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::connect("https://my-node.example.com:443").await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn connect(endpoint: impl Into<String>) -> Result<Self, NeoError> {
		Self::builder().network(Network::Custom(endpoint.into())).build().await
	}

	/// Build a [`Neo`] using `$NEO_RPC_URL` from the environment, falling back to TestNet.
	///
	/// Mirrors the AWS SDK's `from_env()` / `load_defaults_from_env()`
	/// convention so 12-factor apps and CI pipelines can configure the SDK
	/// without touching code.
	///
	/// | Env var | Effect |
	/// |---------|--------|
	/// | `NEO_RPC_URL` | Connect to this RPC endpoint (overrides everything). |
	/// | _unset or empty_ | Falls back to TestNet. |
	/// | _non-Unicode_ | Returns a configuration error before connecting. |
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// // export NEO_RPC_URL=https://mainnet1.neo.coz.io:443
	/// let neo = Neo::from_env().await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn from_env() -> Result<Self, NeoError> {
		Self::builder_from_env_url(std::env::var("NEO_RPC_URL"))?.build().await
	}

	fn builder_from_env_url(
		value: Result<String, std::env::VarError>,
	) -> Result<NeoBuilder, NeoError> {
		match value {
			Ok(url) if !url.is_empty() => Ok(Self::builder().endpoint(url)),
			Ok(_) | Err(std::env::VarError::NotPresent) => {
				Ok(Self::builder().network(Network::TestNet))
			},
			Err(std::env::VarError::NotUnicode(_)) => Err(NeoError::Configuration {
				message: "NEO_RPC_URL is not valid Unicode".into(),
				field: Some("NEO_RPC_URL".into()),
				recovery: ErrorRecovery::new()
					.suggest("Set NEO_RPC_URL to a valid Unicode RPC URL"),
			}),
		}
	}

	/// Create a new SDK builder for custom configuration
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::{Neo, Network};
	/// use std::time::Duration;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::builder()
	///     .network(Network::TestNet)
	///     .timeout(Duration::from_secs(60))
	///     .retries(5)
	///     .build()
	///     .await?;
	/// # Ok(())
	/// # }
	/// ```
	#[must_use]
	pub fn builder() -> NeoBuilder {
		NeoBuilder::default()
	}

	/// Create a new instance with an overridden fee policy.
	///
	/// Returns a copy of this SDK instance with the supplied fee policy replacing
	/// the existing one. The underlying client, network, and config remain unchanged.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::{Neo, fee::{FeePolicy, FeePriority}};
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	///
	/// // High-priority dynamic estimation.
	/// let aggressive = neo.with_fee_policy(FeePolicy::dynamic(FeePriority::High));
	///
	/// // Fixed additions to the node's base fees.
	/// let fixed = neo.with_fee_policy(FeePolicy::fixed(1000, 500));
	/// # Ok(())
	/// # }
	/// ```
	#[must_use]
	pub fn with_fee_policy(&self, fee_policy: FeePolicy) -> Self {
		Self {
			client: self.client.clone(),
			network: self.network.clone(),
			endpoint: self.endpoint.clone(),
			cache: self.cache.clone(),
			config: self.config.clone(),
			fee_policy,
		}
	}

	/// Get access to the underlying RPC client for advanced operations
	pub fn client(&self) -> &RpcClient<HttpProvider> {
		&self.client
	}

	/// Get the configured RPC endpoint URL.
	pub fn endpoint(&self) -> &str {
		&self.endpoint
	}

	/// Get the current network
	pub fn network(&self) -> &Network {
		&self.network
	}
}

#[cfg(test)]
mod test_rpc;

#[cfg(test)]
mod neox_tests;

#[cfg(test)]
mod transfer_tests;

#[cfg(test)]
mod balance_tests;

#[cfg(test)]
mod tests;
