use super::helpers::{
	check_chain_id, configured_networks, from_saved, resolve_network_selection, saved_index,
	select_network, tip_height, validate_endpoint,
};
use super::{NetworkArgs, NetworkCommands};
use crate::{
	commands::wallet::CliState,
	errors::CliError,
	utils::config::{ConfigFile, NetworkConfig as SavedNetwork},
	utils_core::{
		add_kv_row, create_table, print_info, print_section_header, print_success, print_warning,
		prompt_select, prompt_yes_no, status_indicator, with_loading,
	},
};
use comfy_table::{Cell, Color};
use neo3::neo_clients::{APITrait, HttpProvider, RpcClient};
use std::time::Instant;
use url::Url;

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
	add_kv_row(&mut table, "Network Name", &network.name, Color::Green);
	add_kv_row(&mut table, "RPC Endpoint", &network.rpc_url, Color::Blue);
	add_kv_row(&mut table, "Network Type", &network.network_type, Color::Yellow);
	add_kv_row(&mut table, "Chain ID", chain_id, Color::Magenta);
	add_kv_row(&mut table, "Block Height", height, Color::Green);
	add_kv_row(&mut table, "Node Version", &version, Color::Blue);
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
