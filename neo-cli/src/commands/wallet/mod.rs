mod accounts;
mod advanced;
mod management;
#[cfg(test)]
mod tests;
mod transfers;

use accounts::{
	handle_create_address, handle_create_multisig, handle_export_key, handle_import_address,
	handle_import_key, handle_list_addresses, handle_set_default, handle_show_gas,
	handle_sign_message, handle_wallet_info,
};
use advanced::{handle_hd_wallet, handle_transaction_simulation, handle_websocket_subscribe};
use management::{
	handle_backup_wallet, handle_change_password, handle_close_wallet, handle_create_wallet,
	handle_open_wallet, handle_restore_wallet,
};
#[cfg(test)]
use transfers::RawNep17Balance;
use transfers::{handle_balance, handle_transfer};

use crate::errors::CliError;
use clap::{Args, Subcommand};
use neo3::{
	neo_clients::{HttpProvider, RpcClient},
	neo_wallets::Wallet,
};
use std::path::PathBuf;

pub struct CliState {
	pub json_output: bool,
	pub wallet: Option<Wallet>,
	pub wallet_path: Option<PathBuf>,
	// Cached password for the current CLI session only.
	pub wallet_password: Option<String>,
	pub rpc_client: Option<RpcClient<HttpProvider>>,
	pub network_type: Option<String>,
	pub current_network: Option<crate::commands::network::NetworkConfig>,
	pub networks: Vec<crate::commands::network::NetworkConfig>,
}

impl Default for CliState {
	fn default() -> Self {
		Self {
			json_output: false,
			wallet: None,
			wallet_path: None,
			wallet_password: None,
			rpc_client: None,
			network_type: None,
			current_network: None,
			networks: Vec::new(),
		}
	}
}

impl CliState {
	pub fn get_network_type_string(&self) -> String {
		self.network_type.clone().unwrap_or_else(|| "testnet".to_string())
	}

	pub fn get_rpc_client(&self) -> Result<&RpcClient<HttpProvider>, CliError> {
		self.rpc_client.as_ref().ok_or_else(|| {
			CliError::Config("No RPC client configured. Use 'network connect' first.".to_string())
		})
	}

	/// Verify a saved network before using its node for a sensitive read or write.
	pub async fn checked_rpc_client(&self) -> Result<&RpcClient<HttpProvider>, CliError> {
		let client = self.get_rpc_client()?;
		if let Some(network) = &self.current_network
			&& network.chain_id != 0
		{
			super::network::check_chain_id(
				network,
				client.get_node_version().await?.protocol.network,
			)?;
		}
		Ok(client)
	}
}

#[derive(Args, Debug)]
pub struct WalletArgs {
	/// Use this NEP-6 wallet for this command only
	#[arg(long, visible_alias = "wallet")]
	pub file: Option<PathBuf>,

	/// Password for --file (prompted when required)
	#[arg(long, requires = "file")]
	pub password: Option<String>,

	#[command(subcommand)]
	pub command: WalletCommands,
}

impl WalletArgs {
	pub fn requires_network(&self) -> bool {
		matches!(
			self.command,
			WalletCommands::Send { .. }
				| WalletCommands::Balance { .. }
				| WalletCommands::Gas { .. }
				| WalletCommands::Subscribe { .. }
				| WalletCommands::Simulate { .. }
		)
	}
}

#[derive(Subcommand, Debug)]
pub enum WalletCommands {
	/// Create a new wallet
	#[command(about = "Create a new Neo wallet")]
	Create {
		/// Path to save the wallet
		#[arg(short, long, help = "Path to save the wallet file")]
		path: Option<PathBuf>,

		/// Wallet name
		#[arg(short, long, help = "Name for the wallet")]
		name: Option<String>,

		/// Password for the wallet (if not provided, will prompt)
		#[arg(long, help = "Password for the wallet")]
		password: Option<String>,
	},

	/// Open an existing wallet
	#[command(about = "Open an existing wallet")]
	Open {
		/// Path to the wallet file
		#[arg(short, long, help = "Path to the wallet file")]
		path: PathBuf,

		/// Password for the wallet (if not provided, will prompt)
		#[arg(long, help = "Password for the wallet")]
		password: Option<String>,
	},

	/// Close the current wallet
	#[command(about = "Close the currently open wallet")]
	Close,

	/// List addresses in the wallet
	#[command(about = "List all addresses in the wallet")]
	List,

	/// Show wallet information
	#[command(about = "Show detailed wallet information")]
	Info,

	/// Create a new address in the wallet
	#[command(about = "Create new addresses in the wallet")]
	CreateAddress {
		/// Number of addresses to create
		#[arg(short, long, default_value = "1", value_parser=clap::value_parser!(u16).range(1..), help = "Number of addresses to create")]
		count: u16,

		/// Label for the address
		#[arg(short, long, help = "Label for the new address")]
		label: Option<String>,
	},

	/// Import a private key
	#[command(about = "Import a private key into the wallet")]
	Import {
		/// WIF string or path to a file containing WIF keys
		#[arg(short, long, help = "WIF private key or file path")]
		wif_or_file: String,

		/// Label for the imported account
		#[arg(short, long, help = "Label for the imported account")]
		label: Option<String>,
	},

	/// Import a watch-only address
	#[command(about = "Import a watch-only address into the wallet")]
	ImportAddress {
		/// Neo address to import
		#[arg(short, long, help = "Neo address")]
		address: String,

		/// Label for the imported address
		#[arg(short, long, help = "Label for the imported address")]
		label: Option<String>,
	},

	/// Create a multi-signature account
	#[command(about = "Create a multi-signature account from public keys")]
	CreateMultisig {
		/// Minimum number of signatures required
		#[arg(short = 'm', long, help = "Required signature threshold")]
		min_signatures: u32,

		/// Participant public keys as repeated values or comma-separated list
		#[arg(short, long, value_delimiter = ',', num_args = 1.., help = "Compressed or uncompressed public keys in hex")]
		pubkeys: Vec<String>,

		/// Label for the multi-signature account
		#[arg(short, long, help = "Label for the account")]
		label: Option<String>,
	},

	/// Set the default wallet account
	#[command(about = "Set the default wallet account")]
	SetDefault {
		/// Address to use as the default account
		#[arg(short, long, help = "Address in the wallet")]
		address: String,
	},

	/// Sign an arbitrary message with a wallet account
	#[command(about = "Sign a message with a wallet account")]
	SignMessage {
		/// Message to sign
		#[arg(short, long, help = "Message text")]
		message: String,

		/// Signing address (uses default account if omitted)
		#[arg(short, long, help = "Address to sign with")]
		address: Option<String>,

		/// Wallet password (prompts if omitted)
		#[arg(long, help = "Wallet password")]
		password: Option<String>,
	},

	/// Export private keys
	#[command(about = "Export private keys from the wallet")]
	Export {
		/// Path to save the exported keys
		#[arg(short, long, help = "Path to save exported keys")]
		path: Option<PathBuf>,

		/// Address to export (if not specified, exports all)
		#[arg(short, long, help = "Specific address to export")]
		address: Option<String>,

		/// Export format (wif, json, csv)
		#[arg(short, long, default_value = "wif", help = "Export format")]
		format: String,
	},

	/// Show unclaimed GAS
	#[command(about = "Show unclaimed GAS for wallet addresses")]
	Gas {
		/// Address to check (if not provided, checks all addresses)
		#[arg(short, long, help = "Specific address to check")]
		address: Option<String>,
	},

	/// Change wallet password
	#[command(about = "Change the wallet password")]
	Password,

	/// Transfer assets to another address
	#[command(about = "Transfer assets to another address")]
	Send {
		/// Asset ID (NEO, GAS, or script hash)
		#[arg(short, long, help = "Asset to transfer (NEO, GAS, or token hash)")]
		asset: String,

		/// Recipient address
		#[arg(short, long, help = "Recipient address")]
		to: String,

		/// Amount to transfer
		#[arg(short = 'm', long, help = "Amount to transfer")]
		amount: String,

		/// Sender address (defaults to the wallet default account)
		#[arg(short, long, help = "Sender address")]
		from: Option<String>,

		/// Extra network fee in GAS
		#[arg(long, help = "Additional network fee in GAS")]
		fee: Option<String>,

		/// Simulate using the sender address without signing or broadcasting
		#[arg(long)]
		dry_run: bool,
	},

	/// Show wallet balance
	#[command(about = "Show wallet balance")]
	Balance {
		/// Address to show balance for (if not provided, shows all addresses)
		#[arg(short, long, help = "Specific address to check")]
		address: Option<String>,

		/// Only show this token (NEO, GAS, or script hash)
		#[arg(short, long, help = "Specific token to display")]
		token: Option<String>,

		/// Show detailed balance information
		#[arg(short, long, help = "Show detailed balance information")]
		detailed: bool,
	},

	/// Backup wallet
	#[command(about = "Create a backup of the wallet")]
	Backup {
		/// Path to save the backup
		#[arg(short, long, help = "Path to save the backup")]
		path: PathBuf,
	},

	/// Restore wallet from backup
	#[command(about = "Restore wallet from backup")]
	Restore {
		/// Path to the backup file
		#[arg(short, long, help = "Path to the backup file")]
		path: PathBuf,
	},

	/// Create HD wallet with mnemonic phrase
	#[command(about = "Create or restore HD wallet with BIP-39/44 support")]
	HDWallet {
		/// Create new HD wallet or restore from mnemonic
		#[arg(short, long, help = "Create new HD wallet")]
		create: bool,

		/// Mnemonic phrase for restoration (12/24 words)
		#[arg(short, long, help = "Mnemonic phrase for restoration")]
		mnemonic: Option<String>,

		/// Number of accounts to derive
		#[arg(short, long, default_value = "1", help = "Number of accounts to derive")]
		accounts: u32,

		/// Custom derivation path (BIP-44)
		#[arg(short, long, help = "Custom derivation path")]
		path: Option<String>,

		/// Save wallet to file
		#[arg(short, long, help = "Save HD wallet to file")]
		save: Option<PathBuf>,
	},

	/// Subscribe to blockchain events via WebSocket
	#[command(
		about = "Subscribe via a custom WebSocket gateway. For NeoGo use blockchain subscribe"
	)]
	Subscribe {
		/// WebSocket URL
		#[arg(short, long, help = "WebSocket endpoint URL")]
		url: Option<String>,

		/// Event types to subscribe (block, transaction, notification, etc.)
		#[arg(short, long, value_delimiter = ',', value_parser = ["block", "transaction", "notification"], help = "Event types to subscribe")]
		events: Vec<String>,

		/// Filter by contract hash
		#[arg(short, long, help = "Filter by contract hash")]
		contract: Option<String>,
	},

	/// Simulate transaction before sending
	#[command(about = "Simulate transaction for gas estimation")]
	Simulate {
		/// Transaction script (base64 or hex)
		#[arg(short, long, help = "Transaction script to simulate")]
		script: String,

		/// Signers for the transaction
		#[arg(long, help = "Transaction signers")]
		signers: Vec<String>,

		/// Show detailed simulation results
		#[arg(short, long, help = "Show detailed results")]
		detailed: bool,
	},
}

/// Handle wallet command with comprehensive functionality
pub async fn handle_wallet_command(args: WalletArgs, state: &mut CliState) -> Result<(), CliError> {
	if let Some(path) = args.file {
		let load_without_verification = match &args.command {
			WalletCommands::List
			| WalletCommands::Info
			| WalletCommands::Balance { .. }
			| WalletCommands::Gas { .. } => args.password.is_none(),
			// Sign only the selected account and use its password once.
			WalletCommands::SignMessage { .. } | WalletCommands::Send { dry_run: true, .. } => true,
			WalletCommands::Open { .. }
			| WalletCommands::Create { .. }
			| WalletCommands::Close
			| WalletCommands::Restore { .. }
			| WalletCommands::HDWallet { .. }
			| WalletCommands::Subscribe { .. }
			| WalletCommands::Simulate { .. } => {
				return Err(CliError::InvalidInput(
					"This command does not use a current wallet. Omit --file".into(),
				));
			},
			_ => false,
		};
		if load_without_verification {
			state.wallet = Some(Wallet::load_from_file(&path).map_err(|err| {
				CliError::Wallet(format!("Cannot read wallet '{}': {err}", path.display()))
			})?);
			state.wallet_path = Some(path);
			state.wallet_password = args.password;
		} else {
			handle_open_wallet(path, args.password, state).await?;
		}
	}
	match args.command {
		WalletCommands::Create { path, name, password } => {
			handle_create_wallet(path, name, password, state).await
		},
		WalletCommands::Open { path, password } => handle_open_wallet(path, password, state).await,
		WalletCommands::Close => handle_close_wallet(state).await,
		WalletCommands::List => handle_list_addresses(state).await,
		WalletCommands::Info => handle_wallet_info(state).await,
		WalletCommands::CreateAddress { count, label } => {
			handle_create_address(count, label, state).await
		},
		WalletCommands::Import { wif_or_file, label } => {
			handle_import_key(wif_or_file, label, state).await
		},
		WalletCommands::ImportAddress { address, label } => {
			handle_import_address(address, label, state).await
		},
		WalletCommands::CreateMultisig { min_signatures, pubkeys, label } => {
			handle_create_multisig(min_signatures, pubkeys, label, state).await
		},
		WalletCommands::SetDefault { address } => handle_set_default(address, state).await,
		WalletCommands::SignMessage { message, address, password } => {
			handle_sign_message(message, address, password, state).await
		},
		WalletCommands::Export { path, address, format } => {
			handle_export_key(path, address, format, state).await
		},
		WalletCommands::Gas { address } => handle_show_gas(address, state).await,
		WalletCommands::Password => handle_change_password(state).await,
		WalletCommands::Send { asset, to, amount, from, fee, dry_run } => {
			handle_transfer(asset, to, amount, from, fee, dry_run, state).await
		},
		WalletCommands::Balance { address, token, detailed } => {
			handle_balance(address, token, detailed, state).await
		},
		WalletCommands::Backup { path } => handle_backup_wallet(path, state).await,
		WalletCommands::Restore { path } => handle_restore_wallet(path, state).await,
		WalletCommands::HDWallet { create, mnemonic, accounts, path, save } => {
			handle_hd_wallet(create, mnemonic, accounts, path, save, state).await
		},
		WalletCommands::Subscribe { url, events, contract } => {
			handle_websocket_subscribe(url, events, contract, state).await
		},
		WalletCommands::Simulate { script, signers, detailed } => {
			handle_transaction_simulation(script, signers, detailed, state).await
		},
	}
}
