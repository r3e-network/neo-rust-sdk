#![allow(dead_code)]
// DeFi utilities for Neo CLI
//
// This module contains utility functions for DeFi operations

use crate::{commands::wallet::CliState, errors::CliError};
use neo3::{
	neo_clients::{HttpProvider, RpcClient},
	neo_types::AddressExtension,
	neo_wallets::Wallet,
	prelude::*,
	sdk::DecimalAmount,
};
use std::{path::PathBuf, str::FromStr};

/// Network type enum for CLI operations
///
/// This represents the different Neo N3 networks that can be used with the CLI
pub enum NetworkType {
	MainNet,
	TestNet,
	PrivateNet,
}

impl NetworkType {
	/// Convert a network string to NetworkType
	///
	/// # Arguments
	/// * `network` - Network name string ("MainNet", "TestNet", etc.)
	pub fn from_network(network: &str) -> Self {
		match network.to_lowercase().as_str() {
			"mainnet" => NetworkType::MainNet,
			"testnet" => NetworkType::TestNet,
			_ => NetworkType::PrivateNet,
		}
	}
}

/// Network type for CLI operations compatible with wallet module
///
/// This provides compatibility with the network types used in the wallet module
#[derive(Clone, Copy)]
pub enum NetworkTypeCli {
	MainNet, // Updated to match the Network enum in wallet module
	TestNet, // Updated to match the Network enum in wallet module
	NeoX,
	Private,
}

impl NetworkTypeCli {
	/// Create a NetworkTypeCli from a magic number
	///
	/// # Arguments
	/// * `magic` - The network magic number
	pub fn from_magic(magic: u32) -> Self {
		match magic {
			neo3::neo_config::NeoConstants::MAGIC_NUMBER_MAINNET => NetworkTypeCli::MainNet,
			neo3::neo_config::NeoConstants::MAGIC_NUMBER_TESTNET => NetworkTypeCli::TestNet,
			_ => NetworkTypeCli::Private,
		}
	}

	/// Create NetworkTypeCli from a network string
	///
	/// # Arguments
	/// * `network` - Network name string ("MainNet", "TestNet", etc.)
	pub fn from_network_string(network: &str) -> Self {
		match network.to_lowercase().as_str() {
			"mainnet" => NetworkTypeCli::MainNet,
			"testnet" => NetworkTypeCli::TestNet,
			"neox" => NetworkTypeCli::NeoX,
			_ => NetworkTypeCli::Private,
		}
	}

	/// Convert this NetworkTypeCli to wallet Network enum string
	pub fn to_network_string(&self) -> String {
		match self {
			NetworkTypeCli::MainNet => "MainNet".to_string(),
			NetworkTypeCli::TestNet => "TestNet".to_string(),
			NetworkTypeCli::NeoX => "NeoX".to_string(),
			NetworkTypeCli::Private => "Private".to_string(),
		}
	}
}

/// Load wallet from file
pub async fn load_wallet(
	wallet_path: &PathBuf,
	password: Option<&str>,
) -> Result<Wallet, CliError> {
	// Check if the wallet file exists
	if !wallet_path.exists() {
		return Err(CliError::Wallet(format!("Wallet file not found: {}", wallet_path.display())));
	}

	// Open wallet with or without password
	let wallet = match password {
		Some(pwd) => Wallet::open_wallet(wallet_path, pwd)
			.map_err(|e| CliError::Wallet(format!("Failed to open wallet: {}", e)))?,
		None => Wallet::load_from_file(wallet_path)
			.map_err(|err| CliError::Wallet(format!("Failed to read wallet: {err}")))?,
	};

	Ok(wallet)
}

/// Prepare a CLI state from an existing state
pub fn prepare_state_from_existing(existing_state: &CliState) -> CliState {
	let mut new_state = CliState { json_output: existing_state.json_output, ..CliState::default() };

	// Copy over relevant state
	if let Some(wallet) = &existing_state.wallet {
		new_state.wallet = Some(wallet.clone());
	}
	new_state.wallet_path = existing_state.wallet_path.clone();
	new_state.wallet_password = existing_state.wallet_password.clone();

	if let Some(rpc_client) = &existing_state.rpc_client {
		new_state.rpc_client = Some(rpc_client.clone());
	}

	new_state.network_type = existing_state.network_type.clone();

	new_state
}

/// Get token hash for a token symbol based on network type
pub fn get_token_address_for_network(
	token_symbol: &str,
	network_type: NetworkTypeCli,
) -> Option<ScriptHash> {
	match (network_type, token_symbol.to_ascii_uppercase().as_str()) {
		(NetworkTypeCli::NeoX, _) => None,
		(_, "NEO") => Some(Token::NEO.contract_hash()),
		(_, "GAS") => Some(Token::GAS.contract_hash()),
		(NetworkTypeCli::MainNet, "FLM") => {
			ScriptHash::from_str("f0151f528127558851b39c2cd8aa47da7418ab28").ok()
		},
		_ => None,
	}
}

/// Keep the exact display amount and its Neo VM representation together.
pub(crate) fn parse_amount_with_decimals(
	amount: &str,
	token_decimals: u8,
) -> Result<(DecimalAmount, num_bigint::BigInt), CliError> {
	let amount = DecimalAmount::parse(amount, token_decimals).map_err(|e| {
		CliError::InvalidArgument(
			format!("Invalid amount: {}", amount),
			format!("Please provide a valid token amount: {}", e),
		)
	})?;

	let units = amount.raw_vm_integer().ok_or_else(|| {
		CliError::InvalidInput("Transfer amount exceeds the Neo VM integer range".into())
	})?;
	Ok((amount, units))
}

/// Get decimals for a token
pub async fn get_token_decimals(
	token_hash: &ScriptHash,
	rpc_client: &RpcClient<HttpProvider>,
	network_type: NetworkTypeCli,
) -> Result<u8, CliError> {
	if !matches!(network_type, NetworkTypeCli::NeoX) {
		if *token_hash == Token::NEO.contract_hash() {
			return Ok(0);
		}
		if *token_hash == Token::GAS.contract_hash() {
			return Ok(8);
		}
	}

	use neo3::neo_contract::{FungibleTokenContract, TokenTrait};
	FungibleTokenContract::new(token_hash, Some(rpc_client))
		.get_decimals()
		.await
		.map_err(|err| CliError::Rpc(format!("decimals failed: {err}")))
}

/// Resolve token symbol or address to a script hash
pub async fn resolve_token_to_scripthash_with_network(
	token: &str,
	_rpc_client: &RpcClient<HttpProvider>,
	network_type: NetworkTypeCli,
) -> Result<ScriptHash, CliError> {
	// Check if the input is a valid script hash
	if let Ok(script_hash) = ScriptHash::from_str(token) {
		return Ok(script_hash);
	}

	// Check if it's a valid address
	if let Ok(script_hash) = token.address_to_script_hash() {
		return Ok(script_hash);
	}

	// Check if it's a well-known token symbol
	if let Some(script_hash) = get_token_address_for_network(token, network_type) {
		return Ok(script_hash);
	}

	// If we get here, we couldn't resolve the token
	Err(CliError::InvalidArgument(
		format!("Could not resolve token: {}", token),
		"Please provide a valid token address, symbol, or contract hash".to_string(),
	))
}

/// Resolve token symbol or address to a string hash
pub async fn resolve_token_hash(
	token: &str,
	rpc_client: &RpcClient<HttpProvider>,
	network_type: NetworkTypeCli,
) -> Result<String, CliError> {
	let script_hash =
		resolve_token_to_scripthash_with_network(token, rpc_client, network_type).await?;
	Ok(format!("{script_hash:#x}"))
}

/// Helper function to load a wallet from state
pub fn load_wallet_from_state(state: &mut CliState) -> Result<&mut Wallet, CliError> {
	state.wallet.as_mut().ok_or(CliError::NoWallet)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn test_rpc_client() -> RpcClient<HttpProvider> {
		let provider = HttpProvider::new("http://localhost:10332").unwrap();
		RpcClient::new(provider)
	}

	#[tokio::test]
	async fn native_symbols_resolve_to_full_hashes_without_rpc() {
		let client = test_rpc_client();
		for network in [NetworkTypeCli::MainNet, NetworkTypeCli::TestNet] {
			for (symbol, token, decimals) in [("neo", Token::NEO, 0), ("GAS", Token::GAS, 8)] {
				let hash = token.contract_hash();
				assert_eq!(
					resolve_token_hash(symbol, &client, network).await.unwrap(),
					format!("{hash:#x}")
				);
				assert_eq!(get_token_decimals(&hash, &client, network).await.unwrap(), decimals);
			}
		}
	}

	#[test]
	fn native_amounts_preserve_precision() {
		let (display, raw) = parse_amount_with_decimals("90071992.54740993", 8).unwrap();
		assert_eq!(raw.to_string(), "9007199254740993");
		assert_eq!(display.to_fixed_string(), "90071992.54740993");
		assert!(parse_amount_with_decimals("1.1", 0).is_err());
	}

	#[test]
	fn transfer_amounts_use_the_full_positive_vm_range() {
		let limit = num_bigint::BigInt::from(1u8) << 255usize;
		let largest = &limit - 1u8;
		assert_eq!(parse_amount_with_decimals(&largest.to_string(), 0).unwrap().1, largest);
		assert!(parse_amount_with_decimals(&limit.to_string(), 0).is_err());
		assert!(parse_amount_with_decimals("1", 255).is_err());
		assert!(parse_amount_with_decimals("-1", 0).is_err());
	}

	#[tokio::test]
	async fn resolve_token_to_scripthash_accepts_known_symbol() {
		let client = test_rpc_client();

		let hash =
			resolve_token_to_scripthash_with_network("NEO", &client, NetworkTypeCli::MainNet)
				.await
				.unwrap();

		assert_eq!(hash, ScriptHash::from_str("ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5").unwrap());
	}

	#[tokio::test]
	async fn resolve_token_to_scripthash_rejects_unknown_symbol_without_panicking() {
		let client = test_rpc_client();

		let err = resolve_token_to_scripthash_with_network(
			"definitely-not-a-token",
			&client,
			NetworkTypeCli::MainNet,
		)
		.await
		.unwrap_err();

		match err {
			CliError::InvalidArgument(message, _) => {
				assert!(message.contains("Could not resolve token"));
			},
			other => panic!("expected invalid argument error, got {other:?}"),
		}
	}
}
