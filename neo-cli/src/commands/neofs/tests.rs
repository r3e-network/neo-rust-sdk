use super::*;
use crate::{errors::CliError, utils::config::NeoFSConfig};

#[test]
fn with_endpoint_uses_testnet_endpoints() {
	let client =
		NeoFSClient::configured(&NeoFSConfig::default(), Some(DEFAULT_TESTNET_ENDPOINT)).unwrap();

	assert_eq!(client.http_gateway, endpoint_url(DEFAULT_TESTNET_HTTP_GATEWAY).unwrap());
	assert_eq!(client.rest_endpoint, endpoint_url(DEFAULT_TESTNET_REST_ENDPOINT).unwrap());
}

#[test]
fn with_endpoint_propagates_http_client_creation_error() {
	let result = NeoFSClient::with_endpoint_using("https://grpc.fs.neo.org", |_| {
		Err(CliError::Network("boom".to_string()))
	});

	assert!(matches!(result, Err(CliError::Network(message)) if message == "boom"));
}
