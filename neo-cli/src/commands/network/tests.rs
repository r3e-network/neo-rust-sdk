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
