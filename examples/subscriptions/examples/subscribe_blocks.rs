//! Poll TestNet for up to six new blocks over a 30-second window.
//! This short example assumes a single advancing chain. A persistent monitor
//! should also verify parent hashes and reconcile chain reorganizations.

use eyre::ensure;
use neo3::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_protocol::NeoBlock,
};
use std::time::Duration;
use tokio::time::{MissedTickBehavior, interval, timeout};

#[tokio::main]
async fn main() -> eyre::Result<()> {
	let client = RpcClient::new(HttpProvider::new("https://testnet1.neo.coz.io:443/")?);
	let count = timeout(Duration::from_secs(10), client.get_block_count()).await??;
	let mut monitor = BlockMonitor::new(count);
	println!("Monitoring TestNet from block {count} for up to 30 seconds");

	let mut ticks = interval(Duration::from_secs(5));
	ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
	ticks.tick().await; // The initial count already sampled the chain tip.
	let watch = async {
		while monitor.processed < 6 {
			ticks.tick().await;
			let remaining = 6 - monitor.processed;
			if let Err(error) = monitor.poll(&client, remaining, print_block).await {
				eprintln!("Retrying from block {} on the next poll: {error}", monitor.next_index);
			}
		}
	};
	if timeout(Duration::from_secs(30), watch).await.is_err() {
		println!("Monitoring window ended");
	}
	println!(
		"Received {} blocks containing {} transactions",
		monitor.processed, monitor.transactions
	);
	if let Some(seconds) = monitor.average_seconds() {
		println!("Mean block interval: {seconds:.3} s");
	}
	Ok(())
}

#[derive(Default)]
struct BlockMonitor {
	next_index: u32,
	processed: usize,
	transactions: usize,
	first_time: Option<u64>,
	last_time: Option<u64>,
}

impl BlockMonitor {
	fn new(count: u32) -> Self {
		// The block count is one past the last zero-based block index.
		Self { next_index: count, ..Self::default() }
	}

	async fn poll(
		&mut self,
		client: &impl APITrait,
		limit: usize,
		mut receive: impl FnMut(&NeoBlock, usize),
	) -> eyre::Result<()> {
		let count = client.get_block_count().await?;
		for index in (self.next_index..count).take(limit) {
			let block = client.get_block_by_index(index, true).await?;
			ensure!(block.index == index, "Requested block {index}, received {}", block.index);
			let transactions = block
				.transactions
				.as_ref()
				.ok_or_else(|| eyre::eyre!("Missing transaction list in block {index}"))?
				.len();

			// Advance only after delivery. A failed fetch retries this index
			// on the next poll without redelivering earlier blocks.
			receive(&block, transactions);
			self.next_index = index + 1;
			self.processed += 1;
			self.transactions += transactions;
			self.first_time.get_or_insert(block.time);
			self.last_time = Some(block.time);
		}
		Ok(())
	}

	fn average_seconds(&self) -> Option<f64> {
		if self.processed < 2 {
			return None;
		}
		let elapsed = self.last_time?.checked_sub(self.first_time?)?;
		Some(Duration::from_millis(elapsed).as_secs_f64() / (self.processed - 1) as f64)
	}
}

fn print_block(block: &NeoBlock, transactions: usize) {
	let timestamp =
		time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(block.time) * 1_000_000)
			.map_or_else(
				|_| format!("{} ms since Unix epoch", block.time),
				|time| time.to_string(),
			);
	println!(
		"Block {} ({:#x}) at {timestamp}, {transactions} transactions, {} bytes",
		block.index, block.hash, block.size
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3::{neo_clients::MockProvider, prelude::H256};
	use serde_json::{Value, json};

	fn block(index: u32, time: u64) -> Value {
		let hash = H256::zero();
		json!({
			"hash":hash, "size":123, "version":0, "previousblockhash":hash,
			"merkleroot":hash, "time":time, "nonce":"0", "index":index,
			"nextconsensus":"test", "confirmations":1,
			"tx":[{"hash":hash, "size":1, "version":0, "nonce":0, "sender":"test",
				   "sysfee":"0", "netfee":"0", "validuntilblock":100, "script":"AQ=="}]
		})
	}

	#[tokio::test]
	async fn retries_a_gap_without_losing_or_repeating_deliveries() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut monitor = BlockMonitor::new(42);
		provider.push_result("getblockcount", json!(45));
		provider.push_result_with_params("getblock", json!([42, 1]), block(42, 1000));
		let mut seen = Vec::new();
		let mut collect = |block: &NeoBlock, _| seen.push(block.index);
		assert!(monitor.poll(&client, 3, &mut collect).await.is_err());
		assert_eq!(monitor.next_index, 43);
		assert_eq!(monitor.average_seconds(), None);
		provider.push_result_with_params("getblock", json!([43, 1]), block(43, 2500));
		monitor.poll(&client, 1, &mut collect).await.unwrap();
		assert_eq!(monitor.next_index, 44);
		assert_eq!(monitor.average_seconds(), Some(1.5));
		provider.push_result_with_params("getblock", json!([44, 1]), block(44, 5000));
		monitor.poll(&client, 3, &mut collect).await.unwrap();
		monitor.poll(&client, 3, &mut collect).await.unwrap();
		assert_eq!(seen, [42, 43, 44]);
		assert_eq!(monitor.transactions, 3);
		assert_eq!(monitor.average_seconds(), Some(2.0));
	}

	#[tokio::test]
	async fn rejects_wrong_height_and_handles_reversed_timestamps() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut monitor = BlockMonitor::new(0);
		provider.push_result("getblockcount", json!(2));
		provider.push_result_with_params("getblock", json!([0, 1]), block(1, 1000));
		assert!(monitor.poll(&client, 2, |_, _| panic!("wrong height")).await.is_err());
		assert_eq!(monitor.next_index, 0);
		provider.push_result_with_params("getblock", json!([0, 1]), block(0, 2000));
		provider.push_result_with_params("getblock", json!([1, 1]), block(1, 1000));
		monitor.poll(&client, 2, |_, _| {}).await.unwrap();
		assert_eq!(monitor.average_seconds(), None);
	}
}
