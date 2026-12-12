//! The Http transport is used to send JSON-RPC requests over HTTP to a Neo node.
//! This is the most basic connection to a node.

use neo3::neo_clients::APITrait;
use std::sync::Arc;

const RPC_URL: &str = neo3::sdk::Network::TestNet.rpc_url();

#[tokio::main]
async fn main() -> eyre::Result<()> {
	create_instance().await?;
	share_providers_across_tasks().await?;
	Ok(())
}

async fn create_instance() -> eyre::Result<()> {
	// Create an HTTP provider for Neo N3 TestNet
	let provider = neo3::neo_clients::HttpProvider::new(RPC_URL)?;
	let client = neo3::neo_clients::RpcClient::new(provider);

	// The client can be used to make RPC calls
	let height = client.get_block_height().await?;
	println!("Latest block height: {height}");

	// Get the latest block hash
	let latest_block_hash = client.get_block_hash(height).await?;
	println!("Latest block hash: {latest_block_hash:?}");

	Ok(())
}

/// Providers can be easily shared across tasks using `Arc` smart pointers
async fn share_providers_across_tasks() -> eyre::Result<()> {
	let provider = neo3::neo_clients::HttpProvider::new(RPC_URL)?;
	let client = neo3::neo_clients::RpcClient::new(provider);

	let client_1 = Arc::new(client);
	let client_2 = Arc::clone(&client_1);

	let handle1 = tokio::spawn(async move { client_1.get_block_count().await });

	let handle2 = tokio::spawn(async move { client_2.get_block_count().await });

	let (block1, block2) = tokio::try_join!(handle1, handle2)?;
	let (block1, block2) = (block1?, block2?);

	println!("Block count from client 1: {block1}");
	println!("Block count from client 2: {block2}");

	Ok(())
}
