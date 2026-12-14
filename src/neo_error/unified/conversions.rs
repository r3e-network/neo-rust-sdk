//! Conversions from domain-specific SDK errors into [`NeoError`].

use super::{ErrorRecovery, NeoError};

fn wallet_err(message: impl Into<String>, hints: &[&str]) -> NeoError {
	NeoError::Wallet {
		message: message.into(),
		source: None,
		recovery: ErrorRecovery::with_suggestions(hints),
	}
}

fn tx_err(message: impl Into<String>, recovery: ErrorRecovery) -> NeoError {
	NeoError::Transaction { message: message.into(), tx_hash: None, source: None, recovery }
}

fn contract_err(
	message: impl Into<String>,
	contract: Option<&str>,
	method: Option<&str>,
	recovery: ErrorRecovery,
) -> NeoError {
	NeoError::Contract {
		message: message.into(),
		contract: contract.map(str::to_string),
		method: method.map(str::to_string),
		source: None,
		recovery,
	}
}

fn validation_err(message: impl Into<String>, field: &str, hints: &[&str]) -> NeoError {
	NeoError::Validation {
		message: message.into(),
		field: field.to_string(),
		value: None,
		recovery: ErrorRecovery::with_suggestions(hints),
	}
}

fn other_err(
	message: impl Into<String>,
	source: Option<Box<dyn std::error::Error + Send + Sync>>,
	hints: &[&str],
) -> NeoError {
	NeoError::Other {
		message: message.into(),
		source,
		recovery: ErrorRecovery::with_suggestions(hints),
	}
}

impl NeoError {
	/// Convert a provider error while preserving whether it is transient and which SDK domain it
	/// belongs to.
	pub fn provider(context: &str, err: crate::neo_clients::ProviderError) -> Self {
		use crate::neo_clients::ProviderError;

		let message = format!("{context}: {err}");
		if err.is_rate_limited() {
			let retry_after = err.retry_after();
			let mut recovery = ErrorRecovery::with_suggestions(&[
				"Retry after backing off",
				"Reduce request concurrency",
			])
			.retryable(true);
			if let Some(delay) = retry_after {
				recovery = recovery.retry_after(delay);
			}
			return NeoError::RateLimit { message, retry_after, recovery };
		}

		let retryable = err.is_retryable();
		match err {
			ProviderError::InvalidAddress => {
				validation_err(message, "address", &["Provide a valid Neo address"])
			},
			ProviderError::NnsError(_) | ProviderError::NnsNotOwned(_) => {
				validation_err(message, "name", &["Check the NNS name and ownership"])
			},
			ProviderError::TypeError(_) => {
				validation_err(message, "provider_input", &["Check the provider request values"])
			},
			ProviderError::InvalidPassword | ProviderError::SignerUnavailable => {
				wallet_err(message, &["Check wallet credentials and signer setup"])
			},
			ProviderError::CryptoError(crypto_err) => NeoError::Wallet {
				message,
				source: Some(Box::new(crypto_err)),
				recovery: ErrorRecovery::with_suggestions(&[
					"Check wallet credentials and signer setup",
				]),
			},
			ProviderError::UnsupportedRPC
			| ProviderError::UnsupportedNodeClient
			| ProviderError::ProtocolNotFound
			| ProviderError::NetworkNotFound => NeoError::Configuration {
				message,
				field: Some("provider".to_string()),
				recovery: ErrorRecovery::with_suggestions(&[
					"Use an endpoint that supports the requested RPC operation",
				]),
			},
			error @ (ProviderError::HTTPError(_) | ProviderError::JsonRpcError(_)) => {
				NeoError::Network {
					message,
					source: Some(Box::new(error)),
					recovery: ErrorRecovery::with_suggestions(&[
						"Check network connectivity and the RPC endpoint",
					])
					.retryable(retryable),
				}
			},
			error => NeoError::Other {
				message,
				source: Some(Box::new(error)),
				recovery: ErrorRecovery::new().retryable(retryable),
			},
		}
	}
}

/// Convert legacy `Neo3Error` values into the unified error type.
///
/// This is a best-effort mapping intended to ease migration for callers that
/// still receive `Neo3Error` from lower-level APIs.
#[allow(deprecated)]
impl From<crate::neo_error::Neo3Error> for NeoError {
	fn from(err: crate::neo_error::Neo3Error) -> Self {
		use crate::neo_error::{Neo3Error, NetworkError, TransactionError};

		match err {
			Neo3Error::Network(network_error) => match network_error {
				NetworkError::Provider(source) => NeoError::from(*source),
				NetworkError::RateLimitExceeded => NeoError::RateLimit {
					message: network_error.to_string(),
					retry_after: None,
					recovery: ErrorRecovery::with_suggestions(&["Retry after a short delay"])
						.retryable(true),
				},
				NetworkError::Timeout => NeoError::Timeout {
					duration: std::time::Duration::from_secs(0),
					operation: network_error.to_string(),
					recovery: ErrorRecovery::with_suggestions(&[
						"Retry the operation or increase the timeout",
					])
					.retryable(true),
				},
				NetworkError::Http(source) => {
					NeoError::from(crate::neo_clients::ProviderError::HTTPError(source.into()))
				},
				NetworkError::RpcError { code, message } => {
					NeoError::from(crate::neo_clients::ProviderError::JsonRpcError(
						crate::neo_clients::JsonRpcError {
							code: i64::from(code),
							message,
							data: None,
						},
					))
				},
				other => NeoError::Network {
					message: other.to_string(),
					recovery: ErrorRecovery::new().retryable(other.is_retryable()),
					source: Some(Box::new(other)),
				},
			},
			Neo3Error::Wallet(wallet_error) => wallet_err(wallet_error.to_string(), &[]),
			Neo3Error::Transaction(tx_error) => match tx_error {
				TransactionError::InsufficientFunds { required, available } => {
					NeoError::InsufficientFunds {
						required: required.to_string(),
						available: available.to_string(),
						token: "unknown".to_string(),
						recovery: ErrorRecovery::with_suggestions(&["Check the account balance"])
							.retryable(false),
					}
				},
				_ => tx_err(tx_error.to_string(), ErrorRecovery::new()),
			},
			Neo3Error::Contract(contract_error) => {
				contract_err(contract_error.to_string(), None, None, ErrorRecovery::new())
			},
			Neo3Error::Config(message) => {
				NeoError::Configuration { message, field: None, recovery: ErrorRecovery::new() }
			},
			Neo3Error::Crypto(crypto_error) => other_err(crypto_error.to_string(), None, &[]),
			Neo3Error::Serialization(serialization_error) => {
				other_err(serialization_error.to_string(), None, &[])
			},
			Neo3Error::Generic { message } | Neo3Error::UnsupportedOperation(message) => {
				other_err(message, None, &[])
			},
		}
	}
}

impl From<crate::neo_crypto::CryptoError> for NeoError {
	fn from(err: crate::neo_crypto::CryptoError) -> Self {
		use crate::neo_crypto::CryptoError;
		match &err {
			CryptoError::InvalidPassphrase(msg) => wallet_err(
				format!("Invalid passphrase: {msg}"),
				&["Check that the password is correct", "Ensure the wallet file is not corrupted"],
			),
			CryptoError::InvalidPrivateKey | CryptoError::InvalidPublicKey => wallet_err(
				err.to_string(),
				&["Verify the key format is correct", "Ensure the key was not truncated"],
			),
			CryptoError::SigningError | CryptoError::SignatureVerificationError => tx_err(
				err.to_string(),
				ErrorRecovery::with_suggestions(&["Verify the signing key is correct"]),
			),
			CryptoError::DecryptionError(msg) => wallet_err(
				format!("Decryption failed: {msg}"),
				&[
					"Check that the password is correct",
					"Ensure the encrypted data is not corrupted",
				],
			),
			_ => other_err(err.to_string(), None, &[]),
		}
	}
}

impl From<crate::neo_wallets::WalletError> for NeoError {
	fn from(err: crate::neo_wallets::WalletError) -> Self {
		use crate::neo_wallets::WalletError;
		match &err {
			WalletError::NoKeyPair => wallet_err(
				"No key pair available",
				&[
					"Import a private key or create a new account",
					"Decrypt the wallet if it is encrypted",
				],
			),
			WalletError::NoDefaultAccount => wallet_err(
				"No default account set",
				&[
					"Set a default account using set_default_account()",
					"Add an account to the wallet first",
				],
			),
			WalletError::NoAccounts => wallet_err(
				"Wallet has no accounts",
				&["Create a new account", "Import an existing account"],
			),
			WalletError::DecryptionError(msg) => wallet_err(
				format!("Decryption failed: {msg}"),
				&["Verify the password is correct", "Check if the wallet file is corrupted"],
			),
			WalletError::AccountState(msg) => {
				wallet_err(format!("Account state error: {msg}"), &[])
			},
			WalletError::FileError(msg) => wallet_err(
				format!("File operation failed: {msg}"),
				&["Check file permissions", "Verify the file path is correct"],
			),
			_ => wallet_err(err.to_string(), &[]),
		}
	}
}

impl From<crate::neo_builder::BuilderError> for NeoError {
	fn from(err: crate::neo_builder::BuilderError) -> Self {
		use crate::neo_builder::BuilderError;
		match &err {
			BuilderError::SignerConfiguration(msg) => tx_err(
				format!("Signer configuration error: {msg}"),
				ErrorRecovery::with_suggestions(&[
					"Verify signer accounts are valid",
					"Check signer scopes are appropriate",
				]),
			),
			BuilderError::TransactionConfiguration(msg) => tx_err(
				format!("Transaction configuration error: {msg}"),
				ErrorRecovery::with_suggestions(&[
					"Review transaction parameters",
					"Ensure all required fields are set",
				]),
			),
			BuilderError::TooManySigners(msg) => tx_err(
				format!("Too many signers: {msg}"),
				ErrorRecovery::with_suggestions(&["Reduce the number of signers"])
					.doc("https://docs.neo.org/docs/n3/foundation/Transactions"),
			),
			BuilderError::InvalidScript(msg) => tx_err(
				format!("Invalid script: {msg}"),
				ErrorRecovery::with_suggestions(&[
					"Verify the script is correctly formatted",
					"Check for invalid opcodes",
				]),
			),
			_ => tx_err(err.to_string(), ErrorRecovery::new()),
		}
	}
}

impl From<crate::neo_builder::TransactionError> for NeoError {
	fn from(err: crate::neo_builder::TransactionError) -> Self {
		use crate::neo_builder::TransactionError;
		match &err {
			TransactionError::TrackingTimeout { hash, .. }
			| TransactionError::TransactionExpired { hash, .. }
			| TransactionError::NotIncluded { hash, .. }
			| TransactionError::TransactionChanged { submitted: hash, .. }
			| TransactionError::BroadcastHashMismatch { expected: hash, .. } => NeoError::Transaction {
				message: err.to_string(),
				tx_hash: Some(format!("{hash:#x}")),
				source: Some(Box::new(err)),
				recovery: ErrorRecovery::with_suggestions(&[
					"Check the submitted hash before creating another transaction",
				]),
			},
			TransactionError::NoSigners => tx_err(
				"Transaction has no signers",
				ErrorRecovery::with_suggestions(&[
					"Add at least one signer to the transaction",
					"Use set_signers() or add_signer()",
				]),
			),
			TransactionError::NoScript | TransactionError::EmptyScript => tx_err(
				"Transaction has no script",
				ErrorRecovery::with_suggestions(&[
					"Set the transaction script using set_script()",
					"Build a script using ScriptBuilder",
				]),
			),
			TransactionError::InsufficientFunds => NeoError::InsufficientFunds {
				required: "unknown".to_string(),
				available: "unknown".to_string(),
				token: "GAS".to_string(),
				recovery: ErrorRecovery::with_suggestions(&[
					"Check account balance",
					"Acquire more GAS tokens",
				])
				.retryable(false),
			},
			TransactionError::TxTooLarge => tx_err(
				"Transaction exceeds maximum size",
				ErrorRecovery::with_suggestions(&[
					"Split the transaction into smaller parts",
					"Reduce the script size",
				]),
			),
			_ => tx_err(err.to_string(), ErrorRecovery::new()),
		}
	}
}

impl From<crate::neo_contract::ContractError> for NeoError {
	fn from(err: crate::neo_contract::ContractError) -> Self {
		use crate::neo_contract::ContractError;
		match &err {
			ContractError::InvalidNeoName(name) => contract_err(
				format!("Invalid NNS name: {name}"),
				Some("NameService"),
				None,
				ErrorRecovery::with_suggestions(&[
					"Check the domain name format",
					"Ensure the name follows NNS naming rules",
				]),
			),
			ContractError::UnresolvableDomainName(name) => contract_err(
				format!("Cannot resolve domain: {name}"),
				Some("NameService"),
				Some("resolve"),
				ErrorRecovery::with_suggestions(&[
					"Verify the domain is registered",
					"Check if the domain has expired",
				]),
			),
			ContractError::InvocationFailed(msg) => contract_err(
				format!("Contract invocation failed: {msg}"),
				None,
				None,
				ErrorRecovery::with_suggestions(&[
					"Check contract parameters",
					"Verify the contract is deployed",
				])
				.retryable(false),
			),
			ContractError::ProviderNotSet(msg) => NeoError::Configuration {
				message: format!("Provider not configured: {msg}"),
				field: Some("provider".to_string()),
				recovery: ErrorRecovery::with_suggestions(&[
					"Set an RPC provider before calling contract methods",
					"Use with_provider() to configure the client",
				]),
			},
			_ => contract_err(err.to_string(), None, None, ErrorRecovery::new()),
		}
	}
}

impl From<crate::neo_types::TypeError> for NeoError {
	fn from(err: crate::neo_types::TypeError) -> Self {
		use crate::neo_types::TypeError;
		match &err {
			TypeError::InvalidAddress => validation_err(
				"Invalid Neo address",
				"address",
				&[
					"Check the address format (should start with 'N')",
					"Verify the address checksum",
				],
			),
			TypeError::InvalidPrivateKey | TypeError::InvalidPublicKey => validation_err(
				err.to_string(),
				"key",
				&[
					"Verify the key format",
					"Check key length (32 bytes for private, 33/65 for public)",
				],
			),
			TypeError::InvalidFormat(msg) => {
				validation_err(format!("Invalid format: {msg}"), "data", &["Check the data format"])
			},
			TypeError::NumericOverflow => {
				validation_err("Numeric overflow", "number", &["Use a smaller value"])
			},
			_ => other_err(err.to_string(), None, &[]),
		}
	}
}

impl From<crate::codec::CodecError> for NeoError {
	fn from(err: crate::codec::CodecError) -> Self {
		match err {
			crate::codec::CodecError::InvalidPassphrase(message) => wallet_err(
				format!("Invalid passphrase: {message}"),
				&["Verify the wallet passphrase"],
			),
			other => validation_err(
				other.to_string(),
				"encoded_data",
				&["Verify the encoded data format"],
			),
		}
	}
}

impl From<crate::neo_clients::ProviderError> for NeoError {
	fn from(err: crate::neo_clients::ProviderError) -> Self {
		NeoError::provider("provider request failed", err)
	}
}

impl From<std::io::Error> for NeoError {
	fn from(err: std::io::Error) -> Self {
		other_err(
			format!("IO error: {err}"),
			Some(Box::new(err)),
			&["Check file permissions", "Verify the path exists"],
		)
	}
}

impl From<hex::FromHexError> for NeoError {
	fn from(err: hex::FromHexError) -> Self {
		validation_err(
			format!("Invalid hex string: {err}"),
			"hex",
			&[
				"Ensure the string contains only hex characters (0-9, a-f)",
				"Check for correct string length",
			],
		)
	}
}

impl From<serde_json::Error> for NeoError {
	fn from(err: serde_json::Error) -> Self {
		other_err(
			format!("JSON error: {err}"),
			Some(Box::new(err)),
			&["Check JSON format and structure"],
		)
	}
}

impl From<crate::neo_fs::NeoFSError> for NeoError {
	fn from(err: crate::neo_fs::NeoFSError) -> Self {
		use crate::neo_fs::NeoFSError;
		match &err {
			NeoFSError::ConnectionError(msg) => NeoError::Network {
				message: format!("NeoFS connection error: {msg}"),
				source: None,
				recovery: ErrorRecovery::with_suggestions(&["Check NeoFS endpoint connectivity"])
					.retryable(true),
			},
			NeoFSError::AuthenticationError(msg) => wallet_err(
				format!("NeoFS authentication error: {msg}"),
				&["Verify NeoFS credentials", "Check that the session token is valid"],
			),
			NeoFSError::PermissionDenied(msg) => contract_err(
				format!("NeoFS permission denied: {msg}"),
				Some("NeoFS"),
				None,
				ErrorRecovery::with_suggestions(&[
					"Check container ACL settings",
					"Verify the bearer token has sufficient permissions",
				]),
			),
			NeoFSError::NotFound(msg) => other_err(
				format!("NeoFS resource not found: {msg}"),
				None,
				&["Verify the container or object ID is correct"],
			),
			NeoFSError::Timeout(msg) => NeoError::Timeout {
				duration: std::time::Duration::from_secs(0),
				operation: format!("NeoFS: {msg}"),
				recovery: ErrorRecovery::with_suggestions(&[
					"Increase timeout or retry the operation",
				])
				.retryable(true),
			},
			_ => other_err(err.to_string(), None, &[]),
		}
	}
}

impl From<crate::neo_protocol::ProtocolError> for NeoError {
	fn from(err: crate::neo_protocol::ProtocolError) -> Self {
		use crate::neo_protocol::ProtocolError;
		match &err {
			ProtocolError::RpcResponse { error } => NeoError::Network {
				message: format!("RPC response error: {error}"),
				source: None,
				recovery: ErrorRecovery::with_suggestions(&["Check the RPC request parameters"])
					.retryable(true),
			},
			ProtocolError::InvocationFaultState { error } => contract_err(
				format!("VM fault: {error}"),
				None,
				None,
				ErrorRecovery::with_suggestions(&[
					"Check contract parameters and state",
					"Verify the contract is deployed on the target network",
				]),
			),
			ProtocolError::ClientConnection { message } => NeoError::Network {
				message: format!("Client connection error: {message}"),
				source: None,
				recovery: ErrorRecovery::with_suggestions(&["Check network connectivity"])
					.retryable(true),
			},
			ProtocolError::IllegalState { message } => {
				other_err(format!("Illegal state: {message}"), None, &[])
			},
			_ => other_err(err.to_string(), None, &[]),
		}
	}
}
