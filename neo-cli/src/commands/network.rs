use crate::{
	commands::wallet::CliState,
	errors::CliError,
	utils::config::{ConfigFile, NetworkConfig as SavedNetwork},
	utils_core::{
		create_table, print_info, print_section_header, print_success, print_warning,
		prompt_select, prompt_yes_no, status_indicator, with_loading,
	},
};
use clap::{Args, Subcommand};
use comfy_table::{Cell, Color};
use neo3::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_config::NeoConstants,
};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use url::Url;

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

/// Handle network command with comprehensive functionality
pub async fn handle_network_command(
	args: NetworkArgs,
	state: &mut CliState,
	file: ConfigFile,
) -> Result<(), CliError> {
	match args.command {
		NetworkCommands::Connect { network } => handle_connect_network(network, state).await,
		NetworkCommands::Status => handle_network_status(state).await,
		NetworkCommands::List => handle_list_networks(state).await,
		NetworkCommands::Add { name, url, network_type, chain_id, offline } => {
			handle_add_network(name, url, network_type, chain_id, offline, file).await
		},
		NetworkCommands::Remove { name, yes } => handle_remove_network(&name, yes, file),
		NetworkCommands::SetDefault { name } => handle_set_default(&name, file),
		NetworkCommands::Peers => handle_show_peers(state).await,
		NetworkCommands::Block { height, index } => {
			handle_show_block(height.or(index), state).await
		},
		NetworkCommands::Ping { network } => handle_ping_network(network, state).await,
	}
}

/// Connect to a network
async fn handle_connect_network(
	network: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("Connecting to Network");

	let target_network = if let Some(network_name) = network {
		select_network(&state.networks, &network_name)?
	} else {
		// Interactive selection
		let network_names: Vec<&str> = state.networks.iter().map(|n| n.name.as_str()).collect();
		let selection =
			prompt_select("Select a network:", &network_names).map_err(|e| CliError::Io(e))?;
		state.networks[selection].clone()
	};

	// Test connection
	let client = with_loading("Testing connection...", async {
		let url =
			Url::parse(&target_network.rpc_url).map_err(|e| format!("Invalid RPC URL: {}", e))?;
		let provider = HttpProvider::new(url).map_err(|e| format!("Invalid RPC URL: {}", e))?;
		Ok::<_, String>(RpcClient::new(provider))
	})
	.await
	.map_err(|e| CliError::Network(e))?;

	match tokio::try_join!(client.get_block_count(), client.get_version()) {
		Ok((block_count, version)) => {
			let height = tip_height(block_count)?;
			check_chain_id(&target_network, version.protocol.network)?;
			state.network_type = Some(target_network.network_type.clone());
			state.current_network = Some(target_network.clone());
			state.rpc_client = Some(client);

			let mut table = create_table();
			table.add_row(vec![
				Cell::new("Network").fg(Color::Cyan),
				Cell::new(&target_network.name).fg(Color::Green),
			]);
			table.add_row(vec![
				Cell::new("RPC URL").fg(Color::Cyan),
				Cell::new(&target_network.rpc_url).fg(Color::Green),
			]);
			table.add_row(vec![
				Cell::new("Type").fg(Color::Cyan),
				Cell::new(&target_network.network_type).fg(Color::Green),
			]);
			table.add_row(vec![
				Cell::new("Block Height").fg(Color::Cyan),
				Cell::new(height.to_string()).fg(Color::Green),
			]);
			table.add_row(vec![
				Cell::new("Status").fg(Color::Cyan),
				Cell::new(format!("{} Connected", status_indicator("success"))).fg(Color::Green),
			]);

			println!("{table}");
			print_success("🌐 Successfully connected to network!");
		},
		Err(e) => {
			return Err(CliError::Network(format!("Failed to connect: {}", e)));
		},
	}

	Ok(())
}

fn tip_height(count: u32) -> Result<u32, CliError> {
	count
		.checked_sub(1)
		.ok_or_else(|| CliError::Network("The chain has no blocks".into()))
}

/// Show current network status
async fn handle_network_status(state: &CliState) -> Result<(), CliError> {
	print_section_header("Network Status");

	let network = state
		.current_network
		.as_ref()
		.ok_or_else(|| CliError::Network("No network connected".to_string()))?;

	let client = state
		.rpc_client
		.as_ref()
		.ok_or_else(|| CliError::Network("No RPC client available".to_string()))?;

	let (count, version) = with_loading("Fetching network information...", async {
		tokio::try_join!(client.get_block_count(), client.get_version())
	})
	.await
	.map_err(|error| CliError::Network(format!("Failed to query network status: {error}")))?;
	let height = tip_height(count)?;
	check_chain_id(network, version.protocol.network)?;
	let chain_id = version.protocol.network;
	let version = version.user_agent;

	let mut table = create_table();
	table.add_row(vec![
		Cell::new("Network Name").fg(Color::Cyan),
		Cell::new(&network.name).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("RPC Endpoint").fg(Color::Cyan),
		Cell::new(&network.rpc_url).fg(Color::Blue),
	]);
	table.add_row(vec![
		Cell::new("Network Type").fg(Color::Cyan),
		Cell::new(&network.network_type).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Chain ID").fg(Color::Cyan),
		Cell::new(chain_id.to_string()).fg(Color::Magenta),
	]);
	table.add_row(vec![
		Cell::new("Block Height").fg(Color::Cyan),
		Cell::new(height.to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Node Version").fg(Color::Cyan),
		Cell::new(version).fg(Color::Blue),
	]);
	table.add_row(vec![
		Cell::new("Connection").fg(Color::Cyan),
		Cell::new(format!("{} Active", status_indicator("success"))).fg(Color::Green),
	]);

	println!("{table}");

	Ok(())
}

/// List all configured networks
async fn handle_list_networks(state: &CliState) -> Result<(), CliError> {
	print_section_header("Available Networks");

	if state.networks.is_empty() {
		print_warning("No networks configured");
		return Ok(());
	}

	let mut table = create_table();
	table.set_header(vec![
		Cell::new("Name").fg(Color::Cyan),
		Cell::new("Type").fg(Color::Cyan),
		Cell::new("RPC URL").fg(Color::Cyan),
		Cell::new("Status").fg(Color::Cyan),
	]);

	for network in &state.networks {
		let is_current = state
			.current_network
			.as_ref()
			.is_some_and(|n| n.name == network.name && n.rpc_url == network.rpc_url);

		table.add_row(vec![
			Cell::new(&network.name).fg(if is_current { Color::Green } else { Color::White }),
			Cell::new(&network.network_type).fg(Color::Yellow),
			Cell::new(&network.rpc_url).fg(Color::Blue),
			Cell::new(if is_current {
				format!("{} Current", status_indicator("success"))
			} else if network.is_default {
				format!("{} Default", status_indicator("info"))
			} else {
				format!("{} Available", status_indicator("info"))
			})
			.fg(if is_current { Color::Green } else { Color::White }),
		]);
	}

	println!("{table}");
	print_info(&format!("Total networks: {}", state.networks.len()));

	Ok(())
}

pub(crate) fn check_chain_id(network: &NetworkConfig, actual: u32) -> Result<(), CliError> {
	if network.chain_id != 0 && actual != network.chain_id {
		return Err(CliError::Network(format!(
			"Network '{}' expects chain ID {} but the node reported {actual}",
			network.name, network.chain_id
		)));
	}
	Ok(())
}

fn saved_index(networks: &[SavedNetwork], name: &str) -> Result<usize, CliError> {
	let mut entries = networks
		.iter()
		.enumerate()
		.filter(|(_, n)| n.name.trim().eq_ignore_ascii_case(name.trim()));
	let (index, _) = entries
		.next()
		.ok_or_else(|| CliError::Config(format!("Unknown saved network '{name}'")))?;
	if entries.next().is_some() {
		return Err(CliError::Config(format!("Duplicate network name '{name}'")));
	}
	Ok(index)
}

async fn handle_add_network(
	name: String,
	url: String,
	network_type: String,
	chain_id: Option<u32>,
	offline: bool,
	mut file: ConfigFile,
) -> Result<(), CliError> {
	let name = name.trim();
	if name.is_empty() || name.contains("://") || name.chars().any(char::is_control) {
		return Err(CliError::Config(
			"Specify a non-empty network name, distinct from an RPC URL".into(),
		));
	}
	if file.config.networks.is_empty() {
		file.config.networks = crate::utils::config::Config::default().networks;
	}
	let (_, previous) = configured_networks(Some(&file.config), None)?;
	if file.config.networks.iter().any(|n| n.name.trim().eq_ignore_ascii_case(name)) {
		return Err(CliError::Config(format!("Network '{name}' already exists")));
	}
	let mut entry = SavedNetwork {
		name: name.into(),
		rpc_url: url,
		network_type: Some(network_type),
		chain_id,
		..Default::default()
	};
	let network = from_saved(&entry)?;
	validate_endpoint(&network)?;
	entry.network_type = Some(network.network_type.clone());
	entry.chain_id = Some(network.chain_id).filter(|id| *id != 0);
	if !offline {
		let client = RpcClient::new(
			HttpProvider::new(network.rpc_url.as_str())
				.map_err(|err| CliError::Config(err.to_string()))?,
		);
		match client.get_version().await {
			Ok(version) => {
				let actual = version.protocol.network;
				check_chain_id(&network, actual)?;
				entry.chain_id = Some(actual);
			},
			Err(err) => {
				use std::io::IsTerminal;
				if !std::io::stdin().is_terminal() {
					return Err(CliError::Network(format!(
						"Cannot verify network: {err}. Use --offline to save without verification"
					)));
				}
				if !prompt_yes_no(&format!("Cannot verify network ({err}). Add anyway?"))? {
					print_warning("Network addition cancelled");
					return Ok(());
				}
			},
		}
	}
	file.config.networks.push(entry);
	// Do not let a new exact name silently shadow a legacy type-based default.
	let (_, after) = configured_networks(Some(&file.config), None)?;
	if previous.rpc_url != after.rpc_url || previous.name != after.name {
		return Err(CliError::Config("This addition would change the default. First select a saved network by its full name with network set-default".into()));
	}
	file.save()?;
	print_success(&format!("Saved network '{name}'"));
	Ok(())
}

fn handle_remove_network(name: &str, yes: bool, mut file: ConfigFile) -> Result<(), CliError> {
	let index = saved_index(&file.config.networks, name)?;
	let (_, default) = configured_networks(Some(&file.config), None)?;
	let name = file.config.networks[index].name.clone();
	if default.name.eq_ignore_ascii_case(name.trim()) {
		return Err(CliError::Config("Choose another default with 'network set-default --name NAME' before removing this network".into()));
	}
	if !yes && !prompt_yes_no(&format!("Remove network '{name}'?"))? {
		print_warning("Network removal cancelled");
		return Ok(());
	}
	file.config.networks.remove(index);
	file.save()?;
	print_success(&format!("Removed network '{name}'"));
	Ok(())
}

fn handle_set_default(name: &str, mut file: ConfigFile) -> Result<(), CliError> {
	let defaults = crate::utils::config::Config::default();
	if file.config.networks.is_empty() {
		file.config.networks = defaults.networks;
	} else if let Some(entry) = defaults.networks.iter().find(|n| {
		n.name.eq_ignore_ascii_case(name.trim())
			&& matches!(n.name.as_str(), "mainnet" | "testnet" | "local")
	}) && !file
		.config
		.networks
		.iter()
		.any(|n| n.name.trim().eq_ignore_ascii_case(name.trim()))
	{
		let (_, selected) = configured_networks(Some(&file.config), Some(name))?;
		if selected.name != entry.name {
			return Err(CliError::Config(format!(
				"Specify the full saved name '{}'",
				selected.name
			)));
		}
		file.config.networks.push(entry.clone());
	}
	let index = saved_index(&file.config.networks, name)?;
	let name = file.config.networks[index].name.trim().to_owned();
	file.config.default_network = name.clone();
	configured_networks(Some(&file.config), None)?;
	file.save()?;
	print_success(&format!("Default network set to '{name}'"));
	Ok(())
}

async fn handle_show_peers(state: &CliState) -> Result<(), CliError> {
	print_section_header("Network Peers");

	let client = state.get_rpc_client()?;
	let peers = with_loading("Fetching peer list...", async { client.get_peers().await })
		.await
		.map_err(|e| CliError::Network(format!("Failed to fetch peers: {}", e)))?;

	let mut table = create_table();
	table.set_header(vec![
		Cell::new("Status").fg(Color::Cyan),
		Cell::new("Address").fg(Color::Cyan),
		Cell::new("Port").fg(Color::Cyan),
	]);

	for peer in &peers.connected {
		table.add_row(vec![
			Cell::new("Connected").fg(Color::Green),
			Cell::new(&peer.address).fg(Color::White),
			Cell::new(peer.port.to_string()).fg(Color::Yellow),
		]);
	}
	for peer in &peers.unconnected {
		table.add_row(vec![
			Cell::new("Unconnected").fg(Color::Yellow),
			Cell::new(&peer.address).fg(Color::White),
			Cell::new(peer.port.to_string()).fg(Color::Yellow),
		]);
	}
	for peer in &peers.bad {
		table.add_row(vec![
			Cell::new("Bad").fg(Color::Red),
			Cell::new(&peer.address).fg(Color::White),
			Cell::new(peer.port.to_string()).fg(Color::Yellow),
		]);
	}

	println!("{table}");
	print_info(&format!(
		"Connected: {}, unconnected: {}, bad: {}",
		peers.connected.len(),
		peers.unconnected.len(),
		peers.bad.len()
	));

	Ok(())
}

async fn handle_show_block(height: Option<u32>, state: &CliState) -> Result<(), CliError> {
	print_section_header("Block Information");

	let client = state.get_rpc_client()?;
	let block_index = if let Some(height) = height {
		height
	} else {
		let block_count = client
			.get_block_count()
			.await
			.map_err(|e| CliError::Network(format!("Failed to get block count: {}", e)))?;
		tip_height(block_count)?
	};

	let loading = format!("Fetching block {}...", block_index);
	let block =
		with_loading(&loading, async { client.get_block_by_index(block_index, true).await })
			.await
			.map_err(|e| {
				CliError::Network(format!("Failed to fetch block {}: {}", block_index, e))
			})?;

	let tx_count = block.transactions.as_ref().map_or(0, |txs| txs.len());
	let mut table = create_table();
	table.add_row(vec![Cell::new("Hash").fg(Color::Cyan), Cell::new(format!("{:#x}", block.hash))]);
	table.add_row(vec![
		Cell::new("Index").fg(Color::Cyan),
		Cell::new(block.index.to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Timestamp").fg(Color::Cyan),
		Cell::new(block.time.to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Size").fg(Color::Cyan),
		Cell::new(format!("{} bytes", block.size)).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Transactions").fg(Color::Cyan),
		Cell::new(tx_count.to_string()).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Merkle Root").fg(Color::Cyan),
		Cell::new(format!("{:#x}", block.merkle_root_hash)),
	]);
	table.add_row(vec![
		Cell::new("Previous Block").fg(Color::Cyan),
		Cell::new(format!("{:#x}", block.prev_block_hash)),
	]);
	table.add_row(vec![
		Cell::new("Next Consensus").fg(Color::Cyan),
		Cell::new(block.next_consensus),
	]);
	println!("{table}");

	if let Some(transactions) = block.transactions
		&& !transactions.is_empty()
	{
		let mut tx_table = create_table();
		tx_table.set_header(vec![
			Cell::new("#").fg(Color::Cyan),
			Cell::new("Transaction Hash").fg(Color::Cyan),
		]);
		for (index, tx) in transactions.iter().enumerate() {
			tx_table.add_row(vec![
				Cell::new((index + 1).to_string()).fg(Color::Yellow),
				Cell::new(format!("{:#x}", tx.hash)).fg(Color::White),
			]);
		}
		println!("{tx_table}");
	}

	print_success("Block information retrieved successfully");
	Ok(())
}

async fn handle_ping_network(network: Option<String>, state: &CliState) -> Result<(), CliError> {
	print_section_header("Network Connectivity");

	let target_network = resolve_network_selection(network, state)?;
	let provider = HttpProvider::new(target_network.rpc_url.as_str()).map_err(|e| {
		CliError::Network(format!("Invalid RPC URL '{}': {}", target_network.rpc_url, e))
	})?;
	let client = RpcClient::new(provider);

	let start = Instant::now();
	let (version, block_count, connection_count) = with_loading("Testing RPC endpoint...", async {
		let (version, block_count, connections) = tokio::join!(
			client.get_version(),
			client.get_block_count(),
			client.get_connection_count()
		);
		let (version, block_count, connection_count) = (version?, block_count?, connections.ok());
		Ok::<_, <RpcClient<HttpProvider> as APITrait>::Error>((
			version,
			block_count,
			connection_count,
		))
	})
	.await
	.map_err(|e| CliError::Network(format!("Network ping failed: {}", e)))?;

	check_chain_id(&target_network, version.protocol.network)?;
	let elapsed = start.elapsed();
	let height = tip_height(block_count)?;
	let mut table = create_table();
	table.add_row(vec![
		Cell::new("Network").fg(Color::Cyan),
		Cell::new(&target_network.name).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("RPC URL").fg(Color::Cyan),
		Cell::new(&target_network.rpc_url).fg(Color::Blue),
	]);
	table.add_row(vec![
		Cell::new("Latency").fg(Color::Cyan),
		Cell::new(format!("{} ms", elapsed.as_millis())).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Block Height").fg(Color::Cyan),
		Cell::new(height.to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Node").fg(Color::Cyan),
		Cell::new(version.user_agent).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Protocol Network").fg(Color::Cyan),
		Cell::new(version.protocol.network.to_string()).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Connections").fg(Color::Cyan),
		Cell::new(
			connection_count.map_or_else(|| "Unavailable".to_string(), |count| count.to_string()),
		)
		.fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Status").fg(Color::Cyan),
		Cell::new(format!("{} Reachable", status_indicator("success"))).fg(Color::Green),
	]);

	println!("{table}");
	print_success("Network endpoint is reachable");
	Ok(())
}

fn parse_network(name: &str, url: &str) -> NetworkConfig {
	let kind = match name.trim().to_ascii_lowercase().as_str() {
		"mainnet" | "neo n3 mainnet" => "mainnet",
		"testnet" | "neo n3 testnet" => "testnet",
		"local" => "local",
		_ => "custom",
	};
	let chain_id = match kind {
		"mainnet" => NeoConstants::MAGIC_NUMBER_MAINNET,
		"testnet" => NeoConstants::MAGIC_NUMBER_TESTNET,
		_ => 0,
	};
	NetworkConfig {
		name: name.trim().into(),
		network_type: kind.into(),
		chain_id,
		rpc_url: url.into(),
		is_default: false,
	}
}

fn from_saved(saved: &SavedNetwork) -> Result<NetworkConfig, CliError> {
	let mut item = parse_network(&saved.name, &saved.rpc_url);
	let kind = saved.network_type.as_deref().unwrap_or("custom").trim().to_ascii_lowercase();
	if !matches!(kind.as_str(), "custom" | "local" | "testnet" | "mainnet") {
		return Err(CliError::Config(format!("Unsupported network type '{kind}'")));
	}
	if kind != "custom" {
		if item.network_type != "custom" && item.network_type != kind {
			return Err(CliError::Config(format!(
				"Network name '{}' conflicts with type '{kind}'",
				item.name
			)));
		}
		item.chain_id = parse_network(&kind, "").chain_id;
		item.network_type = kind;
	}
	if let Some(id) = saved.chain_id.filter(|&id| id != 0) {
		check_chain_id(&item, id)?;
		item.chain_id = id;
	}
	Ok(item)
}

fn validate_endpoint(network: &NetworkConfig) -> Result<(), CliError> {
	if !Url::parse(&network.rpc_url).is_ok_and(|url| {
		matches!(url.scheme(), "http" | "https") && url.has_host() && url.fragment().is_none()
	}) {
		return Err(CliError::Config(format!(
			"Expected an HTTP(S) RPC URL for network '{}'",
			network.name
		)));
	}
	Ok(())
}

fn select_network(networks: &[NetworkConfig], selection: &str) -> Result<NetworkConfig, CliError> {
	let key = selection.trim();
	if key.is_empty() {
		return Err(CliError::Config("Network name cannot be empty".into()));
	}
	let mut candidates = networks.iter().filter(|n| n.name.eq_ignore_ascii_case(key));
	let exact = candidates.next();
	if candidates.next().is_some() {
		return Err(CliError::Config(format!("Duplicate network name '{key}'")));
	}
	let network = if let Some(n) = exact {
		n.clone()
	} else if key.contains("://") {
		parse_network("Custom", key)
	} else {
		let mut matches = networks
			.iter()
			.filter(|n| n.network_type != "custom" && n.network_type.eq_ignore_ascii_case(key));
		match (matches.next(), matches.next()) {
			(Some(n), None) => n.clone(),
			(Some(_), Some(_)) => {
				return Err(CliError::Config(format!(
					"Ambiguous network '{key}'. Specify its full name"
				)));
			},
			_ => {
				return Err(CliError::Config(format!(
					"Unknown network '{key}'. Specify a configured name or an HTTP(S) RPC URL"
				)));
			},
		}
	};
	validate_endpoint(&network)?;
	Ok(network)
}

/// Resolve the saved default and an optional one-shot override independently.
/// Older "init --network local" files have no local entry. Never substitute
/// the first entry when a saved default cannot be resolved.
pub(crate) fn configured_networks(
	config: Option<&crate::utils::config::Config>,
	selection: Option<&str>,
) -> Result<(Vec<NetworkConfig>, NetworkConfig), CliError> {
	let defaults = crate::utils::config::Config::default();
	let config = config.unwrap_or(&defaults);
	let source = if config.networks.is_empty() { &defaults.networks } else { &config.networks };
	let mut networks: Vec<_> = source
		.iter()
		.map(|n| {
			let mut item = from_saved(n)?;
			// Continue migrating the two obsolete public URLs from older CLI configs.
			match (item.network_type.as_str(), item.rpc_url.as_str()) {
				("mainnet", "https://seed1.neo.org:10331") => {
					item.rpc_url = neo3::sdk::Network::MainNet.rpc_url().into()
				},
				("testnet", "https://testnet1.neo.org:443") => {
					item.rpc_url = neo3::sdk::Network::TestNet.rpc_url().into()
				},
				_ => {},
			}
			Ok(item)
		})
		.collect::<Result<_, CliError>>()?;
	for builtin in &defaults.networks {
		let name = builtin.name.as_str();
		if !matches!(name, "mainnet" | "testnet" | "local") {
			continue;
		}
		let explicit = selection.is_some_and(|s| s.trim().eq_ignore_ascii_case(name));
		let saved_local =
			name == "local" && config.default_network.trim().eq_ignore_ascii_case(name);
		if (explicit || saved_local) && !networks.iter().any(|n| n.network_type == name) {
			networks.push(parse_network(name, &builtin.rpc_url));
		}
	}
	match select_network(&networks, &config.default_network) {
		Ok(saved) => {
			if let Some(n) =
				networks.iter_mut().find(|n| n.name == saved.name && n.rpc_url == saved.rpc_url)
			{
				n.is_default = true;
			}
		},
		Err(err) if selection.is_none() => return Err(err),
		Err(_) => {},
	}
	let mut current = select_network(&networks, selection.unwrap_or(&config.default_network))?;
	if !networks.iter().any(|n| n.name == current.name && n.rpc_url == current.rpc_url) {
		current.is_default = selection.is_none();
		networks.push(current.clone());
	}
	Ok((networks, current))
}

fn resolve_network_selection(
	network: Option<String>,
	state: &CliState,
) -> Result<NetworkConfig, CliError> {
	let Some(selection) = network else {
		return state
			.current_network
			.clone()
			.ok_or_else(|| CliError::Network("No current network configured".to_string()));
	};

	select_network(&state.networks, &selection)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn local_defaults_never_select_the_first_public_network() {
		let mut config = crate::utils::config::Config::default();
		config.default_network = "local".into();
		for _ in 0..2 {
			let (networks, selected) = configured_networks(Some(&config), None).unwrap();
			assert_eq!(selected.rpc_url, "http://localhost:10332");
			assert_eq!(selected.network_type, "local");
			assert!(selected.is_default);
			assert_eq!(networks.iter().filter(|n| n.is_default).count(), 1);
			config.networks.retain(|n| n.name != "local");
		}
		config.default_network = "unrecognized".into();
		assert!(configured_networks(Some(&config), None).is_err());
		assert_eq!(
			configured_networks(Some(&config), Some("testnet")).unwrap().1.chain_id,
			NeoConstants::MAGIC_NUMBER_TESTNET
		);
	}

	#[test]
	fn network_selection_respects_names_and_preserves_custom_urls() {
		let mut config = crate::utils::config::Config::default();
		let url = "https://example.com/Path?node=A";
		config.networks[0].name = "Lab-Mainnet".into();
		config.networks[0].rpc_url = url.into();
		config.default_network = "lab-mainnet".into();
		let (networks, current) = configured_networks(Some(&config), None).unwrap();
		assert_eq!(current.rpc_url, url);
		assert_eq!(current.network_type, "custom");
		assert!(select_network(&networks, "net").is_err());
		assert!(select_network(&networks, "file:///tmp/foo").is_err());
		assert_eq!(select_network(&networks, url).unwrap().rpc_url, url);
		assert_eq!(configured_networks(None, None).unwrap().1.network_type, "testnet");
		assert_eq!(
			configured_networks(None, Some("MAINNET")).unwrap().1.rpc_url,
			neo3::sdk::Network::MainNet.rpc_url()
		);
		config.networks.push(config.networks[0].clone());
		assert!(configured_networks(Some(&config), None).is_err());
	}

	#[test]
	fn network_height_is_zero_based() {
		assert!(tip_height(0).is_err());
		assert_eq!(tip_height(1).unwrap(), 0);
		assert_eq!(tip_height(501).unwrap(), 500);
	}
}
