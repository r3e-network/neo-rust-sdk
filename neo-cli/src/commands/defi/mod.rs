//! Inspect NEP-17 token metadata and balances and submit token transfers.

pub mod tokens;
mod types;
pub mod utils;

use crate::{commands::wallet::CliState, errors::CliError};
use clap::Args;
use std::path::PathBuf;

/// Inspect and transfer NEP-17 tokens.
#[derive(Args, Debug, Clone)]
pub struct DefiArgs {
	/// Path to wallet file
	#[arg(short, long)]
	pub wallet: Option<PathBuf>,

	/// Wallet password
	#[arg(short, long)]
	pub password: Option<String>,

	#[clap(subcommand)]
	pub command: DefiCommands,
}

/// Defines all DeFi-related commands available in the Neo CLI
///
/// This enum contains commands backed by real RPC calls and signed
/// transactions. Protocol-specific adapters should only be added here when
/// their contract addresses, methods, slippage rules, and signing flows are
/// covered by tests.
#[derive(clap::Subcommand, Debug, Clone)]
pub enum DefiCommands {
	/// Get token information
	Token {
		/// Token contract address or symbol
		contract: String,
	},

	/// Check token balance for an address
	Balance {
		/// Token contract address or symbol
		contract: String,

		/// Address to check balance for
		address: String,
	},

	/// Transfer tokens to an address
	Transfer {
		/// Token contract address or symbol
		token: String,

		/// Destination address
		to: String,

		/// Amount to transfer
		amount: String,

		/// Optional UTF-8 text sent as the fourth transfer parameter
		data: Option<String>,

		/// Simulate using the sender address without signing or broadcasting
		#[arg(long)]
		dry_run: bool,
	},
}

/// Handle DeFi command processing
///
/// This function dispatches DeFi commands to their appropriate handlers
/// based on the provided arguments. It handles wallet loading and authentication
/// before executing the specific command.
///
/// # Arguments
/// * `args` - The DeFi command arguments
/// * `state` - The CLI state containing wallet and RPC client
///
/// # Returns
/// * `Result<(), CliError>` - Success or error
pub async fn handle_defi_command(args: DefiArgs, state: &mut CliState) -> Result<(), CliError> {
	match args.command {
		DefiCommands::Token { contract } => tokens::get_token_info(&contract, state).await,
		DefiCommands::Balance { contract, address } => {
			tokens::get_token_balance(&contract, &address, state).await
		},
		DefiCommands::Transfer { token, to, amount, data, dry_run } => {
			if let Some(path) = args.wallet {
				state.wallet = Some(utils::load_wallet(&path, args.password.as_deref()).await?);
				state.wallet_path = Some(path);
				state.wallet_password = args.password;
			} else if args.password.is_some() {
				return Err(CliError::InvalidInput("Supply --wallet with --password".into()));
			}
			if state.wallet.is_none() {
				return Err(CliError::Wallet("Specify de-fi --wallet PATH before transfer".into()));
			}
			tokens::transfer_token(
				&token,
				&to,
				&amount,
				tokens::TransferOptions { data, dry_run, ..Default::default() },
				state,
			)
			.await
		},
	}
}
