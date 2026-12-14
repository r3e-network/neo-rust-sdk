mod handlers;
mod helpers;
#[cfg(test)]
mod tests;

pub use handlers::handle_network_command;
pub(crate) use helpers::{check_chain_id, configured_networks};
#[cfg(test)]
use helpers::{select_network, tip_height};
#[cfg(test)]
use neo3::neo_config::NeoConstants;

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkConfig {
	pub name: String,
	pub rpc_url: String,
	pub network_type: String,
	pub chain_id: u32,
	pub is_default: bool,
}

#[derive(Args, Debug)]
pub struct NetworkArgs {
	#[command(subcommand)]
	pub command: NetworkCommands,
}

#[derive(Subcommand, Debug)]
pub enum NetworkCommands {
	/// Connect to a network
	#[command(about = "Connect to a Neo network")]
	Connect {
		/// Network name or RPC URL
		#[arg(short, long, help = "Network name or custom RPC URL")]
		network: Option<String>,
	},

	/// Show current network status
	#[command(about = "Show current network status and information")]
	Status,

	/// List available networks
	#[command(about = "List all configured networks")]
	List,

	/// Add a new network configuration
	#[command(about = "Add a new network configuration")]
	Add {
		/// Network name
		#[arg(long, help = "Name for the network")]
		name: String,

		/// RPC URL
		#[arg(short, long, help = "RPC endpoint URL")]
		url: String,

		/// Network type
		#[arg(
			short,
			long,
			default_value = "custom",
			help = "Network type (mainnet, testnet, local, custom)"
		)]
		network_type: String,

		/// Chain ID
		#[arg(short, long, help = "Chain ID for the network")]
		chain_id: Option<u32>,
		/// Save without contacting the endpoint.
		#[arg(long)]
		offline: bool,
	},

	/// Remove a network configuration
	#[command(about = "Remove a network configuration")]
	Remove {
		/// Network name
		#[arg(short, long, help = "Name of the network to remove")]
		name: String,
		/// Skip the confirmation prompt
		#[arg(short, long)]
		yes: bool,
	},

	/// Set the default network for subsequent commands
	SetDefault {
		/// Full name of a saved network
		#[arg(short, long)]
		name: String,
	},

	/// Show network peers
	#[command(about = "Show connected peers")]
	Peers,

	/// Get latest block information
	#[command(about = "Get latest block information")]
	Block {
		/// Block height (optional, defaults to latest)
		#[arg(long, help = "Specific block height")]
		height: Option<u32>,

		/// Block index (alias for height)
		#[arg(short = 'i', long, help = "Specific block index")]
		index: Option<u32>,
	},

	/// Test network connectivity
	#[command(about = "Test connectivity to the network")]
	Ping {
		/// Network to test (optional, uses current if not specified)
		#[arg(short, long, help = "Network name to test")]
		network: Option<String>,
	},
}
