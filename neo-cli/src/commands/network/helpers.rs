use super::NetworkConfig;
use crate::{
	commands::wallet::CliState, errors::CliError, utils::config::NetworkConfig as SavedNetwork,
};
use neo3::neo_config::NeoConstants;
use url::Url;

pub(super) fn tip_height(count: u32) -> Result<u32, CliError> {
	count
		.checked_sub(1)
		.ok_or_else(|| CliError::Network("The chain has no blocks".into()))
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

pub(super) fn saved_index(networks: &[SavedNetwork], name: &str) -> Result<usize, CliError> {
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

pub(super) fn parse_network(name: &str, url: &str) -> NetworkConfig {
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

pub(super) fn from_saved(saved: &SavedNetwork) -> Result<NetworkConfig, CliError> {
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

pub(super) fn validate_endpoint(network: &NetworkConfig) -> Result<(), CliError> {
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

pub(super) fn select_network(
	networks: &[NetworkConfig],
	selection: &str,
) -> Result<NetworkConfig, CliError> {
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

pub(super) fn resolve_network_selection(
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
