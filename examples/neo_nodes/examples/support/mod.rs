//! Choose the first responsive TestNet node. Keep using it for the entire example.
use neo3::{
	neo_clients::{HttpProvider, RpcClient, try_http_provider_from_endpoint},
	sdk::Network,
};
use std::{error::Error, time::Duration};

pub async fn connect_testnet() -> Result<RpcClient<HttpProvider>, Box<dyn Error>> {
	let magic = Network::TestNet.magic().ok_or("Missing TestNet network magic")?;
	for endpoint in [
		Network::TestNet.rpc_url(),
		"https://testnet2.neo.coz.io:443",
		"http://seed1t5.neo.org:20332",
		"http://seed2t5.neo.org:20332",
		"http://seed3t5.neo.org:20332",
	] {
		let client = try_http_provider_from_endpoint(endpoint)?.with_expected_network_magic(magic);
		match tokio::time::timeout(Duration::from_secs(5), client.get_node_version()).await {
			Ok(Ok(version)) => {
				println!("Connected to TestNet at {endpoint} ({})", version.user_agent);
				return Ok(client);
			},
			Ok(Err(err)) => eprintln!("Skipping {endpoint} ({err})"),
			Err(_) => eprintln!("Timed out connecting to {endpoint}"),
		}
	}
	Err("No TestNet node responded with the expected network magic".into())
}
