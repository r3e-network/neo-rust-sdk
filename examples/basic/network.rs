//! Share network selection and verify endpoint overrides before using them.
use neo3::sdk::{Neo, Network};
use std::{error::Error, time::Duration};

pub async fn connect(network: Network) -> Result<Neo, Box<dyn Error>> {
	let magic = network.magic().ok_or("Missing network magic")?;
	let mut builder = Neo::builder().network(network).timeout(Duration::from_secs(10)).retries(1);
	match std::env::var("NEO_RPC_URL") {
		Ok(url) if !url.is_empty() => builder = builder.endpoint(url).expected_network_magic(magic),
		Ok(_) | Err(std::env::VarError::NotPresent) => {},
		Err(std::env::VarError::NotUnicode(_)) => {
			return Err("NEO_RPC_URL must be valid Unicode".into());
		},
	}
	Ok(builder.build().await?)
}
