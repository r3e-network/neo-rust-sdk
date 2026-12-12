//! Query recent TestNet account events without revisiting earlier pages.
//! Pass a public N3 address and, optionally, an emitting contract hash.
//! Each block and each transaction log costs a separate RPC request.

mod network;

use neo3::{neo_contract::AccountEventQuery, neo_types::ScriptHash, sdk::Network};
use std::time::Duration;

const SAMPLE_ADDRESS: &str = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut args = std::env::args().skip(1);
	let address = args.next().unwrap_or_else(|| SAMPLE_ADDRESS.to_owned());
	let mut query = AccountEventQuery::address(&address)?.event_name("Transfer");
	if let Some(contract) = args.next() {
		query = query.contract(contract.parse::<ScriptHash>()?);
	}

	if args.next().is_some() {
		return Err("Pass an address and an optional contract hash".into());
	}
	let neo = network::connect(Network::TestNet).await?;
	let tip = neo.get_block_height().await?;
	let start = tip.saturating_sub(9);
	println!("Transfer events for {address} in blocks {start} through {tip}");

	// Limit the whole scan to 30 events, delivered in pages of up to ten.
	let mut cursor = query.block_range(start, tip).page_size(10).limit(30).cursor(neo.client())?;
	let mut total = 0;
	loop {
		let page = tokio::time::timeout(Duration::from_secs(30), cursor.next_records()).await??;
		if page.is_empty() {
			break;
		}
		total += page.len();
		for record in page {
			let (tx, execution, notification) = record.position();
			println!(
				"Block {} tx {tx:#x} execution {execution} notification {notification} contract {:#x} log successful {}",
				record.event.block_index, record.event.contract, record.log_successful
			);
		}
	}
	println!("Received {total} matching events");
	Ok(())
}
