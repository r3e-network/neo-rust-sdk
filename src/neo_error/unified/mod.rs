#![deny(missing_docs)]
//! Unified error handling system for improved developer experience
//!
//! This module provides a hierarchical error system with context,
//! recovery suggestions, and better error messages.

use std::fmt;
use thiserror::Error;

mod conversions;
#[cfg(test)]
mod tests;

/// Unified error type for the entire Neo SDK
///
/// Provides consistent error handling with context and recovery suggestions.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum NeoError {
	/// Network / RPC transport failure.
	#[error("Network error: {message}")]
	Network {
		/// Human-readable description of the failure (sans source error).
		message: String,
		/// Underlying transport error, if any (`reqwest`, JSON-RPC, etc.).
		#[source]
		source: Option<Box<dyn std::error::Error + Send + Sync>>,
		/// Recovery hints (retryable flag, suggested actions, doc links).
		recovery: ErrorRecovery,
	},

	/// Wallet / account / key-material problem.
	#[error("Wallet error: {message}")]
	Wallet {
		/// Human-readable description.
		message: String,
		/// Underlying wallet/crypto error, if any.
		#[source]
		source: Option<Box<dyn std::error::Error + Send + Sync>>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Smart-contract invocation problem (missing method, VM fault, …).
	#[error("Contract error: {message}")]
	Contract {
		/// Human-readable description.
		message: String,
		/// Contract hash (hex) the failure was associated with, if known.
		contract: Option<String>,
		/// Contract method name the failure was associated with, if known.
		method: Option<String>,
		/// Underlying error, if any.
		#[source]
		source: Option<Box<dyn std::error::Error + Send + Sync>>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Transaction construction, signing, or submission failure.
	#[error("Transaction failed: {message}")]
	Transaction {
		/// Human-readable description.
		message: String,
		/// Transaction hash (hex) involved in the failure, if known.
		tx_hash: Option<String>,
		/// Underlying error, if any.
		#[source]
		source: Option<Box<dyn std::error::Error + Send + Sync>>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Bad SDK/client configuration.
	#[error("Configuration error: {message}")]
	Configuration {
		/// Human-readable description.
		message: String,
		/// Name of the offending configuration field, if applicable.
		field: Option<String>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// User-supplied input validation failure.
	#[error("Validation error: {message}")]
	Validation {
		/// Human-readable description.
		message: String,
		/// Name of the offending input field.
		field: String,
		/// Offending value (when safe to echo back).
		value: Option<String>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Account balance is too low for the requested operation.
	#[error("Insufficient funds: need {required} but have {available}")]
	InsufficientFunds {
		/// Required amount, formatted for display.
		required: String,
		/// Available amount, formatted for display.
		available: String,
		/// Token symbol or contract identifier.
		token: String,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Operation exceeded its deadline.
	#[error("Operation timed out after {duration:?}")]
	Timeout {
		/// How long the operation was waited on before giving up.
		duration: std::time::Duration,
		/// Name of the operation that timed out.
		operation: String,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Provider applied a rate limit.
	#[error("Rate limit exceeded: {message}")]
	RateLimit {
		/// Human-readable description.
		message: String,
		/// Suggested wait duration before retrying, if the provider returned one.
		retry_after: Option<std::time::Duration>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},

	/// Uncategorised / future-compatible bucket.
	#[error("{message}")]
	Other {
		/// Human-readable description.
		message: String,
		/// Underlying error, if any.
		#[source]
		source: Option<Box<dyn std::error::Error + Send + Sync>>,
		/// Recovery hints.
		recovery: ErrorRecovery,
	},
}

/// Error recovery suggestions
#[derive(Debug, Clone, Default)]
pub struct ErrorRecovery {
	/// Suggested actions to recover from the error
	pub suggestions: Vec<String>,
	/// Whether the operation can be retried
	pub retryable: bool,
	/// Recommended retry delay if retryable
	pub retry_after: Option<std::time::Duration>,
	/// Links to documentation
	pub docs: Vec<String>,
}

impl ErrorRecovery {
	/// Create a new recovery suggestion
	pub fn new() -> Self {
		Self::default()
	}

	pub(super) fn with_suggestions(hints: &[&str]) -> Self {
		Self { suggestions: hints.iter().map(|s| (*s).to_string()).collect(), ..Self::default() }
	}

	/// Add a suggestion
	#[must_use]
	pub fn suggest(mut self, suggestion: impl Into<String>) -> Self {
		self.suggestions.push(suggestion.into());
		self
	}

	/// Mark as retryable
	#[must_use]
	pub fn retryable(mut self, retryable: bool) -> Self {
		self.retryable = retryable;
		self
	}

	/// Set retry delay
	#[must_use]
	pub fn retry_after(mut self, duration: std::time::Duration) -> Self {
		self.retry_after = Some(duration);
		self.retryable = true;
		self
	}

	/// Add documentation link
	#[must_use]
	pub fn doc(mut self, link: impl Into<String>) -> Self {
		self.docs.push(link.into());
		self
	}
}

impl fmt::Display for ErrorRecovery {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		if !self.suggestions.is_empty() {
			writeln!(f, "\n💡 Suggestions:")?;
			for suggestion in &self.suggestions {
				writeln!(f, "   • {}", suggestion)?;
			}
		}

		if self.retryable {
			write!(f, "\n🔄 This operation can be retried")?;
			if let Some(duration) = self.retry_after {
				write!(f, " after {:?}", duration)?;
			}
			writeln!(f)?;
		}

		if !self.docs.is_empty() {
			writeln!(f, "\n📚 See documentation:")?;
			for doc in &self.docs {
				writeln!(f, "   • {}", doc)?;
			}
		}

		Ok(())
	}
}

/// Result type alias for Neo operations
pub type Result<T> = std::result::Result<T, NeoError>;

/// AWS-SDK-style metadata accessor for SDK errors.
///
/// This trait mirrors `aws_smithy_types::error::metadata::ProvideErrorMetadata`
/// from the AWS Rust SDK, giving callers a stable, vendor-neutral way to
/// extract a short error `code()` and human-readable `message()` for logging,
/// telemetry, and structured error reporting — without having to match on
/// every `#[non_exhaustive]` variant.
///
/// # Example
///
/// ```
/// use neo3::neo_error::unified::{NeoError, ProvideErrorMetadata};
///
/// let err = NeoError::network("connect", "boom");
/// assert_eq!(ProvideErrorMetadata::code(&err), Some("Network"));
/// assert!(ProvideErrorMetadata::message(&err).is_some());
/// ```
pub trait ProvideErrorMetadata {
	/// Returns a short, stable identifier for this error (e.g. `"Network"`,
	/// `"RateLimit"`). Returns `None` only if no classification is available
	/// — every variant of [`NeoError`] produces a `Some`.
	fn code(&self) -> Option<&str>;

	/// Returns the human-readable error message (without source chain or
	/// recovery hints). Returns `None` only if no message is available.
	fn message(&self) -> Option<&str>;
}

impl ProvideErrorMetadata for NeoError {
	fn code(&self) -> Option<&str> {
		Some(match self.kind() {
			NeoErrorKind::Network => "Network",
			NeoErrorKind::Wallet => "Wallet",
			NeoErrorKind::Contract => "Contract",
			NeoErrorKind::Transaction => "Transaction",
			NeoErrorKind::Configuration => "Configuration",
			NeoErrorKind::Validation => "Validation",
			NeoErrorKind::InsufficientFunds => "InsufficientFunds",
			NeoErrorKind::Timeout => "Timeout",
			NeoErrorKind::RateLimit => "RateLimit",
			NeoErrorKind::Other => "Other",
		})
	}

	fn message(&self) -> Option<&str> {
		Some(NeoError::message(self))
	}
}

/// Coarse classification of [`NeoError`] variants, modeled after the
/// AWS SDK's `ProvideErrorMetadata` / `ErrorKind` accessors.
///
/// Use this to route errors into telemetry buckets, structured logs, or
/// retry decisions without depending on the exact enum variant layout
/// (which is `#[non_exhaustive]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NeoErrorKind {
	/// Transport / RPC / connectivity failure.
	Network,
	/// Wallet, key material, or account-state problem.
	Wallet,
	/// Smart-contract invocation problem (VM fault, missing method, …).
	Contract,
	/// Transaction construction, signing, or submission problem.
	Transaction,
	/// Bad client/SDK configuration.
	Configuration,
	/// User-input validation failure.
	Validation,
	/// Account balance is too low for the requested operation.
	InsufficientFunds,
	/// Operation exceeded its deadline.
	Timeout,
	/// Provider applied a rate limit.
	RateLimit,
	/// Uncategorised / future-compatible bucket.
	Other,
}

impl NeoError {
	/// Returns the coarse [`NeoErrorKind`] for this error.
	///
	/// Stable across non-exhaustive variant additions — prefer this in
	/// `match` arms over destructuring the enum directly.
	pub fn kind(&self) -> NeoErrorKind {
		match self {
			NeoError::Network { .. } => NeoErrorKind::Network,
			NeoError::Wallet { .. } => NeoErrorKind::Wallet,
			NeoError::Contract { .. } => NeoErrorKind::Contract,
			NeoError::Transaction { .. } => NeoErrorKind::Transaction,
			NeoError::Configuration { .. } => NeoErrorKind::Configuration,
			NeoError::Validation { .. } => NeoErrorKind::Validation,
			NeoError::InsufficientFunds { .. } => NeoErrorKind::InsufficientFunds,
			NeoError::Timeout { .. } => NeoErrorKind::Timeout,
			NeoError::RateLimit { .. } => NeoErrorKind::RateLimit,
			NeoError::Other { .. } => NeoErrorKind::Other,
		}
	}

	/// Returns the recovery hints attached to the error, if any.
	pub fn recovery(&self) -> &ErrorRecovery {
		match self {
			NeoError::Network { recovery, .. }
			| NeoError::Wallet { recovery, .. }
			| NeoError::Contract { recovery, .. }
			| NeoError::Transaction { recovery, .. }
			| NeoError::Configuration { recovery, .. }
			| NeoError::Validation { recovery, .. }
			| NeoError::InsufficientFunds { recovery, .. }
			| NeoError::Timeout { recovery, .. }
			| NeoError::RateLimit { recovery, .. }
			| NeoError::Other { recovery, .. } => recovery,
		}
	}

	/// Whether the underlying operation can sensibly be retried.
	///
	/// Mirrors `aws-smithy-runtime-api::client::retries::classifiers::RetryAction`
	/// — returns `true` for transient failures (timeouts, rate limits, network
	/// blips, RPC 5xx), `false` for deterministic failures (validation, signing,
	/// insufficient funds).
	pub fn is_retryable(&self) -> bool {
		matches!(self, NeoError::RateLimit { .. } | NeoError::Timeout { .. })
			|| self.recovery().retryable
	}

	/// Suggested delay before retry, if the error carries one.
	pub fn retry_after(&self) -> Option<std::time::Duration> {
		match self {
			NeoError::RateLimit { retry_after, .. } => retry_after.or(self.recovery().retry_after),
			_ => self.recovery().retry_after,
		}
	}

	/// Returns the human-readable message portion of the error (no source / recovery).
	pub fn message(&self) -> &str {
		match self {
			NeoError::Network { message, .. }
			| NeoError::Wallet { message, .. }
			| NeoError::Contract { message, .. }
			| NeoError::Transaction { message, .. }
			| NeoError::Configuration { message, .. }
			| NeoError::Validation { message, .. }
			| NeoError::Timeout { operation: message, .. }
			| NeoError::RateLimit { message, .. }
			| NeoError::Other { message, .. } => message,
			NeoError::InsufficientFunds { token, .. } => token,
		}
	}
}

/// Convenience constructors used by the high-level `sdk` module to keep call
/// sites concise. Each helper attaches the most common recovery hints for the
/// situation so callers don't repeat the same boilerplate.
impl NeoError {
	/// Construct a [`NeoError::Network`] from any `Display`-able source error.
	///
	/// Marks the failure retryable and includes generic connectivity hints —
	/// matches the AWS SDK convention where transport failures are retryable
	/// by default.
	pub fn network<E: fmt::Display>(context: &str, err: E) -> Self {
		NeoError::Network {
			message: format!("{context}: {err}"),
			source: None,
			recovery: ErrorRecovery::with_suggestions(&[
				"Check network connectivity",
				"Verify the RPC endpoint is accessible",
			])
			.retryable(true),
		}
	}

	/// Construct a [`NeoError::Transaction`] from any `Display`-able source error.
	pub fn transaction<E: fmt::Display>(context: &str, err: E) -> Self {
		NeoError::Transaction {
			message: format!("{context}: {err}"),
			tx_hash: None,
			source: None,
			recovery: ErrorRecovery::new(),
		}
	}

	/// Construct a [`NeoError::Contract`] error tagged with the contract hash and method.
	pub fn contract<E: fmt::Display>(
		context: &str,
		contract: Option<String>,
		method: Option<String>,
		err: E,
	) -> Self {
		NeoError::Contract {
			message: format!("{context}: {err}"),
			contract,
			method,
			source: None,
			recovery: ErrorRecovery::new(),
		}
	}

	/// Construct a [`NeoError::Validation`] error for an invalid input value.
	pub fn validation<V: Into<String>>(field: &str, value: Option<V>, message: &str) -> Self {
		NeoError::Validation {
			message: message.to_string(),
			field: field.to_string(),
			value: value.map(Into::into),
			recovery: ErrorRecovery::with_suggestions(&["Check the input value"]),
		}
	}

	/// Construct a [`NeoError::Wallet`] error from any `Display`-able source error.
	pub fn wallet<E: fmt::Display>(context: &str, err: E) -> Self {
		NeoError::Wallet {
			message: format!("{context}: {err}"),
			source: None,
			recovery: ErrorRecovery::new(),
		}
	}
}

/// Builder for creating detailed errors with context
pub struct ErrorBuilder {
	kind: NeoErrorKind,
	message: String,
	source: Option<Box<dyn std::error::Error + Send + Sync>>,
	recovery: ErrorRecovery,
	contract: Option<String>,
	method: Option<String>,
}

impl ErrorBuilder {
	fn new(kind: NeoErrorKind, message: impl Into<String>) -> Self {
		Self {
			kind,
			message: message.into(),
			source: None,
			recovery: ErrorRecovery::default(),
			contract: None,
			method: None,
		}
	}

	/// Create a network error
	pub fn network(message: impl Into<String>) -> Self {
		Self::new(NeoErrorKind::Network, message)
	}

	/// Create a wallet error
	pub fn wallet(message: impl Into<String>) -> Self {
		Self::new(NeoErrorKind::Wallet, message)
	}

	/// Create a contract error
	pub fn contract(message: impl Into<String>) -> Self {
		Self::new(NeoErrorKind::Contract, message)
	}

	/// Add source error
	#[must_use]
	pub fn source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
		self.source = Some(Box::new(source));
		self
	}

	/// Add contract context
	#[must_use]
	pub fn with_contract(mut self, contract: impl Into<String>) -> Self {
		self.contract = Some(contract.into());
		self
	}

	/// Add method context
	#[must_use]
	pub fn with_method(mut self, method: impl Into<String>) -> Self {
		self.method = Some(method.into());
		self
	}

	/// Add recovery suggestion
	#[must_use]
	pub fn suggest(mut self, suggestion: impl Into<String>) -> Self {
		self.recovery = self.recovery.suggest(suggestion);
		self
	}

	/// Mark as retryable
	#[must_use]
	pub fn retryable(mut self) -> Self {
		self.recovery = self.recovery.retryable(true);
		self
	}

	/// Build the error
	pub fn build(self) -> NeoError {
		match self.kind {
			NeoErrorKind::Network => NeoError::Network {
				message: self.message,
				source: self.source,
				recovery: self.recovery,
			},
			NeoErrorKind::Wallet => NeoError::Wallet {
				message: self.message,
				source: self.source,
				recovery: self.recovery,
			},
			NeoErrorKind::Contract => NeoError::Contract {
				message: self.message,
				contract: self.contract,
				method: self.method,
				source: self.source,
				recovery: self.recovery,
			},
			_ => NeoError::Other {
				message: self.message,
				source: self.source,
				recovery: self.recovery,
			},
		}
	}
}

/// Extension trait for adding context to errors
pub trait ErrorContextExt {
	/// Add context to this error
	fn context(self, message: impl Into<String>) -> NeoError;

	/// Add recovery suggestions
	fn recover(self, suggestion: impl Into<String>) -> NeoError;
}

impl<E> ErrorContextExt for E
where
	E: std::error::Error + Send + Sync + 'static,
{
	fn context(self, message: impl Into<String>) -> NeoError {
		NeoError::Other {
			message: message.into(),
			source: Some(Box::new(self)),
			recovery: ErrorRecovery::default(),
		}
	}

	fn recover(self, suggestion: impl Into<String>) -> NeoError {
		NeoError::Other {
			message: self.to_string(),
			source: Some(Box::new(self)),
			recovery: ErrorRecovery::new().suggest(suggestion),
		}
	}
}
