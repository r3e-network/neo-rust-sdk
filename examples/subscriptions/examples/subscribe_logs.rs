//! Read NeoGo JSON-RPC events from a WebSocket endpoint.
//! Pass the node's ws:// or wss:// URL as the first argument, or set NEO_WS_URL.
//! The node can announce notifications for both transactions and blocks.
//! Use historical event queries to check execution status and recover gaps.

use eyre::{Result, eyre};
use neo3::sdk::{
	Token,
	websocket::{NeoGoEvent, NeoGoFeed, NeoGoStream},
};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
	let endpoint = std::env::args()
		.nth(1)
		.or_else(|| std::env::var("NEO_WS_URL").ok())
		.ok_or_else(|| eyre!("Pass a NeoGo WebSocket URL or set NEO_WS_URL"))?;
	let feeds = [
		NeoGoFeed::Blocks,
		NeoGoFeed::Notifications {
			contract: Some(Token::GAS.contract_hash()),
			name: Some("Transfer".to_owned()),
		},
	];
	let mut stream = NeoGoStream::connect(&endpoint, feeds).await?;
	let watch = async {
		let mut blocks = 0;
		while blocks < 3 {
			match stream.next_event().await? {
				NeoGoEvent::Block { index, hash, transactions, .. } => {
					blocks += 1;
					println!("Block {index}  {hash:#x}  {} transactions", transactions.len());
				},
				NeoGoEvent::Notification { container, event_name, state, .. } => {
					println!("GAS {event_name}  container {container:#x}  {state:?}");
				},
				NeoGoEvent::Transaction { .. } | NeoGoEvent::Execution { .. } => {
					unreachable!("Only blocks and notifications requested")
				},
			}
		}
		Ok::<_, neo3::sdk::websocket::NeoGoError>(())
	};
	let result = tokio::time::timeout(Duration::from_secs(30), watch).await;
	let closed = stream.close().await;
	match result {
		Ok(result) => result?,
		Err(_) => eprintln!("30-second monitoring window ended"),
	}
	closed?;
	Ok(())
}
