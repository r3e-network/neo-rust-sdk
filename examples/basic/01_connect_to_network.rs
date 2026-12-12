//! Check an N3 network before reading its current block and protocol limits.
//! Run with `testnet` or `mainnet`. Set `NEO_RPC_URL` to check your own endpoint.

mod network;

use neo3::{neo_clients::APITrait, neo_config::NeoNetwork, sdk::Network};
use std::{error::Error, process::ExitCode};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn select_network(name: &str) -> Result<Network, &'static str> {
	match name {
		"testnet" => Ok(Network::TestNet),
		"mainnet" => Ok(Network::MainNet),
		_ => Err("Expected testnet or mainnet"),
	}
}

#[tokio::main]
async fn main() -> ExitCode {
	match run().await {
		Ok(()) => ExitCode::SUCCESS,
		Err(err) => {
			eprintln!("Network check failed ({err})");
			ExitCode::FAILURE
		},
	}
}

async fn run() -> Result<(), Box<dyn Error>> {
	let mut args = std::env::args().skip(1);
	let name = args.next().unwrap_or_else(|| "testnet".into());
	if args.next().is_some() {
		return Err("Pass only a network name. Set NEO_RPC_URL to override its endpoint.".into());
	}
	let network = select_network(&name)?;
	let neo = network::connect(network).await?;
	let client = neo.client();
	// This reads the snapshot already checked by the builder.
	let version = client.get_node_version().await?;
	let network = NeoNetwork::from_magic(version.protocol.network).ok_or("Unrecognized network")?;
	println!("{network:?}  magic {}", version.protocol.network);
	println!("Node {}", version.user_agent);
	println!("Block interval {} ms", client.block_interval());
	println!("Maximum validity increment {} blocks", client.max_valid_until_block_increment());

	let height = neo.get_block_height().await?;
	let block = client.get_block_by_index(height, true).await?;
	println!("Block {}  {:#x}", block.index, block.hash);
	println!("Block time {}", format_timestamp(block.time));
	if let Some(transactions) = &block.transactions {
		println!("Transactions {}", transactions.len());
	}
	match client.get_connection_count().await {
		Ok(peers) => println!("Connected peers {peers}"),
		Err(err) => eprintln!("Peer count unavailable ({err})"),
	}
	Ok(())
}

fn format_timestamp(timestamp: u64) -> String {
	OffsetDateTime::from_unix_timestamp_nanos(i128::from(timestamp) * 1_000_000)
		.ok()
		.and_then(|time| time.format(&Rfc3339).ok())
		.unwrap_or_else(|| format!("{timestamp} ms since Unix epoch"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn block_time_is_utc_with_millisecond_precision() {
		assert_eq!(format_timestamp(1_234), "1970-01-01T00:00:01.234Z");
		assert!(format_timestamp(u64::MAX).ends_with("ms since Unix epoch"));
	}

	#[test]
	fn selects_only_known_networks() {
		assert_eq!(select_network("testnet").unwrap().magic(), Some(894_710_606));
		assert_eq!(select_network("mainnet").unwrap().magic(), Some(860_833_102));
		assert!(select_network("unknown").is_err());
	}

	#[tokio::test]
	#[ignore = "requires a live Neo RPC endpoint"]
	async fn test_network_connection() {
		let neo = network::connect(Network::TestNet).await.unwrap();
		assert_eq!(neo.client().network().await.unwrap(), NeoNetwork::TestNet.to_magic());
		assert!(neo.get_block_count().await.unwrap() > 0);
	}
}
