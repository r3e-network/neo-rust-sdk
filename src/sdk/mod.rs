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

pub mod fee;
pub mod hd_wallet;
mod transfer;
pub use transfer::{Transfer, build_and_send_transfer, build_and_send_transfer_exact};
mod retry;
pub mod transaction_simulator;
/// Cross-chain unified client bridging Neo N3 and Neo X (EVM).
///
/// See [`unified::EcosystemClient`] for the entry point. This is currently
/// the SDK's Alloy-backed cross-chain wrapper.
pub mod unified;
#[cfg(feature = "ws")]
pub mod websocket;

pub use self::fee::{FeeAdjustment, FeePolicy, FeePriority};
use self::retry::{DEFAULT_RETRY_DELAY, retry_network};
use crate::neo_contract::decode_token_integer;
use crate::{
	neo_builder::script_hash_from_uint160,
	neo_clients::{APITrait, HttpProvider, RpcCache, RpcClient},
	neo_error::unified::{ErrorRecovery, NeoError},
	neo_types::{ContractParameter, ContractParameterExt, InvocationResult, ScriptHash, StackItem},
	neo_wallets::wallet::Wallet,
};
use futures_util::{StreamExt, stream};
use hex_literal::hex;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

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
	client: Arc<RpcClient<HttpProvider>>,
	network: Network,
	endpoint: String,
	cache: Option<RpcCache>,
	config: SdkConfig,
	/// Fee strategy applied to transactions built by the send flow.
	///
	/// The default policy adds a medium priority margin to the builder's system fee.
	/// Configure the policy with
	/// [`NeoBuilder::fee_policy`] or [`Neo::with_fee_policy`].
	fee_policy: FeePolicy,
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

/// Exact token amount represented as a non-negative integer with an implied decimal scale.
///
/// Neo N3 NEP-17 balances are returned as raw integers (base units). This type keeps the raw
/// amount exact and provides safe, deterministic formatting without floating-point rounding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecimalAmount {
	raw: String,
	decimals: u8,
}

impl<'de> Deserialize<'de> for DecimalAmount {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: serde::Deserializer<'de>,
	{
		#[derive(Deserialize)]
		struct DecimalAmountRepr {
			raw: String,
			decimals: u8,
		}

		let value = DecimalAmountRepr::deserialize(deserializer)?;
		Self::try_from_raw(value.raw, value.decimals).map_err(serde::de::Error::custom)
	}
}

/// Reasons [`DecimalAmount::parse`] can reject a string input.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecimalAmountParseError {
	/// The supplied input was empty after trimming whitespace.
	Empty,
	/// The input started with `-`; negative balances are not representable.
	NegativeNotAllowed,
	/// The input did not match the expected `<digits>[.<digits>]` shape.
	InvalidFormat,
	/// The input contained a non-digit, non-`.` character.
	InvalidCharacter,
	/// The fractional part contained more digits than the declared `decimals` allow.
	TooManyFractionalDigits {
		/// How many fractional digits the input supplied.
		provided: usize,
		/// How many fractional digits are allowed (== the token's `decimals`).
		allowed: u8,
	},
}

impl fmt::Display for DecimalAmountParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Empty => f.write_str("amount is empty"),
			Self::NegativeNotAllowed => f.write_str("amount must be non-negative"),
			Self::InvalidFormat => f.write_str("invalid amount format"),
			Self::InvalidCharacter => f.write_str("amount contains invalid characters"),
			Self::TooManyFractionalDigits { provided, allowed } => {
				write!(f, "too many fractional digits: provided {}, allowed {}", provided, allowed)
			},
		}
	}
}

impl std::error::Error for DecimalAmountParseError {}

impl DecimalAmount {
	/// Try to create an amount from a raw (base-unit) integer string and a decimal scale.
	///
	/// `raw` must be a non-negative base-10 integer. Surrounding whitespace and a leading `+`
	/// are accepted, and leading zeros are normalized.
	pub fn try_from_raw(
		raw: impl Into<String>,
		decimals: u8,
	) -> Result<Self, DecimalAmountParseError> {
		let owned = raw.into();
		let raw = owned.trim();
		if raw.is_empty() {
			return Err(DecimalAmountParseError::Empty);
		}
		if raw.starts_with('-') {
			return Err(DecimalAmountParseError::NegativeNotAllowed);
		}

		let raw = raw.strip_prefix('+').unwrap_or(raw);
		if raw.is_empty() {
			return Err(DecimalAmountParseError::InvalidFormat);
		}
		if !raw.chars().all(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidCharacter);
		}

		let raw = raw.trim_start_matches('0');
		let raw = if raw.is_empty() { "0" } else { raw };
		// Reuse the allocation for canonical wire values.
		let raw = if raw.len() == owned.len() { owned } else { raw.to_owned() };
		Ok(Self { raw, decimals })
	}

	/// Create an amount from a raw (base-unit) integer string and a decimal scale.
	///
	/// `raw` must be a non-negative base-10 integer. Prefer [`Self::try_from_raw`] when the
	/// value comes from an RPC response, cache, configuration, or user input. Malformed input
	/// produces zero here for backward compatibility with this deprecated constructor.
	#[deprecated(note = "use DecimalAmount::try_from_raw to handle malformed input")]
	pub fn from_raw(raw: impl Into<String>, decimals: u8) -> Self {
		Self::try_from_raw(raw, decimals)
			.unwrap_or_else(|_| Self { raw: "0".to_string(), decimals })
	}

	/// Parse a human-formatted decimal string into base units with a fixed `decimals` scale.
	///
	/// Examples:
	/// - `decimals = 8`, `"50.5"` -> raw `"5050000000"`
	/// - `decimals = 0`, `"10"` -> raw `"10"`
	pub fn parse(amount: &str, decimals: u8) -> Result<Self, DecimalAmountParseError> {
		let amount = amount.trim();
		if amount.is_empty() {
			return Err(DecimalAmountParseError::Empty);
		}
		if amount.starts_with('-') {
			return Err(DecimalAmountParseError::NegativeNotAllowed);
		}
		let amount = amount.strip_prefix('+').unwrap_or(amount);
		if amount.is_empty() || !amount.chars().any(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidFormat);
		}

		let mut iter = amount.split('.');
		let whole = iter.next().unwrap_or("");
		let frac = iter.next();
		if iter.next().is_some() {
			return Err(DecimalAmountParseError::InvalidFormat);
		}

		let whole = if whole.is_empty() { "0" } else { whole };
		let frac = frac.unwrap_or("");

		if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidCharacter);
		}

		let scale = usize::from(decimals);
		// Both parts contain only ASCII digits, so the byte index is valid.
		let (fraction, excess) = frac.split_at(frac.len().min(scale));
		if excess.bytes().any(|b| b != b'0') {
			return Err(DecimalAmountParseError::TooManyFractionalDigits {
				provided: frac.len(),
				allowed: decimals,
			});
		}
		// Build the canonical base units once, without formatting and
		// reparsing them. Leading fractional zeros matter after a whole part.
		let padding = scale - fraction.len();
		let whole = whole.trim_start_matches('0');
		let fraction = if whole.is_empty() { fraction.trim_start_matches('0') } else { fraction };
		if whole.is_empty() && fraction.is_empty() {
			return Ok(Self { raw: "0".into(), decimals });
		}
		let mut raw = String::with_capacity(whole.len() + fraction.len() + padding);
		raw.push_str(whole);
		raw.push_str(fraction);
		raw.extend(std::iter::repeat_n('0', padding));
		Ok(Self { raw, decimals })
	}

	/// Raw base-unit integer as a base-10 string.
	pub fn raw(&self) -> &str {
		&self.raw
	}

	/// Decimal scale (number of fractional digits).
	pub fn decimals(&self) -> u8 {
		self.decimals
	}

	/// Format as a fixed-scale decimal string (always prints exactly `decimals` fractional digits).
	pub fn to_fixed_string(&self) -> String {
		let decimals = self.decimals as usize;
		if decimals == 0 {
			return self.raw.clone();
		}

		let raw = self.raw.as_str();
		let len = raw.len();
		if len > decimals {
			let (int_part, frac_part) = raw.split_at(len - decimals);
			let mut display = String::with_capacity(len + 1);
			display.push_str(int_part);
			display.push('.');
			display.push_str(frac_part);
			display
		} else {
			let mut display = String::with_capacity(decimals + 2);
			display.push_str("0.");
			display.extend(std::iter::repeat_n('0', decimals - len));
			display.push_str(raw);
			display
		}
	}

	/// Returns `true` when the underlying raw amount is zero.
	#[must_use]
	pub fn is_zero(&self) -> bool {
		self.raw == "0"
	}

	/// Convert base units to a non-negative Neo N3 VM integer.
	/// Returns `None` above `2^255 - 1`. The decimal itself remains usable
	/// for larger aggregates or balances on other networks.
	#[must_use]
	pub fn raw_vm_integer(&self) -> Option<num_bigint::BigInt> {
		// Bound conversion work even for arbitrarily long user input.
		if self.raw.len() > 77 {
			return None;
		}
		let units = self.raw.parse::<num_bigint::BigInt>().ok()?;
		crate::neo_contract::is_valid_transfer_amount(&units).then_some(units)
	}

	/// Convert raw base-units to `u64` when it fits.
	#[must_use]
	pub fn raw_u64(&self) -> Option<u64> {
		self.raw.parse::<u64>().ok()
	}

	/// Convert raw base-units to `u128` when it fits.
	#[must_use]
	pub fn raw_u128(&self) -> Option<u128> {
		self.raw.parse::<u128>().ok()
	}

	/// Convert raw base-units to `i64` when it fits (useful for Neo VM integers).
	pub fn raw_i64(&self) -> Option<i64> {
		self.raw.parse::<i64>().ok()
	}
}

impl fmt::Display for DecimalAmount {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let decimals = self.decimals as usize;
		if decimals == 0 {
			return f.write_str(&self.raw);
		}

		let raw = self.raw.as_str();
		let len = raw.len();
		if len > decimals {
			let (int_part, frac_part) = raw.split_at(len - decimals);
			f.write_str(int_part)?;
			f.write_str(".")?;
			f.write_str(frac_part)
		} else {
			f.write_str("0.")?;
			for _ in 0..(decimals - len) {
				f.write_str("0")?;
			}
			f.write_str(raw)
		}
	}
}

/// Balance information for an address
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Balance {
	/// NEO token balance
	pub neo: u64,
	/// GAS token balance (exact; 8 decimals)
	pub gas: DecimalAmount,
	/// Other NEP-17 token balances
	pub tokens: Vec<TokenBalance>,
}

/// Balance snapshot with details about unavailable NEP-17 metadata.
#[derive(Debug, Clone)]
pub struct BalanceReport {
	/// Native balances and tokens with known precision.
	pub balance: Balance,
	/// Missing metadata in the order the node reported the affected assets.
	pub issues: Vec<TokenBalanceIssue>,
}

/// The effect of unavailable or malformed token metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenBalanceIssue {
	/// The asset was omitted because its base units could not be scaled.
	DecimalsUnavailable {
		/// Token contract.
		contract: ScriptHash,
		/// Unscaled amount returned by the node.
		raw_amount: String,
		/// Metadata lookup or validation error.
		reason: String,
	},
	/// The contract hash is displayed in place of the token's symbol.
	SymbolUnavailable {
		/// Token contract.
		contract: ScriptHash,
		/// Metadata lookup or validation error.
		reason: String,
	},
}

/// Individual token balance
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenBalance {
	/// Token contract hash
	pub contract: ScriptHash,
	/// Token symbol
	pub symbol: String,
	/// Token amount (exact; uses the token's on-chain decimals)
	pub amount: DecimalAmount,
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

/// Computes a bounded `valid_until_block` height respecting the node's increment limit.
fn compute_valid_until_block(
	block_count: u32,
	desired_increment: u32,
	max_increment: u32,
) -> Result<u32, NeoError> {
	crate::neo_builder::checked_valid_until_block(block_count, desired_increment.min(max_increment))
		.map_err(|error| NeoError::transaction("Invalid transaction validity window", error))
}

// Read the network first so even the first submitted transaction respects
// node limits. Signing reuses the cached version instead of fetching it again.
// Resolve the network and expiry together. Use this same magic when
// signing, even if the global default changes during fee estimation.
async fn transaction_window(
	client: &RpcClient<HttpProvider>,
	attempts: u32,
	desired: u32,
	wallet: Option<&Wallet>,
) -> Result<(u32, u32), NeoError> {
	let expected = wallet.map(wallet_network).transpose()?.flatten();
	let (magic, limit) =
		retry_network("query transaction network", attempts, DEFAULT_RETRY_DELAY, || async {
			let magic = client.signing_network(expected).await?;
			let limit = client.node_version_ref().await?.protocol.max_valid_until_block_increment;
			Ok((magic, limit))
		})
		.await?;
	let count = retry_network("fetch current block count", attempts, DEFAULT_RETRY_DELAY, || {
		client.get_block_count()
	})
	.await?;
	let expiry = compute_valid_until_block(count, desired, limit)?;
	Ok((expiry, magic))
}

fn wallet_network(wallet: &Wallet) -> Result<Option<u32>, NeoError> {
	wallet
		.expected_network_magic()
		.map_err(|err| NeoError::wallet("Read wallet network", err))
}

/// Sanitizes an endpoint URL for telemetry labels, keeping only `scheme://host[:port]`.
fn sanitize_endpoint_label(endpoint: &str) -> String {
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
fn invalid_address_error<E: fmt::Display>(field: &str, value: &str, err: E) -> NeoError {
	NeoError::Validation {
		message: format!("Invalid {} address: {}", field, err),
		field: field.to_string(),
		value: Some(value.to_string()),
		recovery: ErrorRecovery::new()
			.suggest("Check the address format")
			.suggest("Ensure it's a valid Neo N3 address"),
	}
}

/// Send a signed transaction with bounded retry.
///
/// Mirrors [`retry_network`] but handles the borrow-checker constraint that
/// `Transaction::send_tx` takes `&mut self` — repeatedly borrowing the
/// transaction inside an `FnMut` closure is illegal, so we expand the loop
/// inline.
async fn send_tx_with_retry<'a>(
	tx: &mut crate::neo_builder::Transaction<'a, HttpProvider>,
	attempts: u32,
	delay: Duration,
	context: &str,
) -> Result<crate::neo_protocol::RawTransaction, NeoError> {
	let attempts = attempts.max(1);
	for attempt in 1..=attempts {
		match tx.broadcast(true).await {
			Ok(result) => return Ok(result),
			Err(
				err @ crate::neo_builder::TransactionError::BroadcastHashMismatch {
					expected: tx_id,
					..
				},
			) => {
				return Err(NeoError::Transaction {
					message: err.to_string(),
					tx_hash: Some(format!("{tx_id:#x}")),
					source: Some(Box::new(err)),
					recovery: ErrorRecovery::new().suggest(
						"Check the local transaction hash on another RPC endpoint before resubmitting",
					),
				});
			},
			Err(err) => {
				let retry_delay = match &err {
					crate::neo_builder::TransactionError::ProviderError(error)
						if attempt < attempts && error.is_retryable() =>
					{
						Some(
							error
								.retry_after()
								.unwrap_or_else(|| retry::backoff_delay(delay, attempt)),
						)
					},
					_ => None,
				};
				let Some(retry_delay) = retry_delay else {
					if let Some(hash) = tx.uncertain_submission() {
						return Err(NeoError::Transaction {
							message: format!("{context}: submission outcome unknown ({err})"),
							tx_hash: Some(format!("{hash:#x}")),
							source: Some(Box::new(err)),
							recovery: ErrorRecovery::new().suggest(
								"Check this transaction hash on a node before creating another transaction",
							),
						});
					}
					return Err(match err {
						crate::neo_builder::TransactionError::ProviderError(error)
							if error.is_transaction_rejection() =>
						{
							NeoError::Transaction {
								message: format!("{}: {}", context, error),
								tx_hash: tx.tx_id().ok().map(|hash| format!("{hash:#x}")),
								source: Some(Box::new(error)),
								recovery: ErrorRecovery::new().suggest(
									"Review the transaction fees, policy, script, and signatures",
								),
							}
						},
						crate::neo_builder::TransactionError::ProviderError(error) => {
							NeoError::provider(context, error)
						},
						other => NeoError::transaction(context, other),
					});
				};

				tracing::warn!(
					attempt = attempt,
					max_attempts = attempts,
					context = %context,
					error = %err,
					retry_delay = ?retry_delay,
					"send_tx failed; retrying"
				);
				tokio::time::sleep(retry_delay).await;
			},
		}
	}

	unreachable!("the retry loop executes at least once")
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

	/// Get the balance of an address
	///
	/// Returns NEO, GAS and NEP-17 balances with known precision.
	/// Use [Self::get_balance_report] to inspect skipped assets and symbol fallbacks.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let balance = neo.get_balance("NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc").await?;
	/// println!("NEO: {}, GAS: {}", balance.neo, balance.gas);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn get_balance(&self, address: &str) -> Result<Balance, NeoError> {
		Ok(self.get_balance_report(address).await?.balance)
	}

	/// Read balances and any token metadata errors. A partial result is never
	/// cached. Missing decimals leave the raw amount in [BalanceReport::issues].
	pub async fn get_balance_report(&self, address: &str) -> Result<BalanceReport, NeoError> {
		let started = std::time::Instant::now();
		let result = self.get_balance_inner(address).await;
		self.record_operation("get_balance", started.elapsed(), result.is_ok());
		result
	}

	async fn get_balance_inner(&self, address: &str) -> Result<BalanceReport, NeoError> {
		use crate::neo_types::ScriptHashExtension;

		let script_hash = ScriptHash::from_address(address)
			.map_err(|e| invalid_address_error("address", address, e))?;

		let epoch = self.cache.as_ref().map(RpcCache::invalidation_epoch);
		if let Some(cache) = &self.cache {
			let cache_key = format!("balance:{}", address);
			if let Some(cached) = cache.get(&cache_key).await
				&& let Ok(balance) = serde_json::from_value::<Balance>(cached)
			{
				return Ok(BalanceReport { balance, issues: Vec::new() });
			}
		}

		let max_attempts = self.config.retries.saturating_add(1);

		let neo_hash = ScriptHash::from(Token::NEO_HASH);
		let gas_hash = ScriptHash::from(Token::GAS_HASH);

		let neo_fut =
			retry_network("fetch NEO balance", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client
					.invoke_function(
						&neo_hash,
						"balanceOf".to_string(),
						vec![ContractParameter::h160(&script_hash)],
						None,
					)
					.await
			});
		let gas_fut =
			retry_network("fetch GAS balance", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client
					.invoke_function(
						&gas_hash,
						"balanceOf".to_string(),
						vec![ContractParameter::h160(&script_hash)],
						None,
					)
					.await
			});
		let nep17_fut =
			retry_network("fetch NEP-17 balances", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client.get_nep17_balances(script_hash).await
			});

		let (neo_balance, gas_balance, nep17) = tokio::try_join!(neo_fut, gas_fut, nep17_fut)?;

		let neo = parse_balance_stack_item_u64(balance_item(&neo_balance, "NEO")?, "NEO")?;
		let gas_raw: num_bigint::BigInt =
			decode_token_integer(balance_item(&gas_balance, "GAS")?, "balance")
				.map_err(|e| invalid_balance_response("GAS", e.to_string()))?;
		let gas = DecimalAmount::try_from_raw(gas_raw.to_string(), 8)
			.map_err(|err| invalid_balance_response("GAS", err.to_string()))?;

		// Limit fan-out to eight metadata calls. Buffered preserves asset order.
		const MAX_TOKENS_IN_FLIGHT: usize = 4;
		let assets = nep17.balances.into_iter().filter_map(|entry| {
			let hash = script_hash_from_uint160(&entry.asset_hash);
			(hash != neo_hash && hash != gas_hash).then_some((hash, entry.amount))
		});
		let mut lookups = stream::iter(assets)
			.map(|(hash, amount)| async move {
				let (decimals, symbol) =
					tokio::join!(self.fetch_nep17_decimals(&hash), self.fetch_nep17_symbol(&hash));
				(hash, amount, decimals, symbol)
			})
			.buffered(MAX_TOKENS_IN_FLIGHT);

		let mut tokens = Vec::new();
		let mut issues = Vec::new();
		while let Some((contract, raw, decimals, symbol)) = lookups.next().await {
			let decimals = match decimals {
				Ok(d) => d,
				Err(err) => {
					tracing::warn!(contract = %contract.to_hex(), error = %err, "Skipping token without valid decimals");
					issues.push(TokenBalanceIssue::DecimalsUnavailable {
						contract,
						raw_amount: raw.to_string(),
						reason: err.to_string(),
					});
					continue;
				},
			};
			let amount = DecimalAmount::try_from_raw(raw.to_string(), decimals)
				.map_err(|err| invalid_balance_response(&contract.to_hex(), err.to_string()))?;
			let symbol = symbol.unwrap_or_else(|err| {
				issues.push(TokenBalanceIssue::SymbolUnavailable {
					contract,
					reason: err.to_string(),
				});
				contract.to_hex()
			});
			tokens.push(TokenBalance { contract, symbol, amount });
		}

		let balance = Balance { neo, gas, tokens };

		// Cache for subsequent reads (short TTL; balances change frequently).
		if issues.is_empty()
			&& let Some(cache) = &self.cache
			&& let Ok(value) = serde_json::to_value(&balance)
		{
			cache
				.insert_if_current(
					format!("balance:{address}"),
					value,
					Duration::from_secs(10),
					epoch,
				)
				.await;
		}

		Ok(BalanceReport { balance, issues })
	}

	/// Query a NEP-17 token's `decimals()` from the token contract itself.
	///
	/// Used when the node's `getnep17balances` response omits token metadata.
	async fn fetch_nep17_decimals(&self, contract: &ScriptHash) -> Result<u8, NeoError> {
		use crate::neo_types::ScriptHashExtension;

		let cache_key = format!("token:decimals:{}", contract.to_hex());
		if let Some(cache) = &self.cache
			&& let Some(val) = cache.get(&cache_key).await
			&& let Some(cached) = val.as_u64().and_then(|v| u8::try_from(v).ok())
		{
			return Ok(cached);
		}

		let result = self
			.client
			.invoke_function(contract, "decimals".to_string(), vec![], None)
			.await
			.map_err(|e| invalid_balance_response(&contract.to_hex(), e.to_string()))?;

		let decimals: u8 = decode_token_integer(balance_item(&result, "decimals")?, "decimals")
			.map_err(|e| invalid_balance_response(&contract.to_hex(), e.to_string()))?;

		if let Some(cache) = &self.cache {
			cache
				.insert_with_ttl(cache_key, serde_json::json!(decimals), Duration::from_secs(3600))
				.await;
		}
		Ok(decimals)
	}

	/// Query a NEP-17 token's `symbol()` from the token contract itself.
	async fn fetch_nep17_symbol(&self, contract: &ScriptHash) -> Result<String, NeoError> {
		use crate::neo_types::ScriptHashExtension;

		let cache_key = format!("token:symbol:{}", contract.to_hex());
		if let Some(cache) = &self.cache
			&& let Some(val) = cache.get(&cache_key).await
			&& let Some(symbol) = val.as_str()
		{
			return Ok(symbol.to_string());
		}

		let result = self
			.client
			.invoke_function(contract, "symbol".to_string(), vec![], None)
			.await
			.map_err(|e| invalid_balance_response(&contract.to_hex(), e.to_string()))?;
		let symbol = crate::neo_contract::decode_token_symbol(balance_item(&result, "symbol")?)
			.map_err(|err| invalid_balance_response("symbol", err.to_string()))?;
		if !symbol.is_ascii() {
			return Err(invalid_balance_response("symbol", "expected printable ASCII"));
		}
		let symbol = symbol.to_owned();
		if let Some(cache) = &self.cache {
			cache
				.insert_with_ttl(cache_key, serde_json::json!(symbol), Duration::from_secs(3600))
				.await;
		}
		Ok(symbol)
	}

	/// Transfer tokens from one address to another. Use [Self::transfer_exact] above `u64::MAX`.
	///
	/// Supply an amount in base units. For example, one GAS is 100,000,000
	/// units. The wallet's default account must be unlocked and funded.
	/// A successful return identifies a submitted transaction. Use
	/// [`Self::wait_for_nep17_transfer`] to check the contract's result.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::{Neo, Token};
	///
	/// async fn submit_one_gas(neo: &Neo, wallet: &Wallet, recipient: &str)
	///     -> Result<(), Box<dyn std::error::Error>>
	/// {
	///     let tx_hash = neo.transfer(wallet, recipient, 100_000_000, Token::GAS).await?;
	///     println!("Submitted transaction {tx_hash:#x}");
	///     Ok(())
	/// }
	/// ```
	pub async fn transfer(
		&self,
		from: &Wallet,
		to: &str,
		amount: u64,
		token: Token,
	) -> Result<TxHash, NeoError> {
		self.transfer_exact(from, to, amount.into(), token).await
	}

	/// Submit a NEP-17 transfer of exact base units from the default account.
	/// The amount must be a non-negative VM integer. The fee simulation must
	/// halt with one Boolean true. Confirm with [Self::wait_for_nep17_transfer].
	pub async fn transfer_exact(
		&self,
		from: &Wallet,
		to: &str,
		amount: num_bigint::BigInt,
		token: Token,
	) -> Result<TxHash, NeoError> {
		self.submit_transfer(from, to, amount, token, None, None).await
	}

	async fn submit_transfer(
		&self,
		from: &Wallet,
		to: &str,
		amount: num_bigint::BigInt,
		token: Token,
		memo: Option<&str>,
		sponsor: Option<&crate::neo_contract::gasless::GaslessConfig>,
	) -> Result<TxHash, NeoError> {
		let started = std::time::Instant::now();
		let result = transfer::submit(
			&self.client,
			transfer::Source::Wallet(from),
			to,
			amount,
			token,
			memo,
			self.config.retries.saturating_add(1),
			self.fee_policy,
			sponsor,
		)
		.await;
		self.record_transaction_metric("transfer", started.elapsed(), result.is_ok());
		self.finish_submission(result).await
	}

	// A lost reply can still mean a transfer took place. Drop cached balances
	// on any submission with a known ID, including ambiguous outcomes.
	async fn finish_submission<T>(&self, result: Result<T, NeoError>) -> Result<T, NeoError> {
		if matches!(&result, Ok(_) | Err(NeoError::Transaction { tx_hash: Some(_), .. })) {
			self.invalidate_balances().await;
		}
		result
	}

	async fn invalidate_balances(&self) {
		if let Some(cache) = &self.cache {
			cache.invalidate_by_prefix("balance:").await;
		}
	}

	/// Deploy a smart contract
	///
	/// Simplifies the contract deployment process.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let wallet = Wallet::new();
	/// let nef_bytes = Vec::new();
	/// // A deployment manifest must carry at least the contract `name` and `abi`.
	/// let manifest = r#"{"name":"MyContract","abi":{"methods":[],"events":[]}}"#.to_string();
	///
	/// let contract_hash = neo.deploy_contract(&wallet, nef_bytes, manifest).await?;
	/// println!("Contract deployed: {}", contract_hash);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn deploy_contract(
		&self,
		deployer: &Wallet,
		nef: Vec<u8>,
		manifest: String,
	) -> Result<ScriptHash, NeoError> {
		let started = std::time::Instant::now();
		let result = self.deploy_contract_inner(deployer, nef, manifest).await;
		self.record_transaction_metric("deploy", started.elapsed(), result.is_ok());
		result
	}

	async fn deploy_contract_inner(
		&self,
		deployer: &Wallet,
		nef: Vec<u8>,
		manifest: String,
	) -> Result<ScriptHash, NeoError> {
		use crate::neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt};
		use crate::neo_types::{ContractManifest, NefFile, NefFileExt, ScriptHashExtension};
		use crate::neo_wallets::WalletTrait;

		let deployer_account = deployer.default_account().ok_or_else(no_default_account_error)?;

		let nef_file = NefFile::from_bytes(&nef).map_err(|e| NeoError::Validation {
			message: format!("Invalid NEF file: {}", e),
			field: "nef".to_string(),
			value: None,
			recovery: ErrorRecovery::new()
				.suggest("Ensure the NEF bytes are valid")
				.suggest("Load the NEF file using std::fs::read"),
		})?;

		let manifest_bytes = manifest.as_bytes().to_vec();
		// Strict parse, exactly as the node validates the deployment: a manifest
		// without `name` or `abi` is rejected here instead of being sent to fail
		// on-chain.
		let manifest_struct: ContractManifest =
			serde_json::from_str(&manifest).map_err(|e| NeoError::Validation {
				message: format!("Invalid manifest JSON: {}", e),
				field: "manifest".to_string(),
				value: None,
				recovery: ErrorRecovery::new()
					.suggest("Ensure the manifest is valid JSON with `name` and `abi` fields")
					.suggest("Provide the full contract manifest"),
			})?;

		let contract_name = manifest_struct.name;
		if contract_name.is_empty() {
			return Err(NeoError::Validation {
				message: "Manifest is missing contract name".to_string(),
				field: "manifest.name".to_string(),
				value: None,
				recovery: ErrorRecovery::new()
					.suggest("Include a `name` field in the manifest")
					.suggest("Check your contract compiler output"),
			});
		}

		// The canonical `NefFile` stores the checksum as a `u32` value; the
		// legacy SDK kept 4 little-endian bytes and byte-reversed them here.
		let nef_checksum = nef_file.checksum;

		let contract_script = ScriptBuilder::build_contract_script(
			&deployer_account.get_script_hash(),
			nef_checksum,
			&contract_name,
		)
		.map_err(|e| {
			NeoError::contract("Failed to derive contract script", None, Some("deploy".into()), e)
		})?;
		let expected_hash = ScriptHash::from_script(&contract_script);

		let management_hash = ScriptHash::from(hex!("fffdc93764dbaddd97c48f252a53ea4643faa3fd"));
		let mut sb = ScriptBuilder::new();
		sb.contract_call(
			&management_hash,
			"deploy",
			&[
				ContractParameter::byte_array(nef),
				ContractParameter::byte_array(manifest_bytes),
				ContractParameter::any(),
			],
			Some(CallFlags::ALL),
		)
		.map_err(|e| {
			NeoError::contract(
				"Failed to build deploy script",
				Some(management_hash.to_hex()),
				Some("deploy".into()),
				e,
			)
		})?;

		self.submit_contract_script(deployer, deployer_account, sb.to_bytes(), "deploy")
			.await?;
		Ok(expected_hash)
	}

	/// Invoke a smart contract method (read-only)
	///
	/// For contract methods that don't modify state.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_types::{ContractParameter, ScriptHash};
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let contract_hash = ScriptHash::zero();
	/// let result = neo
	///     .invoke_read(&contract_hash, "balanceOf", Vec::<ContractParameter>::new())
	///     .await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn invoke_read(
		&self,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<serde_json::Value, NeoError> {
		let started = std::time::Instant::now();
		let result = self.invoke_read_inner(contract, method, params).await;
		self.record_operation("invoke_read", started.elapsed(), result.is_ok());
		result
	}

	async fn invoke_read_inner(
		&self,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<serde_json::Value, NeoError> {
		use crate::neo_types::ScriptHashExtension;

		let max_attempts = self.config.retries.saturating_add(1);

		let result =
			retry_network("invoke read-only method", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client
					.invoke_function(contract, method.to_string(), params.clone(), None)
					.await
			})
			.await?;

		if result.has_state_fault() {
			return Err(NeoError::Contract {
				message: result
					.exception
					.clone()
					.unwrap_or_else(|| "Invocation resulted in FAULT state".to_string()),
				contract: Some(contract.to_hex()),
				method: Some(method.to_string()),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check contract parameters")
					.suggest("Ensure the method is safe/read-only"),
			});
		}

		serde_json::to_value(result).map_err(|e| NeoError::Other {
			message: format!("Failed to serialize invocation result: {}", e),
			source: None,
			recovery: ErrorRecovery::new(),
		})
	}

	/// Invoke a smart contract method (with transaction)
	///
	/// For contract methods that modify state.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_types::{ContractParameter, ScriptHash};
	/// use neo3::neo_wallets::wallet::Wallet;
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let wallet = Wallet::new();
	/// let contract_hash = ScriptHash::zero();
	/// let tx_hash = neo
	///     .invoke_write(&wallet, &contract_hash, "transfer", Vec::<ContractParameter>::new())
	///     .await?;
	/// println!("Transaction sent: {}", tx_hash);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn invoke_write(
		&self,
		signer: &Wallet,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<TxHash, NeoError> {
		let started = std::time::Instant::now();
		let result = self.invoke_write_inner(signer, contract, method, params).await;
		self.record_transaction_metric("invoke", started.elapsed(), result.is_ok());
		result
	}

	async fn invoke_write_inner(
		&self,
		signer: &Wallet,
		contract: &ScriptHash,
		method: &str,
		params: Vec<ContractParameter>,
	) -> Result<TxHash, NeoError> {
		use crate::neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt};
		use crate::neo_types::ScriptHashExtension;
		use crate::neo_wallets::WalletTrait;

		let signer_account = signer.default_account().ok_or_else(no_default_account_error)?;

		let mut sb = ScriptBuilder::new();
		sb.contract_call(contract, method, params.as_slice(), Some(CallFlags::ALL))
			.map_err(|e| {
				NeoError::contract(
					"Failed to build invocation script",
					Some(contract.to_hex()),
					Some(method.to_string()),
					e,
				)
			})?;

		self.submit_contract_script(signer, signer_account, sb.to_bytes(), "invocation")
			.await
	}

	async fn submit_contract_script(
		&self,
		wallet: &Wallet,
		account: &crate::neo_protocol::Account,
		script: Vec<u8>,
		operation: &str,
	) -> Result<TxHash, NeoError> {
		use crate::neo_builder::{AccountSigner, TransactionBuilder};
		let signer = AccountSigner::called_by_entry(account)
			.map_err(|e| NeoError::transaction("Failed to create signer", e))?;
		let plan = TransactionBuilder::with_client(self.client.as_ref())
			.set_script(Some(script))
			.set_signers(vec![signer.into()])
			.map_err(|e| NeoError::transaction("Failed to set signer", e))?
			.with_fee_policy(self.fee_policy)
			.prepare_signing()
			.map_err(|e| {
				NeoError::transaction(&format!("Cannot sign {operation} transaction"), e)
			})?;
		let max_attempts = self.config.retries.saturating_add(1);
		let (expiry, magic) =
			transaction_window(&self.client, max_attempts, 2400, Some(wallet)).await?;
		let mut tx = plan
			.valid_until_block(expiry)
			.map_err(|e| NeoError::transaction("Invalid valid-until-block", e))?
			.sign_with_checks(magic, false, |_, _| Ok(()))
			.await
			.map_err(|e| {
				NeoError::transaction(&format!("Failed to sign {operation} transaction"), e)
			})?;
		let result = send_tx_with_retry(
			&mut tx,
			max_attempts,
			DEFAULT_RETRY_DELAY,
			&format!("send {operation} transaction"),
		)
		.await;
		Ok(self.finish_submission(result).await?.hash)
	}

	/// Wait for the node to report a transaction height and verify the ID in that block.
	/// This requires `gettransactionheight` and `getblock` but no ApplicationLogs plugin.
	/// For VM success use [`Self::wait_for_tx`] or [`Self::wait_for_nep17_transfer`].
	///
	/// `timeout` bounds all RPC calls and polling delays. On timeout, query the same
	/// hash again before deciding whether to submit another transaction.
	///
	/// ```no_run
	/// use neo3::sdk::{Neo, TxHash};
	/// use std::time::Duration;
	///
	/// async fn resume(neo: &Neo, hash: TxHash) -> Result<(), Box<dyn std::error::Error>> {
	///     let height = neo.wait_for_inclusion(hash, Duration::from_secs(60)).await?;
	///     println!("{hash:#x} was included in block {height}");
	///     Ok(())
	/// }
	/// ```
	pub async fn wait_for_inclusion(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<u32, NeoError> {
		let result = self.client.wait_for_transaction_inclusion(tx_hash, timeout).await;
		self.finish_confirmation(result, "wait_for_inclusion").await
	}

	/// Convenience wrapper around [`Self::wait_for_confirmation`] taking a typed [`TxHash`].
	pub async fn wait_for_tx(&self, tx_hash: TxHash, timeout: Duration) -> Result<(), NeoError> {
		self.wait_for_successful_log(tx_hash, timeout).await.map(|_| ())
	}

	/// Check the result of a single NEP-17 call submitted by [`Self::transfer`].
	///
	/// The [NEP-17 standard](https://github.com/neo-project/proposals/blob/master/nep-17.mediawiki)
	/// permits a contract to halt normally and return `false` when a transfer is
	/// declined. This method requires one clean execution with exactly one
	/// Boolean `true` result. It does not verify the recipient, amount or token
	/// of an arbitrary transaction. Use [`Self::wait_for_application_log`] to
	/// inspect notifications, batched transfers or scripts that consume the result.
	pub async fn wait_for_nep17_transfer(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<(), NeoError> {
		self.wait_for_transfer(tx_hash, timeout).await
	}

	/// Confirm one NEP-11 or NEP-17 transfer with a Boolean return value.
	/// This requires a transaction application log. Use [Self::wait_for_inclusion]
	/// when only block inclusion is available. An expired timeout leaves the
	/// outcome unknown.
	pub async fn wait_for_transfer(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<(), NeoError> {
		let log = self.wait_for_application_log(tx_hash, timeout).await?;
		log.require_transfer_success().map_err(|error| NeoError::Transaction {
			message: error.to_string(),
			tx_hash: Some(format!("{tx_hash:#x}")),
			source: None,
			recovery: ErrorRecovery::new()
				.suggest("Inspect the transfer result and notifications before retrying"),
		})
	}

	async fn wait_for_successful_log(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<crate::neo_protocol::ApplicationLog, NeoError> {
		let log = self.wait_for_application_log(tx_hash, timeout).await?;
		if let Some(execution) = log.first_failed_execution() {
			return Err(NeoError::Transaction {
				message: format!(
					"Transaction failed with VM state {:?}{}",
					execution.vm_state,
					execution
						.exception_message
						.as_deref()
						.map(|e| format!(": {e}"))
						.unwrap_or_default()
				),
				tx_hash: Some(format!("{tx_hash:#x}")),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Inspect the application log for the failure reason")
					.suggest("Simulate the transaction before sending"),
			});
		}
		Ok(log)
	}

	/// Wait for all transaction executions to halt without exceptions.
	///
	/// A fault is returned as [`NeoError::Transaction`]. To inspect the stack,
	/// notifications or a faulted execution, use [`Self::wait_for_application_log`].
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	/// use std::time::Duration;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let tx_hash = "0x0000000000000000000000000000000000000000000000000000000000000000";
	/// neo.wait_for_confirmation(tx_hash, Duration::from_secs(60)).await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn wait_for_confirmation(
		&self,
		tx_hash: &str,
		timeout: Duration,
	) -> Result<(), NeoError> {
		let tx_h256 = tx_hash.parse::<TxHash>().map_err(|e| NeoError::Validation {
			message: format!("Invalid transaction hash: {}", e),
			field: "tx_hash".to_string(),
			value: Some(tx_hash.to_string()),
			recovery: ErrorRecovery::new().suggest("Provide a valid 0x-prefixed transaction hash"),
		})?;

		self.wait_for_tx(tx_h256, timeout).await
	}

	/// Wait for a matching transaction log with at least one application execution.
	///
	/// Returns the log for both `HALT` and `FAULT` without a second RPC lookup.
	/// Use [`ApplicationLog::is_successful`](crate::neo_protocol::ApplicationLog::is_successful)
	/// to check VM success and inspect the stack for contract-specific return values.
	/// For an error on `FAULT`, use [`Self::wait_for_tx`].
	///
	/// The timeout covers all RPC attempts and polling delays. A timeout does
	/// not imply the transaction failed. The node must support `getapplicationlog`.
	pub async fn wait_for_application_log(
		&self,
		tx_hash: TxHash,
		timeout: Duration,
	) -> Result<crate::neo_protocol::ApplicationLog, NeoError> {
		let result = self.client.wait_for_transaction_log(tx_hash, timeout).await;
		self.finish_confirmation(result, "wait_for_confirmation").await
	}

	async fn finish_confirmation<T>(
		&self,
		result: Result<T, crate::neo_builder::TransactionError>,
		operation: &str,
	) -> Result<T, NeoError> {
		use crate::neo_builder::TransactionError;
		match result {
			Ok(value) => {
				// Balances may have been read while the transaction was pending.
				// Even a faulted transaction can charge fees.
				self.invalidate_balances().await;
				Ok(value)
			},
			Err(TransactionError::TrackingTimeout { timeout, .. }) => Err(NeoError::Timeout {
				duration: timeout,
				operation: operation.into(),
				recovery: ErrorRecovery::new()
					.suggest("Increase the timeout duration")
					.suggest("Check the transaction hash")
					.retryable(true),
			}),
			Err(TransactionError::ProviderError(error)) => {
				Err(NeoError::provider("poll transaction confirmation", error))
			},
			Err(other) => Err(other.into()),
		}
	}

	/// Return the number of blocks reported by the node, including the genesis block.
	pub async fn get_block_count(&self) -> Result<u32, NeoError> {
		let started = std::time::Instant::now();
		let result = self.fetch_block_count().await;
		self.record_operation("get_block_count", started.elapsed(), result.is_ok());
		result
	}

	/// Return the zero-based index of the latest block. Genesis has height zero.
	///
	/// Use [Self::get_block_count] for the raw count. A node reporting an empty
	/// chain has no latest block and produces a network error here.
	pub async fn get_block_height(&self) -> Result<u32, NeoError> {
		let started = std::time::Instant::now();
		let result = self.fetch_block_count().await.and_then(|count| {
			count.checked_sub(1).ok_or_else(|| NeoError::Network {
				message: "Cannot determine block height from a zero block count".into(),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check that the node has initialized its genesis block"),
			})
		});
		self.record_operation("get_block_height", started.elapsed(), result.is_ok());
		result
	}

	async fn fetch_block_count(&self) -> Result<u32, NeoError> {
		let max_attempts = self.config.retries.saturating_add(1);
		retry_network("fetch block count", max_attempts, DEFAULT_RETRY_DELAY, || async {
			self.client.get_block_count().await
		})
		.await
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

	/// Human-readable network label for metrics and diagnostics.
	fn network_label(&self) -> String {
		match &self.network {
			Network::MainNet => "mainnet".to_string(),
			Network::TestNet => "testnet".to_string(),
			Network::Custom(endpoint) => sanitize_endpoint_label(endpoint),
		}
	}

	/// Record an SDK read operation when metrics are enabled.
	///
	/// No-op unless [`SdkConfig::metrics_enabled`] was set and the process
	/// initialized the monitoring registry (`crate::monitoring::metrics::init`).
	fn record_operation(&self, operation: &str, duration: std::time::Duration, success: bool) {
		if !self.config.metrics_enabled {
			return;
		}
		let endpoint_label = sanitize_endpoint_label(self.endpoint());
		crate::monitoring::metrics::record_rpc_request(
			operation,
			&endpoint_label,
			duration.as_secs_f64(),
			success,
		);
	}

	/// Record an SDK transaction when metrics are enabled.
	fn record_transaction_metric(
		&self,
		tx_type: &str,
		duration: std::time::Duration,
		success: bool,
	) {
		if !self.config.metrics_enabled {
			return;
		}
		crate::monitoring::metrics::record_transaction(
			tx_type,
			&self.network_label(),
			duration.as_secs_f64(),
			success,
		);
	}
}

/// Builder for configuring the Neo SDK
#[derive(Debug)]
pub struct NeoBuilder {
	network: Network,
	expected_network_magic: Option<u32>,
	config: SdkConfig,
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

fn balance_item<'a>(result: &'a InvocationResult, token: &str) -> Result<&'a StackItem, NeoError> {
	if result.has_state_fault() {
		return Err(invalid_balance_response(token, format!("VM state {:?}", result.vm_state())));
	}
	match result.stack.as_slice() {
		[item] => Ok(item),
		[] => Err(invalid_balance_response(token, "missing stack item")),
		items => Err(invalid_balance_response(
			token,
			format!("expected one stack item, received {}", items.len()),
		)),
	}
}

fn invalid_balance_response(token: &str, detail: impl Into<String>) -> NeoError {
	let detail = detail.into();
	NeoError::Other {
		message: format!("Invalid {token} balance response: {detail}"),
		source: None,
		recovery: ErrorRecovery::new()
			.suggest("Retry against another RPC endpoint")
			.suggest("Inspect the raw balance response from the node"),
	}
}

fn parse_balance_stack_item_u64(item: &StackItem, token: &str) -> Result<u64, NeoError> {
	decode_token_integer(item, "balance")
		.map_err(|err| invalid_balance_response(token, err.to_string()))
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
mod tests {
	use super::test_rpc::Request;
	use super::*;

	#[test]
	fn decimal_amount_distinguishes_vm_limits_from_storage_precision() {
		use num_bigint::BigInt;
		let max = (BigInt::from(1) << 255usize) - 1u32;
		let value = DecimalAmount::try_from_raw(max.to_string(), 77).unwrap();
		assert_eq!(value.raw_vm_integer(), Some(max.clone()));
		assert_eq!(value.raw_u128(), None);
		for raw in [(max + 1u32).to_string(), "1".repeat(78), "9".repeat(10000)] {
			let value = DecimalAmount::try_from_raw(&raw, 8).unwrap();
			assert_eq!(value.raw_vm_integer(), None);
			assert_eq!(value.raw(), raw);
		}
		assert_eq!(DecimalAmount::parse("0", 255).unwrap().raw_vm_integer(), Some(BigInt::from(0)));
	}

	#[test]
	fn decimal_amount_scale_and_padding_are_exact() {
		for decimals in 0..=u8::MAX {
			for raw in ["0", "1", "10", "101", "99999999999999999999999999999999999999"] {
				let amount = DecimalAmount::try_from_raw(raw, decimals).unwrap();
				let display = amount.to_fixed_string();
				assert_eq!(amount.to_string(), display);
				assert_eq!(DecimalAmount::parse(&display, decimals).unwrap(), amount);
				let padded = if decimals == 0 {
					format!("+000{display}.000")
				} else {
					format!("+000{display}000")
				};
				assert_eq!(DecimalAmount::parse(&padded, decimals).unwrap(), amount);
			}
		}
		for (text, expected) in [
			(".05", "500"),
			("001.02", "10200"),
			("0.00000", "0"),
			("+0.10100", "1010"),
			("42.", "420000"),
		] {
			assert_eq!(DecimalAmount::parse(text, 4).unwrap().raw(), expected);
		}
		for invalid in ["0.00001", "1.00001", "１.２", "1e3", "1.2.3", "-1", "+."] {
			assert!(DecimalAmount::parse(invalid, 4).is_err(), "{invalid}");
		}
	}

	#[test]
	fn decimal_amount_rejects_invalid_raw_values() {
		assert_eq!(
			DecimalAmount::try_from_raw("not-a-number", 8),
			Err(DecimalAmountParseError::InvalidCharacter)
		);
		assert_eq!(
			DecimalAmount::try_from_raw("-1", 8),
			Err(DecimalAmountParseError::NegativeNotAllowed)
		);
	}

	#[test]
	fn transaction_expiry_uses_height_and_rejects_impossible_windows() {
		assert_eq!(compute_valid_until_block(1, 2400, 1).unwrap(), 1);
		assert_eq!(compute_valid_until_block(42, 10, 100).unwrap(), 51);
		assert_eq!(compute_valid_until_block(u32::MAX, 1, 1).unwrap(), u32::MAX);
		for (count, desired, limit) in [(0, 10, 5), (1, 0, 5), (10, 5, 0), (u32::MAX, 2, 2)] {
			assert!(matches!(
				compute_valid_until_block(count, desired, limit),
				Err(NeoError::Transaction { .. })
			));
		}
	}

	#[test]
	fn decimal_amount_deserialization_validates_raw_value() {
		let error = serde_json::from_str::<DecimalAmount>(r#"{"raw":"invalid","decimals":8}"#)
			.expect_err("invalid raw amounts must not enter the SDK through cached JSON");
		assert!(error.to_string().contains("invalid"));
	}

	#[test]
	#[allow(deprecated)]
	fn deprecated_decimal_amount_constructor_preserves_invalid_input_fallback() {
		let amount = DecimalAmount::from_raw("not-a-number", 8);

		assert_eq!(amount.raw(), "0");
		assert_eq!(amount.to_fixed_string(), "0.00000000");
	}

	async fn neo_with_results(
		results: Vec<serde_json::Value>,
	) -> (Neo, tokio::task::JoinHandle<()>) {
		let (neo, listener) = neo_with_listener().await;
		let server = tokio::spawn(async move {
			for result in results {
				Request::read(&listener).await.respond(result).await;
			}
		});
		(neo, server)
	}

	pub(super) async fn neo_with_listener() -> (Neo, tokio::net::TcpListener) {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let endpoint = format!("http://{}", listener.local_addr().unwrap());
		let provider = HttpProvider::loopback(url::Url::parse(&endpoint).unwrap());
		let neo = Neo {
			client: Arc::new(RpcClient::new(provider)),
			network: Network::Custom(endpoint.clone()),
			endpoint,
			config: SdkConfig::default(),
			cache: None,
			fee_policy: FeePolicy::default(),
		};
		(neo, listener)
	}

	fn version_for_network(magic: u32) -> serde_json::Value {
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["network"] = magic.into();
		version["protocol"]["msperblock"] = 3000.into();
		version["protocol"]["maxvaliduntilblockincrement"] = 123.into();
		version
	}

	#[tokio::test]
	async fn node_version_cache_detaches_when_changing_the_url_of_a_clone() {
		let (first, server1) = neo_with_results(vec![version_for_network(1)]).await;
		let (second, server2) = neo_with_results(vec![version_for_network(2)]).await;
		let mut moved = first.client().clone();
		assert_eq!(first.client().get_node_version().await.unwrap().protocol.network, 1);
		*moved.url_mut() = second.client().url().clone();
		assert_eq!(moved.get_node_version().await.unwrap().protocol.network, 2);
		assert_eq!(first.client().get_node_version().await.unwrap().protocol.network, 1);
		server1.await.unwrap();
		server2.await.unwrap();
	}

	#[tokio::test]
	async fn pinned_network_requires_a_matching_version_before_any_other_rpc() {
		use serde_json::json;
		assert_eq!(Network::MainNet.magic(), Some(860_833_102));
		assert_eq!(Network::TestNet.magic(), Some(894_710_606));
		assert!(Network::Custom("http://localhost".into()).magic().is_none());
		let conflict =
			Neo::builder().network(Network::MainNet).expected_network_magic(1).build().await;
		assert!(matches!(conflict, Err(NeoError::Configuration { .. })));

		let (base, listener) = neo_with_listener().await;
		let server = tokio::spawn(async move {
			for (method, response) in [
				("getversion", version_for_network(7)),
				("getversion", version_for_network(8)),
				("getblockcount", json!(100)),
				("getblockcount", json!(101)),
				("getapplicationlog", json!({"txid":TxHash::zero(),"executions":[]})),
				(
					"getapplicationlog",
					json!({"txid":TxHash::zero(),"executions":[{"trigger":"Application","vmstate":"HALT","gasconsumed":"0"}]}),
				),
			] {
				let request = Request::read(&listener).await;
				assert_eq!(request.body["method"], method);
				request.respond(response).await;
			}
		});
		let builder = || {
			Neo::builder()
				.endpoint(base.endpoint())
				.expected_network_magic(8)
				.timeout(Duration::from_secs(3))
		};
		let mismatch = builder().build().await.unwrap_err();
		assert!(mismatch.to_string().contains("node reported 7"), "{mismatch}");
		let neo = builder().polling_interval(Duration::from_millis(10)).build().await.unwrap();
		assert_eq!(neo.client().network().await.unwrap(), 8);
		assert_eq!(neo.client().polling_interval(), 10);
		assert_eq!(neo.client().max_valid_until_block_increment(), 123);
		assert_eq!(transaction_window(neo.client(), 1, 5760, None).await.unwrap(), (223, 8));
		neo.wait_for_tx(TxHash::zero(), Duration::from_secs(3)).await.unwrap();
		server.await.unwrap();
	}

	#[tokio::test]
	async fn first_transaction_expiry_uses_the_node_limit_without_an_extra_version_lookup() {
		let (neo, server) =
			neo_with_results(vec![version_for_network(42), 100.into(), 101.into()]).await;
		assert_eq!(transaction_window(neo.client(), 1, 5760, None).await.unwrap(), (222, 42));
		assert_eq!(transaction_window(neo.client(), 1, 10, None).await.unwrap(), (110, 42));
		assert_eq!(neo.client().network().await.unwrap(), 42);
		server.await.unwrap();
	}

	#[tokio::test]
	async fn custom_network_diagnostics_only_use_the_endpoint_origin() {
		let url = "https://alice:example@localhost:9999/private-path?key=sample#fragment";
		let (mut neo, _) = neo_with_results(vec![]).await;
		neo.network = Network::Custom(url.into());
		neo.endpoint = url.into();
		assert_eq!(neo.network_label(), "https://localhost:9999");
		for debug in [
			format!("{neo:?}"),
			format!("{:?}", neo.network()),
			format!("{:?}", Neo::builder().endpoint(url)),
		] {
			assert!(debug.contains("localhost"));
			for excluded in ["alice", "example", "private-path", "sample", "fragment"] {
				assert!(!debug.contains(excluded));
			}
		}
		assert_eq!(neo.endpoint(), url);
		assert_eq!(neo.network().rpc_url(), url);
	}

	#[tokio::test]
	async fn block_height_is_the_latest_index_and_count_includes_genesis() {
		let (neo, server) = neo_with_results(vec![42.into(), 42.into(), 1.into(), 0.into()]).await;
		assert_eq!(neo.get_block_count().await.unwrap(), 42);
		assert_eq!(neo.get_block_height().await.unwrap(), 41);
		assert_eq!(neo.get_block_height().await.unwrap(), 0);
		assert!(matches!(neo.get_block_height().await, Err(NeoError::Network { .. })));
		server.await.unwrap();
	}

	#[tokio::test]
	async fn confirmation_distinguishes_a_single_nep17_result_from_vm_success() {
		use serde_json::json;
		let hash = TxHash::from_low_u64_be(42);
		let row = |stack| json!({"trigger":"Application","vmstate":"HALT","gasconsumed":"1","stack":stack});
		let accepted = row(json!([{"type":"Boolean","value":true}]));
		let declined = row(json!([{"type":"Boolean","value":false}]));
		let (neo,server) = neo_with_results(vec![
			json!({"txid":hash,"executions":[declined]}),
			json!({"txid":hash,"executions":[accepted]}),
			json!({"txid":hash,"executions":[declined]}),
			json!({"txid":hash,"executions":[row(json!([]))]}),
			json!({"txid":hash,"executions":[row(json!([{"type":"Integer","value":"1"}]))]}),
			json!({"txid":hash,"executions":[row(json!([{"type":"Boolean","value":true},{"type":"Boolean","value":true}]))]}),
			json!({"txid":hash,"executions":[accepted,accepted]}),
			json!({"txid":hash,"executions":[{"trigger":"Application","vmstate":"FAULT","gasconsumed":"1","exception":"abort"}]}),
		]).await;
		let timeout = Duration::from_secs(3);
		neo.wait_for_tx(hash, timeout).await.unwrap();
		neo.wait_for_nep17_transfer(hash, timeout).await.unwrap();
		for reason in
			["returned false", "Boolean", "Boolean", "Boolean", "single application", "abort"]
		{
			let error = neo.wait_for_nep17_transfer(hash, timeout).await.unwrap_err();
			let NeoError::Transaction { message, tx_hash, .. } = error else { panic!("{error}") };
			assert!(message.contains(reason), "{message}");
			assert_eq!(tx_hash, Some(format!("{hash:#x}")));
		}
		server.await.unwrap();
	}

	#[tokio::test]
	async fn confirmation_polls_unknown_and_empty_logs_and_returns_the_fault_without_refetching() {
		use serde_json::json;
		let (mut neo, listener) = neo_with_listener().await;
		let hash = TxHash::from_low_u64_be(42);
		let server = tokio::spawn(async move {
			let request = Request::read(&listener).await;
			assert_eq!(request.body["method"], "getapplicationlog");
			let body = json!({"jsonrpc":"2.0","id":request.body["id"],"error":{
				"code":-32602,"message":"Invalid params - Unknown transaction/blockhash -    at Neo.Plugins.ApplicationLogs.LogReader.GetApplicationLog"
			}});
			request.respond_raw("200 OK", &body.to_string()).await;
			Request::read(&listener)
				.await
				.respond(json!({"txid":hash,"executions":[]}))
				.await;
			Request::read(&listener)
				.await
				.respond(json!({"txid":hash,"executions":[
					{"trigger":"Application","vmstate":"HALT","gasconsumed":"1"},
					{"trigger":"Application","vmstate":"FAULT","gasconsumed":"2","exception":"abort"}
				]}))
				.await;
		});
		let cache = RpcCache::new_rpc_cache();
		neo.cache = Some(cache.clone());
		let key = "balance:address".to_string();
		cache.insert(key.clone(), 10.into()).await;
		let log = neo.wait_for_application_log(hash, Duration::from_secs(10)).await.unwrap();
		assert!(!log.is_successful());
		assert_eq!(
			log.first_failed_execution().unwrap().exception_message.as_deref(),
			Some("abort")
		);
		assert!(cache.get(&key).await.is_none());
		server.await.unwrap();
	}

	#[tokio::test]
	async fn tracking_by_hash_handles_pending_and_retries_only_the_failed_block_lookup() {
		use serde_json::json;
		let (mut neo, listener) = neo_with_listener().await;
		let hash = TxHash::from_low_u64_be(42);
		let cache = RpcCache::new_rpc_cache();
		let key = "balance:test".to_string();
		cache.insert(key.clone(), 10.into()).await;
		neo.cache = Some(cache.clone());
		neo.client = Arc::new(neo.client().clone().interval(Duration::from_millis(5)));
		let server = async {
			let pending = Request::read(&listener).await;
			assert_eq!(pending.body["method"], "gettransactionheight");
			let body = json!({"jsonrpc":"2.0","id":pending.body["id"],"error":{"code":-103,"message":"Unknown transaction"}}).to_string();
			pending.respond_raw("200 OK", &body).await;
			let known = Request::read(&listener).await;
			assert_eq!(known.body["method"], "gettransactionheight");
			known.respond(json!(60)).await;
			let block = Request::read(&listener).await;
			assert_eq!(block.body["params"], json!([60, 1]));
			block.respond_raw("503 Service Unavailable", "busy").await;
			let retry = Request::read(&listener).await;
			assert_eq!(retry.body["method"], "getblock");
			assert_eq!(retry.body["params"], json!([60, 1]));
			retry.respond(json!({"index":60,"merkleroot":hash,"tx":[{"hash":hash}]})).await;
		};
		let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
			tokio::join!(neo.wait_for_inclusion(hash, Duration::from_secs(3)), server)
		})
		.await
		.unwrap();
		assert_eq!(result.unwrap(), 60);
		assert!(cache.get(&key).await.is_none());
	}

	#[tokio::test]
	async fn tracking_deadline_covers_rate_limits_and_stalled_block_lookups() {
		use serde_json::json;
		let (neo, listener) = neo_with_listener().await;
		let hash = TxHash::from_low_u64_be(42);
		let limit = Duration::from_millis(250);
		for throttled in [true, false] {
			let server = async {
				let request = Request::read(&listener).await;
				assert_eq!(request.body["method"], "gettransactionheight");
				if throttled {
					let body = json!({"jsonrpc":"2.0","id":request.body["id"],"error":{"code":429,"message":"busy","data":{"rate":{"backoff_seconds":60}}}}).to_string();
					request.respond_raw("200 OK", &body).await;
					None
				} else {
					request.respond(json!(42)).await;
					Some(Request::read(&listener).await)
				}
			};
			let (result, _held) = tokio::time::timeout(Duration::from_secs(3), async {
				tokio::join!(neo.wait_for_inclusion(hash, limit), server)
			})
			.await
			.unwrap();
			assert!(
				matches!(result,Err(NeoError::Timeout{duration,operation,..}) if duration == limit && operation=="wait_for_inclusion")
			);
		}
	}

	#[tokio::test]
	async fn confirmation_timeout_bounds_pending_and_stalled_requests() {
		let (neo, listener) = neo_with_listener().await;
		let hash = TxHash::from_low_u64_be(42);
		let timeout = Duration::from_millis(200);
		for reply in [true, false] {
			let poll = neo.wait_for_application_log(hash, timeout);
			let server = async {
				let request = Request::read(&listener).await;
				if reply {
					request.respond(serde_json::json!({"txid":hash,"executions":[]})).await;
					None
				} else {
					Some(request)
				}
			};
			let (result, _request) =
				tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(poll, server) })
					.await
					.unwrap();
			assert!(matches!(result,Err(NeoError::Timeout{duration,..}) if duration == timeout));
		}
	}

	#[tokio::test]
	async fn confirmation_rejects_persistence_executions_even_when_the_hash_matches() {
		let hash = TxHash::from_low_u64_be(42);
		let (neo, server) = neo_with_results(vec![serde_json::json!({
			"txid":hash,"executions":[{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0"}]
		})])
		.await;
		let error = neo.wait_for_tx(hash, Duration::from_secs(3)).await.unwrap_err();
		assert!(error.to_string().contains(&format!("{hash:#x}")), "{error}");
		server.await.unwrap();
	}

	#[tokio::test]
	async fn confirmation_checks_the_transaction_and_refreshes_pending_balances() {
		use serde_json::json;
		let hash = TxHash::from_low_u64_be(42);
		let log = |txid: TxHash, state: &str| {
			json!({
				"txid":txid,
				"executions":[{"trigger":"Application","vmstate":state,"gasconsumed":"1","stack":[],"notifications":[],"exception":null}],
			})
		};
		let (mut neo, server) = neo_with_results(vec![
			log(TxHash::zero(), "HALT"),
			log(hash, "HALT"),
			log(hash, "FAULT"),
			{
				let mut contradictory = log(hash, "HALT");
				contradictory["executions"][0]["exception"] = json!("unexpected exception");
				contradictory
			},
		])
		.await;
		let cache = RpcCache::new_rpc_cache();
		neo.cache = Some(cache.clone());
		let key = "balance:address".to_string();
		let timeout = Duration::from_secs(3);
		cache.insert(key.clone(), 10.into()).await;
		let err = neo.wait_for_tx(hash, timeout).await.unwrap_err();
		assert!(err.to_string().contains("does not match"), "{err}");
		assert_eq!(cache.get(&key).await, Some(10.into()));
		neo.wait_for_confirmation(&format!("{hash:#x}"), timeout).await.unwrap();
		assert!(cache.get(&key).await.is_none());
		cache.insert(key.clone(), 10.into()).await;
		assert!(matches!(neo.wait_for_tx(hash, timeout).await, Err(NeoError::Transaction { .. })));
		let failure = neo.wait_for_tx(hash, timeout).await.unwrap_err();
		assert!(failure.to_string().contains("unexpected exception"), "{failure}");
		assert!(cache.get(&key).await.is_none());
		server.await.unwrap();
	}

	fn test_transaction(
		client: &RpcClient<HttpProvider>,
	) -> crate::neo_builder::Transaction<'_, HttpProvider> {
		crate::neo_builder::Transaction::<HttpProvider> {
			network: Some(client),
			script: vec![0x40],
			valid_until_block: 200,
			signers: vec![
				crate::builder::AccountSigner::none_hash160(
					primitive_types::H160::from_low_u64_be(7),
				)
				.unwrap()
				.into(),
			],
			witnesses: vec![crate::builder::Witness::default()],
			..Default::default()
		}
	}

	#[tokio::test]
	async fn tracking_cancelled_broadcast_checks_each_new_block_once() {
		use serde_json::json;
		let (neo, listener) = neo_with_listener().await;
		let client = neo.client().clone().interval(Duration::from_millis(5));
		let mut tx = test_transaction(&client);
		let hash = tx.tx_id().unwrap();

		// Cancel the future exactly when the server has received the request.
		tokio::time::timeout(Duration::from_secs(5), async {
			tokio::select! {
				result = tx.send_tx() => panic!("Unexpected broadcast response {result:?}"),
				request = async {
					let count = Request::read(&listener).await;
					assert_eq!(count.body["method"],"getblockcount");
					count.respond(json!(40)).await;
					Request::read(&listener).await
				} => assert_eq!(request.body["method"],"sendrawtransaction"),
			}
		})
		.await
		.unwrap();
		assert_eq!(tx.submitted_hash(), Some(hash));
		let server = async {
			for index in [40, 41] {
				let count = Request::read(&listener).await;
				assert_eq!(count.body["method"], "getblockcount");
				count.respond(json!(index + 1)).await;
				let block = Request::read(&listener).await;
				assert_eq!(block.body["method"], "getblock");
				assert_eq!(block.body["params"], json!([index, 1]));
				let entries = if index == 40 { json!([]) } else { json!([{"hash":hash}]) };
				block
					.respond(
						json!({"index":index,"merkleroot":if index==40 {TxHash::zero()} else {hash},"tx":entries}),
					)
					.await;
			}
		};
		let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
			tokio::join!(tx.track_tx_with_timeout(2, Duration::from_secs(3)), server)
		})
		.await
		.unwrap();
		assert_eq!(result.unwrap(), 41);
	}

	async fn transaction_with_broadcast_responses(
		broadcast_responses: Vec<(&'static str, String)>,
		attempts: u32,
	) -> (Result<crate::neo_protocol::RawTransaction, NeoError>, primitive_types::H256) {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let address = listener.local_addr().unwrap();
		let server = tokio::spawn(async move {
			for (status, body) in broadcast_responses {
				let count = super::test_rpc::Request::read(&listener).await;
				assert_eq!(count.body["method"], "getblockcount");
				count.respond(serde_json::json!(100)).await;
				let submit = super::test_rpc::Request::read(&listener).await;
				assert_eq!(submit.body["method"], "sendrawtransaction");
				submit.respond_raw(status, &body).await;
			}
		});

		let endpoint = url::Url::parse(&format!("http://{address}")).unwrap();
		let provider = HttpProvider::loopback(endpoint);
		let client = RpcClient::new(provider);
		let mut transaction = test_transaction(&client);
		let expected_hash = transaction.tx_id().unwrap();

		let result = send_tx_with_retry(
			&mut transaction,
			attempts,
			Duration::ZERO,
			"broadcast test transaction",
		)
		.await;

		tokio::time::timeout(Duration::from_secs(5), server)
			.await
			.unwrap_or_else(|_| panic!("expected broadcast requests did not arrive: {result:?}"))
			.unwrap();
		(result, expected_hash)
	}

	#[tokio::test]
	async fn send_retry_crossing_expiry_preserves_the_uncertain_submission() {
		use super::test_rpc::Request;
		let (neo, listener) = neo_with_listener().await;
		let mut tx = test_transaction(neo.client());
		let hash = tx.tx_id().unwrap();
		let server = async {
			let height = Request::read(&listener).await;
			assert_eq!(height.body["method"], "getblockcount");
			height.respond(200.into()).await;
			let submit = Request::read(&listener).await;
			assert_eq!(submit.body["method"], "sendrawtransaction");
			submit.respond_raw("503 Service Unavailable", "lost response").await;
			let next = Request::read(&listener).await;
			assert_eq!(next.body["method"], "getblockcount");
			next.respond(201.into()).await;
		};
		let (response, ()) = tokio::time::timeout(Duration::from_secs(5), async {
			tokio::join!(send_tx_with_retry(&mut tx, 3, Duration::ZERO, "submit"), server)
		})
		.await
		.unwrap();
		let error = response.unwrap_err();
		assert!(
			matches!(&error, NeoError::Transaction{tx_hash:Some(id),..} if id == &format!("{hash:#x}"))
		);
		assert!(error.to_string().contains("submission outcome unknown"), "{error}");
		assert!(error.to_string().contains("height 200"), "{error}");
		assert_eq!(tx.submitted_hash(), Some(hash));
		assert!(!error.is_retryable());
	}

	#[tokio::test]
	async fn send_retry_does_not_report_an_unrelated_transaction_as_success() {
		let response =
			serde_json::json!({"jsonrpc":"2.0","id":2,"result":{"hash": TxHash::zero()}});
		let (result, expected_hash) =
			transaction_with_broadcast_responses(vec![("200 OK", response.to_string())], 2).await;
		let error = result.unwrap_err();
		assert!(!error.is_retryable());
		assert!(
			matches!(error, NeoError::Transaction { tx_hash: Some(hash), .. } if hash == format!("{expected_hash:#x}"))
		);
	}

	#[tokio::test]
	async fn send_retry_preserves_the_local_id_when_the_response_is_lost() {
		let (result, expected) = transaction_with_broadcast_responses(
			vec![("503 Service Unavailable", "response lost after submission".into())],
			1,
		)
		.await;
		let (mut neo, _) = neo_with_listener().await;
		let cache = RpcCache::new_rpc_cache();
		let key = "balance:test".to_string();
		cache.insert(key.clone(), 10.into()).await;
		neo.cache = Some(cache.clone());
		let error = neo.finish_submission(result).await.unwrap_err();
		assert!(cache.get(&key).await.is_none());
		assert!(
			matches!(&error, NeoError::Transaction{tx_hash:Some(hash),..} if hash == &format!("{expected:#x}")),
			"{error}"
		);
		assert!(!error.is_retryable());
	}

	#[tokio::test]
	async fn send_retry_accepts_transactions_already_known_by_the_node() {
		for code in [-501, -503] {
			let responses = vec![
				("503 Service Unavailable", "response lost after submission".to_string()),
				(
					"200 OK",
					format!(
						r#"{{"jsonrpc":"2.0","id":4,"error":{{"code":{code},"message":"already known","data":null}}}}"#
					),
				),
			];
			let (result, expected_hash) = transaction_with_broadcast_responses(responses, 2).await;
			assert_eq!(result.unwrap().hash, expected_hash);
		}
	}

	#[tokio::test]
	async fn send_retry_classifies_node_rejection_as_transaction_error() {
		let response = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-504,"message":"Insufficient network fee","data":null}}"#;
		let (result, expected_hash) =
			transaction_with_broadcast_responses(vec![("200 OK", response.to_string())], 1).await;

		match result.unwrap_err() {
			NeoError::Transaction { tx_hash, recovery, .. } => {
				assert_eq!(tx_hash.as_deref(), Some(format!("{expected_hash:#x}").as_str()));
				assert!(!recovery.retryable);
			},
			other => panic!("expected transaction rejection, got {other:?}"),
		}
	}
	use crate::neo_types::StackItem;

	#[test]
	fn test_builder_configuration() {
		let builder = Neo::builder()
			.network(Network::TestNet)
			.timeout(Duration::from_secs(60))
			.retries(5)
			.cache(true)
			.metrics(false);

		assert_eq!(builder.config.timeout, Duration::from_secs(60));
		assert_eq!(builder.config.retries, 5);
		assert!(builder.config.cache_enabled);
		assert!(!builder.config.metrics_enabled);
	}

	#[test]
	fn network_rpc_urls_preserve_custom_paths_and_distinguish_public_networks() {
		assert_eq!(Network::MainNet.rpc_url(), "https://mainnet1.neo.coz.io:443");
		assert_eq!(Network::TestNet.rpc_url(), "https://testnet1.neo.coz.io:443");
		let endpoint = "http://localhost:10332/CaseSensitive?node=A";
		assert_eq!(Network::Custom(endpoint.into()).rpc_url(), endpoint);
	}

	#[test]
	fn endpoint_shortcut_picks_custom_network() {
		let builder = Neo::builder().endpoint("https://example.com:443");
		match &builder.network {
			Network::Custom(url) => assert_eq!(url, "https://example.com:443"),
			other => panic!("expected Network::Custom, got {other:?}"),
		}
	}

	#[test]
	fn config_setter_replaces_entire_config() {
		let cfg = SdkConfig::builder()
			.timeout(Duration::from_secs(7))
			.retries(2)
			.cache_enabled(false)
			.metrics_enabled(true)
			.build();
		let builder = Neo::builder().config(cfg.clone()).network(Network::TestNet);
		assert_eq!(builder.config.timeout, Duration::from_secs(7));
		assert_eq!(builder.config.retries, 2);
		assert!(!builder.config.cache_enabled);
		assert!(builder.config.metrics_enabled);
	}

	#[test]
	fn token_contract_hash_returns_native_hashes() {
		let neo = Token::NEO.contract_hash();
		let gas = Token::GAS.contract_hash();
		assert_eq!(<[u8; 20]>::from(neo), Token::NEO_HASH);
		assert_eq!(<[u8; 20]>::from(gas), Token::GAS_HASH);
		let custom = ScriptHash::zero();
		assert_eq!(Token::Custom(custom).contract_hash(), custom);
	}

	#[tokio::test]
	async fn invalid_connection_settings_fail_before_http() {
		let err = Neo::connect("ws://localhost:1234/not-for-http").await.unwrap_err();
		assert!(err.to_string().contains("HTTP or HTTPS"));
		for timeout in [Duration::ZERO, Duration::MAX] {
			let err = Neo::builder().timeout(timeout).build().await.unwrap_err();
			assert!(matches!(err,NeoError::Configuration {field:Some(f),..} if f=="timeout"));
		}
	}

	#[tokio::test]
	async fn connect_with_malformed_url_returns_network_error() {
		// "not-a-url" cannot be parsed as a URL, so `build()` reports a Network
		// error (the SDK treats endpoint-parse failures as a network-layer issue).
		let err = Neo::connect("not-a-url").await.unwrap_err();
		assert_eq!(err.kind(), crate::neo_error::unified::NeoErrorKind::Network);
		assert!(err.message().to_lowercase().contains("invalid"));
	}

	#[test]
	fn from_env_selects_network_without_connecting() {
		for value in [Err(std::env::VarError::NotPresent), Ok(String::new())] {
			assert!(matches!(Neo::builder_from_env_url(value).unwrap().network, Network::TestNet));
		}
		let url = "http://localhost:1234/MixedCase";
		let builder = Neo::builder_from_env_url(Ok(url.into())).unwrap();
		assert_eq!(builder.network.rpc_url(), url);
	}

	#[test]
	fn from_env_invalid_unicode_does_not_change_network() {
		let err = Neo::builder_from_env_url(Err(std::env::VarError::NotUnicode("private".into())))
			.unwrap_err();
		assert!(!err.message().contains("private"));
		assert!(
			matches!(err, NeoError::Configuration { field: Some(key), .. } if key == "NEO_RPC_URL")
		);
	}

	#[tokio::test]
	async fn from_env_with_malformed_url_yields_network_error() {
		let builder = Neo::builder_from_env_url(Ok("::::not a url::::".into())).unwrap();
		let err = builder.build().await.expect_err("malformed NEO_RPC_URL must error");
		assert_eq!(err.kind(), crate::neo_error::unified::NeoErrorKind::Network);
	}

	#[test]
	fn balance_reads_require_halted_invocations_even_with_a_populated_stack() {
		for state in ["FAULT", "NONE", "HALT"] {
			let result: InvocationResult = serde_json::from_value(serde_json::json!({
				"state": state, "stack": [{"type":"Integer","value":"42"}],
			}))
			.unwrap();
			assert_eq!(balance_item(&result, "NEO").is_ok(), state == "HALT");
		}
	}

	#[test]
	fn ambiguous_balance_stacks_are_not_cached_as_a_valid_amount() {
		let result = InvocationResult::default()
			.with_stack(vec![StackItem::Integer(42), StackItem::Integer(0)]);
		assert!(balance_item(&result, "GAS").is_err());
	}

	#[test]
	fn test_parse_balance_stack_item_u64_rejects_negative_value() {
		let item = StackItem::Integer(-1);
		let err = parse_balance_stack_item_u64(&item, "NEO").unwrap_err();

		match err {
			NeoError::Other { message, .. } => {
				assert!(message.contains("balance cannot be negative"));
			},
			other => panic!("expected balance parsing error, got {other:?}"),
		}
	}
}
