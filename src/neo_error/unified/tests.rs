use super::*;

#[test]
fn test_error_builder() {
	let error = ErrorBuilder::network("Connection failed")
		.suggest("Check your internet connection")
		.suggest("Try a different RPC endpoint")
		.retryable()
		.build();

	match error {
		NeoError::Network { recovery, .. } => {
			assert_eq!(recovery.suggestions.len(), 2);
			assert!(recovery.retryable);
		},
		_ => panic!("Wrong error type"),
	}
}

#[test]
fn test_error_display() {
	let error = NeoError::InsufficientFunds {
		required: "100 GAS".to_string(),
		available: "50 GAS".to_string(),
		token: "GAS".to_string(),
		recovery: ErrorRecovery::new()
			.suggest("Acquire more GAS tokens")
			.suggest("Reduce the transaction amount")
			.doc("https://docs.neo.org/tokens/gas"),
	};

	let display = format!("{}", error);
	assert!(display.contains("Insufficient funds"));
	assert!(display.contains("need 100 GAS but have 50 GAS"));
}

#[test]
fn kind_returns_stable_variant_classification() {
	let err = NeoError::network("connect", "boom");
	assert_eq!(err.kind(), NeoErrorKind::Network);
	assert!(err.is_retryable());

	let err = NeoError::validation("amount", Some("-1"), "must be positive");
	assert_eq!(err.kind(), NeoErrorKind::Validation);
	assert!(!err.is_retryable());
}

#[test]
#[allow(deprecated)]
fn legacy_network_conversion_preserves_retry_classification() {
	use crate::neo_error::{Neo3Error, NetworkError};
	for (error, retryable) in [
		(NetworkError::InvalidResponse("malformed".into()), false),
		(NetworkError::RpcError { code: -32602, message: "invalid params".into() }, false),
		(NetworkError::RpcError { code: 429, message: "throttled".into() }, true),
		(NetworkError::ConnectionFailed("offline".into()), true),
	] {
		assert_eq!(error.is_retryable(), retryable);
		let unified = NeoError::from(Neo3Error::Network(error));
		assert_eq!(unified.is_retryable(), retryable);
	}
}

#[test]
fn provider_conversion_preserves_retry_and_domain_classification() {
	let invalid_address = NeoError::from(crate::neo_clients::ProviderError::InvalidAddress);
	assert_eq!(invalid_address.kind(), NeoErrorKind::Validation);
	assert!(!invalid_address.is_retryable());

	let rate_limited = NeoError::from(crate::neo_clients::ProviderError::JsonRpcError(
		crate::neo_clients::JsonRpcError {
			code: 429,
			message: "too many requests".to_string(),
			data: None,
		},
	));
	assert_eq!(rate_limited.kind(), NeoErrorKind::RateLimit);
	assert!(rate_limited.is_retryable());

	let rate_limited = NeoError::from(crate::neo_clients::ProviderError::JsonRpcError(
		crate::neo_clients::JsonRpcError {
			code: 429,
			message: "too many requests".to_string(),
			data: Some(serde_json::json!({ "rate": { "backoff_seconds": 2 } })),
		},
	));
	assert_eq!(rate_limited.retry_after(), Some(std::time::Duration::from_secs(2)));
}

#[test]
fn provider_debug_redacts_json_rpc_data_through_unified_error() {
	let error = NeoError::from(crate::neo_clients::ProviderError::JsonRpcError(
		crate::neo_clients::JsonRpcError {
			code: -32000,
			message: "provider rejected request".to_string(),
			data: Some(serde_json::json!({ "token": "super-secret" })),
		},
	));

	let debug = format!("{error:?}");
	assert!(debug.contains("provider rejected request"));
	assert!(!debug.contains("super-secret"));
}

#[test]
fn codec_errors_convert_into_the_unified_boundary() {
	let malformed =
		NeoError::from(crate::codec::CodecError::InvalidEncoding("truncated payload".to_string()));
	assert_eq!(malformed.kind(), NeoErrorKind::Validation);
	assert!(!malformed.is_retryable());

	let passphrase = NeoError::from(crate::codec::CodecError::InvalidPassphrase(
		"decryption failed".to_string(),
	));
	assert_eq!(passphrase.kind(), NeoErrorKind::Wallet);
}

#[test]
fn retry_after_round_trips_for_rate_limit() {
	let err = NeoError::RateLimit {
		message: "throttled".to_string(),
		retry_after: Some(std::time::Duration::from_secs(2)),
		recovery: ErrorRecovery::new(),
	};
	assert!(err.is_retryable());
	assert_eq!(err.retry_after(), Some(std::time::Duration::from_secs(2)));
}

#[test]
fn convenience_constructors_attach_recovery_hints() {
	let err = NeoError::contract(
		"invoke failed",
		Some("abc".into()),
		Some("transfer".into()),
		"vm fault",
	);
	match err {
		NeoError::Contract { contract, method, .. } => {
			assert_eq!(contract.as_deref(), Some("abc"));
			assert_eq!(method.as_deref(), Some("transfer"));
		},
		other => panic!("expected Contract variant, got {other:?}"),
	}
}

#[test]
fn provide_error_metadata_exposes_code_and_message() {
	let cases: &[(&str, NeoError)] = &[
		("Network", NeoError::network("connect", "boom")),
		("Wallet", NeoError::wallet("decrypt", "bad key")),
		("Contract", NeoError::contract("invoke", None, None, "fault")),
		("Transaction", NeoError::transaction("sign", "no key")),
		(
			"Configuration",
			NeoError::Configuration {
				message: "missing endpoint".into(),
				field: None,
				recovery: ErrorRecovery::new(),
			},
		),
		("Validation", NeoError::validation("amount", Some("-1"), "must be positive")),
		(
			"InsufficientFunds",
			NeoError::InsufficientFunds {
				required: "1".into(),
				available: "0".into(),
				token: "GAS".into(),
				recovery: ErrorRecovery::new(),
			},
		),
		(
			"Timeout",
			NeoError::Timeout {
				duration: std::time::Duration::from_secs(1),
				operation: "wait".into(),
				recovery: ErrorRecovery::new(),
			},
		),
		(
			"RateLimit",
			NeoError::RateLimit {
				message: "throttled".into(),
				retry_after: None,
				recovery: ErrorRecovery::new(),
			},
		),
		(
			"Other",
			NeoError::Other {
				message: "misc".into(),
				source: None,
				recovery: ErrorRecovery::new(),
			},
		),
	];

	for (expected_code, err) in cases {
		assert_eq!(
			ProvideErrorMetadata::code(err),
			Some(*expected_code),
			"code mismatch for {expected_code}"
		);
		assert!(
			ProvideErrorMetadata::message(err).is_some(),
			"missing message for {expected_code}"
		);
	}
}
