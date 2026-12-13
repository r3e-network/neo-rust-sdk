mod support;

use neo3::{neo_clients::APITrait, sdk::DecimalAmount};
use std::time::{Duration, Instant};

/// This example demonstrates comprehensive Neo N3 node connectivity and blockchain querying.
/// It includes connection handling, failover, performance monitoring, and various RPC operations.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	println!("🌐 Neo N3 Node Connection Example");
	println!("==================================\n");

	// 1. Multi-endpoint connection with failover
	println!("📡 1. Establishing connection with failover support...");
	let client = support::connect_testnet().await?;

	// 2. Get comprehensive node information
	println!("\n📊 2. Retrieving node information...");
	let version = client.get_node_version().await?;
	println!("   🏷️  Node version: {}", version.user_agent);
	let protocol = &version.protocol;
	println!("   🌐 Network: {}", protocol.network);
	println!("   ⏱️  Block time: {}ms", protocol.milliseconds_per_block);
	println!("   📦 Max traceable blocks: {}", protocol.max_traceable_blocks);
	println!("   🔢 Address version: {}", protocol.address_version);

	// 3. Query current blockchain state
	println!("\n🔗 3. Querying blockchain state...");

	let height = client.get_block_height().await?;
	println!("   📦 Current block height: {height}");

	// Get best block hash
	let best_hash = client.get_best_block_hash().await?;
	println!("   🔝 Best block hash: {best_hash:#x}");

	// Get state height
	match client.get_state_height().await {
		Ok(state_height) => {
			let local = state_height
				.local_root_index
				.map_or_else(|| "none".to_string(), |idx| idx.to_string());
			let validated = state_height
				.validated_root_index
				.map_or_else(|| "none".to_string(), |idx| idx.to_string());
			println!("   📊 Local state height: {local}");
			println!("   🌐 Validated state height: {validated}");
		},
		Err(_) => println!("   ⚠️  State service not available"),
	}

	// 4. Examine latest block details
	println!("\n📦 4. Examining latest block...");
	let latest_block = client.get_block_by_index(height, true).await?;

	println!("   🔢 Block #{}", latest_block.index);
	println!("   📅 Timestamp: {} (milliseconds since Unix epoch)", latest_block.time);
	println!("   📏 Size: {} bytes", latest_block.size);
	println!("   🔐 Hash: {:#x}", latest_block.hash);
	println!("   ⬅️  Previous: {:#x}", latest_block.prev_block_hash);
	println!("   🌳 Merkle root: {:#x}", latest_block.merkle_root_hash);

	if let Some(witnesses) = &latest_block.witnesses {
		println!("   ✍️  Witnesses: {} signatures", witnesses.len());
	}

	// Transaction details
	if let Some(transactions) = &latest_block.transactions {
		println!("   💸 Transactions: {}", transactions.len());
		if !transactions.is_empty() {
			println!("\n   📋 Sample transactions:");
			for (idx, tx) in transactions.iter().take(3).enumerate() {
				println!("      {}. Hash: {:#x}", idx + 1, tx.hash);
				println!("         Size: {} bytes", tx.size);
				println!(
					"         Network fee: {} GAS",
					DecimalAmount::try_from_raw(tx.net_fee.clone(), 8)?.to_fixed_string()
				);
				println!(
					"         System fee: {} GAS",
					DecimalAmount::try_from_raw(tx.sys_fee.clone(), 8)?.to_fixed_string()
				);
			}
		}
	}

	// 5. Network connectivity analysis
	println!("\n🌐 5. Analyzing network connectivity...");
	let peers = client.get_peers().await?;

	println!("   📊 Network statistics:");
	println!("      • Connected peers: {}", peers.connected.len());
	println!("      • Unconnected peers: {}", peers.unconnected.len());
	println!("      • Bad peers: {}", peers.bad.len());

	if !peers.connected.is_empty() {
		println!("\n   🔗 Sample connected peers:");
		for (idx, peer) in peers.connected.iter().take(5).enumerate() {
			println!("      {}. {}:{}", idx + 1, peer.address, peer.port);
		}
	}

	// 6. Memory pool status
	println!("\n🏊 6. Checking memory pool...");
	match client.get_raw_mempool().await {
		Ok(mempool) => {
			let total_tx = mempool.verified.len() + mempool.unverified.len();
			println!("   📊 Mempool size: {total_tx} transactions");
			if !mempool.verified.is_empty() || !mempool.unverified.is_empty() {
				println!("   📋 Sample pending transactions:");
				for (idx, tx_hash) in
					mempool.verified.iter().chain(mempool.unverified.iter()).take(3).enumerate()
				{
					println!(
						"      {}. {:#x}",
						idx + 1,
						neo3::neo_types::h256_from_uint256(tx_hash)
					);
				}
			}
		},
		Err(e) => println!("   ⚠️  Mempool unavailable: {e}"),
	}

	// 7. Native contract states
	println!("\n📜 7. Querying native contracts...");
	match client.get_native_contracts().await {
		Ok(contracts) => {
			for contract in contracts {
				println!(
					"   {}  {}  {:#x}",
					contract.id,
					contract.manifest().name,
					contract.hash()
				);
			}
		},
		Err(err) => eprintln!("Native contract list unavailable ({err})"),
	}

	// 8. Performance benchmarking
	println!("\n⚡ 8. Performance benchmarking...");
	let iterations = 3u32;
	let mut total_time = Duration::ZERO;

	for i in 0..iterations {
		let start = Instant::now();
		let _ = client.get_block_count().await?;
		let elapsed = start.elapsed();
		total_time += elapsed;

		if i == 0 {
			println!("   🏃 Running {iterations} iterations...");
		}
	}

	let avg_time = total_time / iterations;
	println!("   ⏱️  Average response time: {}ms", avg_time.as_millis());
	if !avg_time.is_zero() {
		println!("   Sequential requests per second: {:.1}", avg_time.as_secs_f64().recip());
	}

	// 9. Test multiple networks
	println!("\n🌍 9. Testing multiple networks...");

	// Test MainNet
	print!("   🔷 MainNet: ");
	match test_mainnet().await {
		Ok((height, time)) => println!("✅ Height: {height}, Response: {time}ms"),
		Err(e) => println!("❌ Failed: {e}"),
	}

	// Test TestNet (already connected)
	print!("   🔶 TestNet: ");
	println!("✅ Height: {height}, Connected");

	// 10. Advanced RPC operations
	println!("\n🔧 10. Advanced RPC operations...");

	// Get validators
	match client.get_next_block_validators().await {
		Ok(validators) => {
			println!("   👥 Active validators: {}", validators.len());
			for (idx, validator) in validators.iter().take(3).enumerate() {
				println!("      {}. Public key: {}", idx + 1, validator.public_key);
				println!("         Votes: {}", validator.votes);
			}
		},
		Err(_) => println!("   ⚠️  Validator info unavailable"),
	}

	// Get committee
	match client.get_committee().await {
		Ok(committee) => {
			println!("   🏛️  Committee size: {} members", committee.len());
		},
		Err(_) => println!("   ⚠️  Committee info unavailable"),
	}

	println!("\n✅ Node connection example completed!");
	println!("💡 Successfully demonstrated comprehensive node connectivity and querying");

	Ok(())
}

/// Include network verification in the connection time.
async fn test_mainnet() -> Result<(u32, u128), Box<dyn std::error::Error>> {
	let start = Instant::now();
	let height = tokio::time::timeout(Duration::from_secs(10), async {
		neo3::sdk::Neo::mainnet().await?.get_block_height().await
	})
	.await??;
	Ok((height, start.elapsed().as_millis()))
}
