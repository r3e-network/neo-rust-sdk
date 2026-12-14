mod client;
mod handlers;
#[cfg(test)]
mod tests;

#[cfg(test)]
use client::{
	DEFAULT_TESTNET_ENDPOINT, DEFAULT_TESTNET_HTTP_GATEWAY, DEFAULT_TESTNET_REST_ENDPOINT,
};
pub(in crate::commands) use client::{
	Download, NeoFSClient, endpoint_for_test, endpoint_url, validate_endpoint,
};
pub use handlers::handle_neofs_command;
pub(in crate::commands) use handlers::{handle_status_command, unsupported_signed_neofs_operation};

use clap::{Args, Subcommand};
use std::path::PathBuf;

/// NeoFS Commands
#[derive(Args, Debug)]
pub struct NeoFSArgs {
	/// NeoFS endpoint URL
	#[arg(short, long)]
	pub endpoint: Option<String>,

	#[command(subcommand)]
	pub command: NeoFSCommands,
}

/// NeoFS Command variants
#[derive(Subcommand, Debug)]
pub enum NeoFSCommands {
	/// Container management commands
	Container {
		#[command(subcommand)]
		command: ContainerCommands,
	},

	/// Object management commands
	Object {
		#[command(subcommand)]
		command: ObjectCommands,
	},

	/// ACL management commands
	Acl {
		#[command(subcommand)]
		command: AclCommands,
	},

	/// Configuration and endpoint management
	Config {
		#[command(subcommand)]
		command: ConfigCommands,
	},

	/// Show NeoFS network status
	Status,
}

/// Container management commands
#[derive(Subcommand, Debug)]
pub enum ContainerCommands {
	/// Create a new container
	Create {
		/// Container name
		#[arg(short, long)]
		name: String,

		/// Basic ACL setting (public, private, etc.)
		#[arg(short, long)]
		acl: Option<String>,

		/// Additional container options in JSON format
		#[arg(short, long)]
		options: Option<String>,
	},

	/// List all containers
	List,

	/// Get container info
	Get {
		/// Container ID or name
		#[arg(short, long)]
		id: String,
	},

	/// Delete a container
	Delete {
		/// Container ID or name
		#[arg(short, long)]
		id: String,

		/// Force deletion without confirmation
		#[arg(short, long)]
		force: bool,
	},
}

/// Object management commands
#[derive(Subcommand, Debug)]
pub enum ObjectCommands {
	/// Upload an object to NeoFS
	Put {
		/// Path to local file
		#[arg(short, long)]
		file: PathBuf,

		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Path within container
		#[arg(short, long)]
		path: Option<String>,
	},

	/// Download an object from NeoFS
	Get {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Object ID or path
		#[arg(short = 'i', long)]
		object: String,

		/// Path to save file locally
		#[arg(short, long)]
		output: Option<PathBuf>,
	},

	/// List objects in a container
	List {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Path prefix for filtering
		#[arg(short, long)]
		prefix: Option<String>,
	},

	/// Delete an object
	Delete {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Object ID or path
		#[arg(short, long)]
		object: String,

		/// Force deletion without confirmation
		#[arg(short, long)]
		force: bool,
	},
}

/// ACL management commands
#[derive(Subcommand, Debug)]
pub enum AclCommands {
	/// Get ACL for a container
	Get {
		/// Container ID or name
		#[arg(short, long)]
		container: String,
	},

	/// Set ACL for a container
	Set {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// ACL rules in JSON format
		#[arg(short, long)]
		rules: String,
	},
}

/// Configuration commands
#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
	/// Set the default endpoint
	SetEndpoint {
		/// NeoFS endpoint URL
		#[arg(short, long)]
		url: String,

		/// Network label (mainnet, testnet, or a custom name)
		#[arg(short, long)]
		env: Option<String>,
		/// Protocol of the configured gateway
		#[arg(long="type",value_parser=["grpc","http","rest"])]
		kind: Option<String>,
	},

	/// Get current configuration
	Get,
}
