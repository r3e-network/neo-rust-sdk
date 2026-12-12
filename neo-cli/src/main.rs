#![allow(clippy::redundant_closure)]
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::uninlined_format_args)]
#![allow(clippy::print_literal)]
#![allow(clippy::needless_return)]
#![allow(clippy::useless_conversion)]
#![allow(clippy::manual_strip)]
#![allow(clippy::needless_borrow)]
#![allow(clippy::enum_variant_names)]
#![allow(clippy::wrong_self_convention)]
#![allow(clippy::single_match)]
#![allow(clippy::needless_borrows_for_generic_args)]
#![allow(clippy::useless_format)]
#![allow(clippy::ptr_arg)]
#![allow(clippy::unnecessary_map_or)]
#![allow(clippy::derivable_impls)]
use clap::{Parser, Subcommand, ValueEnum};
use colored::*;
use commands::{
	blockchain::{BlockchainArgs, handle_blockchain_command},
	contract::{ContractArgs, handle_contract_command},
	defi::{DefiArgs, handle_defi_command},
	fs::handle_fs_command,
	neofs::{NeoFSArgs, handle_neofs_command},
	network::{NetworkArgs, NetworkCommands, configured_networks, handle_network_command},
	nft::{NftArgs, handle_nft_command},
	tools::{ToolsArgs, handle_tools_command},
	wallet::{CliState, WalletArgs, handle_wallet_command},
};
use errors::CliError;
use neo3::neo_clients::{HttpProvider, RpcClient};
use std::path::PathBuf;

// Import the utils_core module
mod utils_core;

// Re-export utility functions
pub use utils_core::{
	ensure_account_loaded, print_error, print_info, print_success, print_warning, prompt_password,
	prompt_yes_no,
};

// Import config functions
use utils::config::{Config, ConfigFile, get_config_path};

mod commands;
mod errors;
mod generator;
mod monitoring;
mod security;
mod utils;
mod wizard;

/// Neo CLI - A comprehensive command-line interface for the Neo N3 blockchain
///
/// This tool provides access to all Neo blockchain functionality including
/// wallet management, smart contracts, DeFi operations, NFTs, and more.
#[derive(Parser, Debug)]
#[clap(
	name = "neo-cli",
	version = env!("CARGO_PKG_VERSION"),
	author = "R3E Network (c) 2020-2025",
	about = "A comprehensive CLI for Neo N3 blockchain operations",
	long_about = "Neo CLI provides a complete command-line interface for interacting with the Neo N3 blockchain. \
	             Features include wallet management, smart contract deployment and interaction, DeFi operations, \
	             NFT management, network monitoring, and developer tools.",
	arg_required_else_help = true
)]
pub struct Cli {
	/// Path to config file
	#[arg(short, long, help = "Path to configuration file")]
	config: Option<PathBuf>,

	/// Enable verbose output
	#[arg(short, long, help = "Enable verbose logging")]
	verbose: bool,

	/// Output format for supported commands (table, json)
	#[arg(long, value_enum, default_value_t = OutputFormat::Table, help = "Output format (table, json)")]
	format: OutputFormat,

	/// Network to use (mainnet, testnet, local)
	#[arg(short, long, help = "Network to connect to")]
	network: Option<String>,

	#[command(subcommand)]
	command: Commands,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum OutputFormat {
	Table,
	Json,
}

/// Available commands organized by functionality
#[derive(Subcommand, Debug)]
enum Commands {
	/// Initialize a new configuration file
	#[command(about = "Initialize Neo CLI configuration")]
	Init {
		/// Path to save the configuration file
		#[arg(short, long, help = "Custom path for config file")]
		path: Option<PathBuf>,

		/// Network to configure (mainnet, testnet, local)
		#[arg(short, long, default_value = "testnet", help = "Default network")]
		network: String,

		/// Force overwrite existing config
		#[arg(short, long, help = "Overwrite existing configuration")]
		force: bool,
	},

	/// Wallet management operations
	#[command(about = "Manage Neo wallets and accounts")]
	Wallet(WalletArgs),

	/// Smart contract operations
	#[command(about = "Deploy and interact with smart contracts")]
	Contract(ContractArgs),

	/// Network operations and monitoring
	#[command(about = "Network status and blockchain operations")]
	Network(NetworkArgs),

	/// Blockchain data inspection operations
	#[command(about = "Inspect blocks, transactions, contracts, and export chain data")]
	Blockchain(BlockchainArgs),

	/// DeFi operations and protocols
	#[command(about = "DeFi protocols and token operations")]
	DeFi(DefiArgs),

	/// NFT operations and management
	#[command(about = "NFT minting, transfer, and management")]
	Nft(NftArgs),

	/// NeoFS file storage operations
	#[command(about = "Decentralized file storage on NeoFS")]
	NeoFS(NeoFSArgs),

	/// Developer tools and utilities
	#[command(about = "Developer tools and utilities")]
	Tools(ToolsArgs),

	/// Show version information
	#[command(about = "Show version and build information")]
	Version,

	/// Show configuration information
	#[command(about = "Display current configuration")]
	Config {
		/// Show configuration file path
		#[arg(short, long, help = "Show config file path")]
		path: bool,
	},

	/// NeoFS operations
	#[command(about = "NeoFS file storage operations")]
	Fs(commands::fs::FSArgs),

	/// Interactive wizard for guided operations
	#[command(about = "Launch interactive wizard for easy blockchain interaction")]
	Wizard,

	/// Generate a new Neo project from templates
	#[command(about = "Generate a new Neo project from pre-built templates")]
	Generate {
		/// Template to use (basic-dapp, nep17-token, nft, defi, oracle)
		#[arg(short, long, value_enum, help = "Project template to use")]
		template: Option<generator::ProjectTemplate>,

		/// Project name
		#[arg(help = "Name of the new project", required_unless_present = "list")]
		name: Option<String>,

		/// Target directory (defaults to current directory)
		#[arg(short = 'd', long, help = "Target directory for the project")]
		dir: Option<PathBuf>,

		/// List available templates
		#[arg(short, long, help = "List all available templates")]
		list: bool,
	},
}

/// Initialize a new configuration file with enhanced options
async fn handle_init_command(
	path: Option<PathBuf>,
	network: String,
	force: bool,
) -> Result<(), CliError> {
	print_info("🚀 Initializing Neo CLI configuration...");

	// Check if config already exists
	let config_path =
		if let Some(custom_path) = &path { custom_path.clone() } else { get_config_path()? };

	if config_path.exists() && !force {
		print_warning(&format!(
			"Configuration file already exists at: {}\nUse --force to overwrite",
			config_path.display()
		));
		return Ok(());
	}

	// Create default config with specified network
	let mut config = Config::default();
	config.default_network = network.clone();

	// Validate network
	match network.as_str() {
		"mainnet" | "testnet" | "local" => {},
		_ => {
			print_error(&format!("Invalid network: {}. Use mainnet, testnet, or local", network));
			return Err(CliError::Config("Invalid network specified".to_string()));
		},
	}

	ConfigFile::initialize(&config_path, &config, force)?;
	print_success(&format!("Configuration initialized at {}", config_path.display()));
	print_info(&format!("📡 Default network set to: {}", network.bright_cyan()));
	print_info("💡 Use 'neo-cli config' to view current settings");
	print_info("💡 Use 'neo-cli wallet create' to create your first wallet");

	Ok(())
}

/// Handle version command with detailed information
fn handle_version_command(format: OutputFormat) -> Result<(), CliError> {
	match format {
		OutputFormat::Json => {
			let payload = serde_json::json!({
				"name": "neo-cli",
				"version": env!("CARGO_PKG_VERSION"),
				"target_arch": std::env::consts::ARCH,
				"target_os": std::env::consts::OS,
			});
			println!("{}", serde_json::to_string_pretty(&payload)?);
		},
		OutputFormat::Table => {
			println!("{}", "Neo CLI".bright_green().bold());
			println!("Version: {}", env!("CARGO_PKG_VERSION").bright_cyan());
			println!("Target: {}-{}", std::env::consts::OS, std::env::consts::ARCH);
			println!("License: {}", env!("CARGO_PKG_LICENSE").bright_blue());
			println!("Repository: {}", env!("CARGO_PKG_REPOSITORY").bright_blue());
		},
	}
	Ok(())
}

/// Handle config command
async fn handle_config_command(
	show_path: bool,
	config_path: &PathBuf,
	format: OutputFormat,
) -> Result<(), CliError> {
	if show_path {
		println!("{}", config_path.display());
		return Ok(());
	}

	if matches!(format, OutputFormat::Table) {
		print_info(&format!("📁 Configuration file: {}", config_path.display()));
	}

	if config_path.exists() {
		let config_content = std::fs::read_to_string(&config_path).map_err(|e| CliError::Io(e))?;
		match format {
			OutputFormat::Json => {
				let parsed: serde_json::Value =
					serde_json::from_str(&config_content).map_err(|e| {
						CliError::Config(format!(
							"Failed to parse config file '{}': {}",
							config_path.display(),
							e
						))
					})?;
				println!("{}", serde_json::to_string_pretty(&parsed)?);
			},
			OutputFormat::Table => {
				println!("\n{}", "Current Configuration:".bright_green().bold());
				println!("{config_content}");
			},
		}
	} else {
		match format {
			OutputFormat::Json => println!("null"),
			OutputFormat::Table => {
				print_warning("No configuration file found. Run 'neo-cli init' to create one.")
			},
		}
	}

	Ok(())
}

fn network_state(file: &ConfigFile, selection: Option<&str>) -> Result<CliState, CliError> {
	let (networks, selected) = configured_networks(Some(&file.config), selection)?;
	let provider = HttpProvider::new(selected.rpc_url.as_str())
		.map_err(|err| CliError::Config(format!("Invalid RPC URL: {err}")))?;
	let client = RpcClient::new(provider);
	let client = if selected.chain_id == 0 {
		client
	} else {
		client.with_expected_network_magic(selected.chain_id)
	};
	Ok(CliState {
		json_output: false,
		wallet: None,
		wallet_path: None,
		wallet_password: None,
		rpc_client: Some(client),
		network_type: Some(selected.network_type.clone()),
		current_network: Some(selected),
		networks,
	})
}

fn main() -> std::process::ExitCode {
	// Parse before creating the runtime so help and version stay synchronous.
	let cli = Cli::parse();
	let result = if matches!(cli.command, Commands::Version) {
		handle_version_command(cli.format)
	} else {
		run_cli(cli)
	};
	match result {
		Ok(()) => std::process::ExitCode::SUCCESS,
		Err(error) => {
			eprintln!("Error: {error}");
			std::process::ExitCode::FAILURE
		},
	}
}

#[tokio::main]
async fn run_cli(cli: Cli) -> Result<(), CliError> {
	let output_format = cli.format;

	// Initialize logger based on verbosity
	let log_level = if cli.verbose { "debug" } else { "info" };
	env_logger::init_from_env(env_logger::Env::default().default_filter_or(log_level));

	// Handle non-network commands early to avoid unnecessary side effects (like creating config dirs).
	if let Commands::Config { path: show_path } = &cli.command {
		let config_path = cli.config.clone().map(Ok).unwrap_or_else(get_config_path)?;
		return handle_config_command(*show_path, &config_path, output_format).await;
	}

	// Keep scalar and JSON results usable as input to other programs.
	use commands::blockchain::BlockchainCommands;
	let plain_output =
		matches!(&cli.command, Commands::Nft(_) | Commands::Contract(_) | Commands::Blockchain(_));
	if !plain_output {
		println!("{}", "🔷 Neo CLI".bright_green().bold());
		println!("{}", "Neo N3 Blockchain Interface".bright_blue());
		println!();
	}

	// Initialization must also work when an existing config needs repair.
	if let Commands::Init { path, network, force } = &cli.command {
		return handle_init_command(path.clone().or(cli.config.clone()), network.clone(), *force)
			.await;
	}

	match cli.command {
		Commands::Wizard => {
			return wizard::run_wizard(cli.config, cli.network)
				.await
				.map_err(|e| CliError::Other(e.to_string()));
		},
		Commands::Blockchain(BlockchainArgs { command: BlockchainCommands::Subscribe(args) })
			if args.url.is_some() =>
		{
			// An explicit WebSocket endpoint is independent of saved HTTP networks.
			return args.run(&CliState::default()).await;
		},
		Commands::Wallet(args) if !args.requires_network() => {
			return handle_wallet_command(args, &mut CliState::default()).await;
		},
		Commands::Generate { template, name, dir, list } => {
			if list {
				generator::list_templates();
				return Ok(());
			}
			let name = name.ok_or_else(|| CliError::InvalidInput("Missing project name".into()))?;
			return generator::generate_project(template.unwrap_or_default(), &name, dir)
				.map_err(|e| CliError::Other(format!("{e:#}")));
		},
		_ => {},
	}

	// Resolve the saved network only for commands that need CLI state.
	let config_path = cli.config.clone().map(Ok).unwrap_or_else(get_config_path)?;
	let file = ConfigFile::open(config_path)?;
	// NeoFS uses its own endpoints. Allow endpoint repair even with a bad N3 default.
	let command = match cli.command {
		Commands::Fs(args) => return handle_fs_command(args, file).await,
		Commands::NeoFS(args) => return handle_neofs_command(args, file).await,
		other => other,
	};
	let selection = match &command {
		Commands::Network(NetworkArgs { command: NetworkCommands::SetDefault { name } }) => {
			Some(name.as_str())
		},
		_ => cli.network.as_deref(),
	};
	let mut state = network_state(&file, selection)?;
	state.json_output = matches!(output_format, OutputFormat::Json);

	// Handle commands
	match command {
		Commands::Init { .. } | Commands::Fs(_) | Commands::NeoFS(_) => {
			unreachable!("handled before connecting to RPC")
		},
		Commands::Wallet(args) => handle_wallet_command(args, &mut state).await,
		Commands::Contract(args) => handle_contract_command(args, &mut state).await,
		Commands::Network(args) => handle_network_command(args, &mut state, file).await,
		Commands::Blockchain(args) => handle_blockchain_command(args, &mut state).await,
		Commands::DeFi(args) => handle_defi_command(args, &mut state).await,
		Commands::Nft(args) => handle_nft_command(args, &mut state).await,
		Commands::Tools(args) => handle_tools_command(args, &mut state).await,
		Commands::Version | Commands::Config { .. } => {
			unreachable!("handled before loading profile")
		},
		Commands::Wizard | Commands::Generate { .. } => {
			unreachable!("handled before loading profile")
		},
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::CommandFactory;

	#[test]
	fn cli_definition_is_valid() {
		Cli::command().debug_assert();
	}
}
