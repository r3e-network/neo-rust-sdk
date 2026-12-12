//! Verify a TestNet endpoint, compare blocks and headers and watch the chain tip.

mod support;
use neo3::neo_clients::{APITrait, HttpProvider, RpcClient};
use std::time::{Duration, Instant};
use tokio::time::sleep;

type Client = RpcClient<HttpProvider>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[tokio::main]
async fn main() -> Result<()> {
	let client = support::connect_testnet().await?;
	check_health(&client).await;
	example_performance_metrics(&client).await?;
	example_blockchain_monitoring(&client).await
}

async fn check_health(client: &Client) {
	let (progress, mempool, peers) =
		tokio::join!(check_progress(client), check_mempool(client), check_connections(client));
	for (name, result) in
		[("Chain progress", progress), ("Mempool", mempool), ("Connections", peers)]
	{
		match result {
			Ok(status) => println!("{name}  {status}"),
			Err(err) => eprintln!("{name} unavailable ({err})"),
		}
	}
}

// Separate calls are not an atomic snapshot. The node can advance between them.
fn describe_progress(height: u32, headers: u32) -> String {
	let blocks = u64::from(height) + 1;
	let status = match u64::from(headers).checked_sub(blocks) {
		Some(0) => "block and header counts match".to_owned(),
		Some(gap) => format!("{gap} headers ahead of blocks"),
		None => "header count below block count, recheck the node".to_owned(),
	};
	format!("height {height}, {headers} headers, {status}")
}

async fn check_progress(client: &Client) -> Result<String> {
	let (height, headers) =
		tokio::try_join!(client.get_block_height(), client.get_block_header_count())?;
	Ok(describe_progress(height, headers))
}

async fn check_mempool(client: &Client) -> Result<String> {
	let mempool = client.get_raw_mempool().await?;
	let total = mempool.verified.len() + mempool.unverified.len();
	Ok(format!("{} pending transactions", total))
}

async fn check_connections(client: &Client) -> Result<String> {
	let connection_count = client.get_connection_count().await?;
	Ok(format!("{} peers", connection_count))
}

async fn example_performance_metrics(client: &Client) -> Result<()> {
	let start = Instant::now();
	client.get_block_count().await?;
	let bc_time = start.elapsed();

	let start = Instant::now();
	client.get_version().await?;
	let ver_time = start.elapsed();

	println!("   Operation Latencies:");
	println!("   • get_block_count: {:?}", bc_time);
	println!("   • get_version: {:?}", ver_time);

	println!();
	Ok(())
}

/// Check every new block within the observation window.
async fn example_blockchain_monitoring(client: &Client) -> Result<()> {
	let first = client.get_block_height().await?;
	let mut last = first;
	println!("Watching the chain for 10 seconds from block {first}");
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	let watch = async {
		while tokio::time::Instant::now() < deadline {
			sleep(Duration::from_secs(2)).await;
			let height = client.get_block_height().await?;
			if height < last {
				eprintln!("Node height went backwards from {last} to {height}");
				continue;
			}
			while last < height {
				let next = last + 1;
				let hashes = client.get_block_transaction_hashes(next).await?;
				println!("Block {next} contains {} transactions", hashes.len());
				last = next;
			}
		}
		Ok::<(), neo3::neo_clients::ProviderError>(())
	};
	if let Ok(result) = tokio::time::timeout_at(deadline, watch).await {
		result?;
	}
	println!("Read {} new blocks through height {last}", last - first);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn progress_reports_counts_without_assuming_the_node_is_synced() {
		assert!(describe_progress(0, 1).contains("counts match"));
		assert!(describe_progress(42, 45).contains("2 headers ahead"));
		assert!(describe_progress(42, 42).contains("recheck"));
	}
}
