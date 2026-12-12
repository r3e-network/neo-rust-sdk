//! Scan the latest 15 TestNet blocks for native token notifications.
//! Requires ApplicationLogs. Read each transaction log once and apply all
//! filters locally. Only report totals after the whole range succeeds.

use eyre::{Result, WrapErr, ensure};
use neo3::{
	neo_builder::GAS_TOKEN_HASH,
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::ContractEventQuery,
	prelude::H256,
	sdk::Neo,
};
use std::{collections::BTreeMap, ops::RangeInclusive, time::Duration};

#[derive(Default, Debug)]
struct Summary {
	// A sorted map makes results reproducible across runs.
	by_type: BTreeMap<(&'static str, String), usize>,
	transfers: Vec<(u32, H256, &'static str)>,
	faulted: usize,
}

#[tokio::main]
async fn main() -> Result<()> {
	let neo = Neo::testnet().await?;
	let tip = neo.client().get_block_height().await?;
	let first = tip.saturating_sub(14);
	println!("Scanning TestNet blocks {first} through {tip}");
	let summary = tokio::time::timeout(Duration::from_secs(60), scan(neo.client(), first..=tip))
		.await
		.wrap_err("Timed out before completing the event scan")??;
	for (index, tx, token) in &summary.transfers {
		println!("Block {index}  {token} Transfer  {tx:#x}");
	}
	println!("{} native token transfers", summary.transfers.len());
	for ((token, name), count) in summary.by_type {
		println!("{token} {name}  {count}");
	}
	println!("Excluded {} faulted transactions", summary.faulted);
	Ok(())
}

async fn scan<P: JsonRpcProvider>(
	client: &RpcClient<P>,
	blocks: RangeInclusive<u32>,
) -> Result<Summary> {
	let neo = "ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5".parse()?;
	let contracts =
		[("GAS", ContractEventQuery::new(*GAS_TOKEN_HASH)), ("NEO", ContractEventQuery::new(neo))];
	let mut summary = Summary::default();
	for index in blocks {
		let ids = client
			.get_block_transaction_hashes(index)
			.await
			.wrap_err_with(|| format!("Could not read block {index}"))?;
		for tx in ids {
			let log = client
				.get_application_log(tx)
				.await
				.wrap_err_with(|| format!("Could not read the log for {tx:#x} in block {index}"))?;
			ensure!(!log.executions.is_empty(), "Empty log for {tx:#x} in block {index}");
			if !log.is_successful() {
				summary.faulted += 1;
				continue;
			}
			for notification in log.executions.iter().flat_map(|run| &run.notifications) {
				let Some(&(token, _)) =
					contracts.iter().find(|(_, filter)| filter.matches(notification))
				else {
					continue;
				};
				let name = &notification.event_name;
				*summary.by_type.entry((token, name.clone())).or_default() += 1;
				if name == "Transfer" {
					summary.transfers.push((index, tx, token));
				}
			}
		}
	}
	Ok(summary)
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3::neo_clients::MockProvider;
	use serde_json::json;

	#[tokio::test]
	async fn reads_each_block_and_log_once_and_excludes_faults_and_unrelated_events() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let notification = |contract: &str, name: &str| {
			json!({
				"contract":contract, "eventname":name, "state":{"type":"Array","value":[]}
			})
		};
		let gas = "0xd2a4cff31913016155e38e474a2c06d08be276cf";
		let neo = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
		for (index, state) in [(1u32, "HALT"), (2, "FAULT")] {
			let tx = H256::from_low_u64_be(index.into());
			provider.push_result_with_params(
				"getblock",
				json!([index, 1]),
				json!({
					"index":index,"tx":[{"hash":tx}],"merkleroot":tx
				}),
			);
			provider.push_result_with_params(
				"getapplicationlog",
				json!([format!("{tx:x}")]),
				json!({
					"txid":tx,"executions":[{"trigger":"Application","vmstate":state,"gasconsumed":"0",
					"notifications":[notification(gas,"Transfer"),notification(neo,"Vote"),
						notification(&"00".repeat(20),"Transfer"), notification(neo,"Transfer")]}]
				}),
			);
		}
		let summary = scan(&client, 1..=2).await.unwrap();
		let tx = H256::from_low_u64_be(1);
		assert_eq!(summary.transfers, [(1, tx, "GAS"), (1, tx, "NEO")]);
		assert_eq!(summary.by_type.len(), 3);
		assert_eq!(summary.by_type[&("NEO", "Vote".to_owned())], 1);
		assert_eq!(summary.faulted, 1);
		assert_eq!(provider.take_requests().len(), 4);
	}

	#[tokio::test]
	async fn missing_block_or_log_never_returns_a_partial_summary() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = H256::from_low_u64_be(42);
		provider.push_result_with_params(
			"getblock",
			json!([0, 1]),
			json!({
				"index":0,"tx":[],"merkleroot":H256::zero()
			}),
		);
		assert!(scan(&client, 0..=1).await.unwrap_err().to_string().contains("block 1"));
		provider.push_result_with_params(
			"getblock",
			json!([1, 1]),
			json!({
				"index":1,"tx":[{"hash":tx}],"merkleroot":tx
			}),
		);
		assert!(
			scan(&client, 0..=1)
				.await
				.unwrap_err()
				.to_string()
				.contains(&format!("{tx:#x}"))
		);
		provider.push_result("getapplicationlog", json!({"txid":tx,"executions":[]}));
		assert!(scan(&client, 0..=1).await.unwrap_err().to_string().contains("Empty log"));
	}
}
