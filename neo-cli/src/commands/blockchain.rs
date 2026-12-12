#![allow(dead_code)]
use crate::{
	errors::CliError,
	utils::{extensions::TransactionExtensions, print_info, print_success},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{Args, Subcommand};
use neo3::{
	neo_clients::{APITrait, BlockId, JsonRpcProvider, MAX_RPC_BATCH_SIZE, RpcClient},
	neo_protocol::NeoBlock,
};
use primitive_types::{H160, H256};
use std::{io, io::Write, path::PathBuf};

#[derive(Args, Debug)]
pub struct BlockchainArgs {
	#[command(subcommand)]
	pub command: BlockchainCommands,
}

#[derive(Subcommand, Debug)]
pub enum BlockchainCommands {
	/// Show chain tip, node version, mempool, and connectivity summary
	Status,

	/// Export blockchain data
	Export {
		/// Path to save the exported data
		#[arg(short, long)]
		path: PathBuf,

		/// Start block index (inclusive)
		#[arg(short, long, default_value = "0")]
		start: u32,

		/// End block index (inclusive, if not specified, exports to the latest block)
		#[arg(short, long)]
		end: Option<u32>,

		/// Blocks per HTTP request (1 disables batching, maximum 100)
		#[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=MAX_RPC_BATCH_SIZE as i64))]
		batch_size: u32,
	},

	/// Show block details
	ShowBlock {
		/// Block hash or index
		#[arg(short, long)]
		identifier: BlockId,
	},

	/// Show block header details
	ShowHeader {
		/// Block hash or index
		#[arg(short, long)]
		identifier: BlockId,
	},

	/// Print a checked N3 block or header as Base64 or hexadecimal
	RawBlock {
		/// Block hash or index
		#[arg(short, long)]
		identifier: BlockId,
		/// Fetch just the serialized header and its witness
		#[arg(long)]
		header_only: bool,
		/// Print lowercase hexadecimal instead of Base64
		#[arg(long)]
		hex: bool,
	},

	/// Show transaction information
	ShowTx {
		/// Transaction hash
		#[arg(short = 'x', long)]
		hash: String,
	},

	/// Print the block index of a transaction
	TxHeight {
		/// Transaction hash
		#[arg(short = 'x', long)]
		hash: String,
		/// Wait for inclusion and verify the hash in the block within this many seconds
		#[arg(long, value_name = "SECONDS")]
		wait: Option<std::num::NonZeroU64>,
	},

	/// Show the application log for a transaction or block
	AppLog {
		/// Transaction hash, or a block hash with --block
		#[arg(short = 'x', long)]
		hash: String,
		/// Read the OnPersist and PostPersist executions for a block
		#[arg(long)]
		block: bool,
	},

	/// Replay every execution in one block, including faults, as a JSON array
	Executions(super::events::ExecutionArgs),

	/// Print HALT notifications grouped by block execution phase as JSON
	BlockNotifications(super::events::BlockNotificationArgs),

	/// Print transaction notifications as a JSON array (requires ApplicationLogs)
	Events(super::events::EventArgs),

	/// Stream native NeoGo WebSocket events as JSON lines
	Subscribe(super::events::SubscribeArgs),

	/// Show current mempool
	Mempool,

	/// Calculate network fee for a raw transaction
	CalculateFee {
		/// Raw transaction hex
		#[arg(short = 'x', long)]
		hex: String,
	},

	/// Check and submit one signed transaction, then verify the returned ID
	SendRaw {
		/// Raw transaction hex
		#[arg(short = 'x', long)]
		hex: String,
	},

	/// Read contract storage
	GetStorage {
		/// Contract hash
		#[arg(short, long)]
		contract: String,

		/// Storage key as hex string
		#[arg(short, long)]
		key: String,
	},

	/// Find contract storage by prefix
	FindStorage {
		/// Contract hash
		#[arg(short, long)]
		contract: String,

		/// Storage key prefix as hex string
		#[arg(short, long)]
		prefix: String,

		#[command(flatten)]
		paging: super::storage::Paging,
	},

	/// Show contract details
	ShowContract {
		/// Contract hash or script hash
		#[arg(short = 'c', long)]
		hash: String,
	},
}

/// CLI state is defined in wallet.rs
#[allow(dead_code)]
pub async fn handle_blockchain_command(
	args: BlockchainArgs,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	match args.command {
		BlockchainCommands::Status => show_status(state).await,
		BlockchainCommands::Export { path, start, end, batch_size } => {
			export_blockchain(path, start, end, batch_size, state).await
		},
		BlockchainCommands::ShowBlock { identifier } => show_block(identifier, state).await,
		BlockchainCommands::ShowHeader { identifier } => show_header(identifier, state).await,
		BlockchainCommands::RawBlock { identifier, header_only, hex } => {
			show_raw_block(identifier, header_only, hex, state).await
		},
		BlockchainCommands::ShowTx { hash } => show_transaction(hash, state).await,
		BlockchainCommands::TxHeight { hash, wait } => {
			show_transaction_height(hash, wait, state).await
		},
		BlockchainCommands::AppLog { hash, block } => {
			show_application_log(hash, block, state).await
		},
		BlockchainCommands::Executions(args) => args.run(state).await,
		BlockchainCommands::BlockNotifications(args) => args.run(state).await,
		BlockchainCommands::Events(args) => args.run(state).await,
		BlockchainCommands::Subscribe(args) => args.run(state).await,
		BlockchainCommands::Mempool => show_mempool(state).await,
		BlockchainCommands::CalculateFee { hex } => calculate_network_fee(hex, state).await,
		BlockchainCommands::SendRaw { hex } => send_raw_transaction(hex, state).await,
		BlockchainCommands::GetStorage { contract, key } => {
			super::storage::read(state, parse_h160(&contract, "contract hash")?, &key).await
		},
		BlockchainCommands::FindStorage { contract, prefix, paging } => {
			super::storage::find(state, parse_h160(&contract, "contract hash")?, &prefix, paging)
				.await
		},
		BlockchainCommands::ShowContract { hash } => show_contract(hash, state).await,
	}
}

fn strip_hex_prefix(input: &str) -> &str {
	input.strip_prefix("0x").or_else(|| input.strip_prefix("0X")).unwrap_or(input)
}

pub(super) fn parse_h256(input: &str, label: &str) -> Result<H256, CliError> {
	let bytes = hex::decode(strip_hex_prefix(input))
		.map_err(|e| CliError::Input(format!("Invalid {label} hex: {e}")))?;
	if bytes.len() != 32 {
		return Err(CliError::Input(format!("{label} must be 32 bytes")));
	}
	Ok(H256::from_slice(&bytes))
}

pub(super) fn parse_h160(input: &str, label: &str) -> Result<H160, CliError> {
	let bytes = hex::decode(strip_hex_prefix(input))
		.map_err(|e| CliError::Input(format!("Invalid {label} hex: {e}")))?;
	if bytes.len() != 20 {
		return Err(CliError::Input(format!("{label} must be 20 bytes")));
	}
	Ok(H160::from_slice(&bytes))
}

async fn show_status(state: &mut crate::commands::wallet::CliState) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;

	let (version, block_count, header_count, best_hash, mempool, connections) = tokio::join!(
		rpc_client.get_node_info(),
		rpc_client.get_block_count(),
		rpc_client.get_block_header_count(),
		rpc_client.get_best_block_hash(),
		rpc_client.get_raw_mem_pool(),
		rpc_client.get_connection_count(),
	);
	let neo3::neo_protocol::NodeInfo { version, application } =
		version.map_err(|e| CliError::Network(format!("Failed to get node version: {e}")))?;
	if let Some(network) = &state.current_network {
		crate::commands::network::check_chain_id(network, version.protocol.network)?;
	}
	let block_count =
		block_count.map_err(|e| CliError::Network(format!("Failed to get block count: {e}")))?;
	let header_count =
		header_count.map_err(|e| CliError::Network(format!("Failed to get header count: {e}")))?;
	let best_hash =
		best_hash.map_err(|e| CliError::Network(format!("Failed to get best block hash: {e}")))?;
	let mempool_count = mempool.ok().map(|entries| entries.len());
	let connections = connections.ok();
	let network = state.get_network_type_string();
	if state.json_output {
		return super::output_json(
			state,
			&serde_json::json!({
				"network":network, "network_magic": version.protocol.network, "node":version.user_agent,
				"best_block_hash":best_hash,"block_count":block_count, "header_count":header_count,
				"mempool_transactions":mempool_count,"connections":connections,"application":application,
			}),
		);
	}
	println!("Network: {network}");
	println!("Node: {}", version.user_agent);
	println!("Best Block Hash: {best_hash:#x}");
	println!("Block Count: {block_count}");
	println!("Header Count: {header_count}");
	println!(
		"Mempool Transactions: {}",
		mempool_count.map_or_else(|| "Unavailable".into(), |n| n.to_string())
	);
	println!(
		"Connections: {}",
		connections.map_or_else(|| "Unavailable".into(), |n| n.to_string())
	);
	let settings = application.unwrap_or_default();
	for (label, value) in [
		("Save Invocations", settings.save_invocations),
		("Keep Only Latest State", settings.keep_only_latest_state),
		("Remove Untraceable Blocks", settings.remove_untraceable_blocks),
	] {
		println!(
			"{label}: {}",
			match value {
				Some(true) => "Yes",
				Some(false) => "No",
				None => "Not reported",
			}
		);
	}
	Ok(())
}

fn export_end(start: u32, end: Option<u32>, count: u32) -> Result<u32, CliError> {
	let tip = count
		.checked_sub(1)
		.ok_or_else(|| CliError::Network("No blocks to export".into()))?;
	let end = end.unwrap_or(tip);
	if start > end || end > tip {
		return Err(CliError::Input(format!(
			"Invalid block range {start}..={end} at height {tip}"
		)));
	}
	Ok(end)
}

async fn export_blockchain(
	path: PathBuf,
	start: u32,
	end: Option<u32>,
	batch_size: u32,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.checked_rpc_client().await?;
	if !state.json_output {
		print_info(&format!(
			"Exporting blockchain data from block {} to {}...",
			start,
			end.map_or("latest".to_string(), |e| e.to_string())
		));
	}
	let summary = export_blocks(client, path, start, end, batch_size, !state.json_output).await?;
	if state.json_output {
		return super::output_json(state, &summary);
	}
	print_success(&format!(
		"Blockchain data exported to: {:?} ({} blocks)",
		summary.path, summary.exported
	));
	Ok(())
}

#[derive(Debug, serde::Serialize)]
struct ExportSummary {
	path: PathBuf,
	start: u32,
	end: u32,
	exported: u64,
	batch_size: u32,
}

/// Write a complete JSON document beside the destination before replacing it.
fn write_export(path: &std::path::Path, block: &impl serde::Serialize) -> Result<(), CliError> {
	let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
	let mut staged = tempfile::NamedTempFile::new_in(dir)?;
	{
		let mut writer = io::BufWriter::new(staged.as_file_mut());
		serde_json::to_writer_pretty(&mut writer, block).map_err(|e| {
			CliError::Io(io::Error::other(format!("Cannot export {}: {e}", path.display())))
		})?;
		writer.flush()?;
	}
	staged.persist(path).map_err(|err| CliError::Io(err.error))?;
	Ok(())
}

async fn export_blocks(
	rpc_client: &RpcClient<impl JsonRpcProvider + 'static>,
	path: PathBuf,
	start: u32,
	end: Option<u32>,
	batch_size: u32,
	progress: bool,
) -> Result<ExportSummary, CliError> {
	if !(1..=MAX_RPC_BATCH_SIZE).contains(&(batch_size as usize)) {
		return Err(CliError::Input(format!("Expected batch size from 1 to {MAX_RPC_BATCH_SIZE}")));
	}
	let block_count = rpc_client
		.get_block_count()
		.await
		.map_err(|e| CliError::Network(format!("Failed to get block count: {}", e)))?;
	let end_block = export_end(start, end, block_count)?;

	// Create export directory if it doesn't exist
	std::fs::create_dir_all(&path).map_err(|e| CliError::Io(e))?;

	// Export blocks
	let mut previous = None;
	let mut exported = 0u64;
	let total_blocks = u64::from(end_block - start) + 1;

	for first in (start..=end_block).step_by(batch_size as usize) {
		let last = first.saturating_add(batch_size - 1).min(end_block);
		if progress {
			print!("\rExporting block {} of {}...", first, end_block);
			io::stdout().flush()?;
		}

		let rows = if batch_size == 1 {
			vec![rpc_client.get_block_by_index(first, true).await]
		} else {
			let ids: Vec<_> = (first..=last).map(BlockId::Index).collect();
			rpc_client.get_blocks_batch(&ids, true).await.map_err(|e| {
				CliError::Rpc(format!(
					"Export stopped at batch {first}..={last} after {exported} blocks: {e}"
				))
			})?
		};

		for (i, row) in (first..=last).zip(rows) {
			let block = row.map_err(|error| {
				CliError::Rpc(format!(
					"Export stopped at block {i} after {exported} blocks: {error}"
				))
			})?;
			if block.index != i {
				return Err(CliError::Rpc(format!(
					"Requested block {i}, received {}",
					block.index
				)));
			}

			if let Some(parent) = previous
				&& block.prev_block_hash != parent
			{
				return Err(CliError::Rpc(format!(
					"Export stopped at block {i}: previous hash does not match block {}. Check the chain before retrying.",
					i - 1
				)));
			}

			let block_path = path.join(format!("block_{i}.json"));
			write_export(&block_path, &block)?;
			previous = Some(block.hash);
			exported += 1;

			// Show progress
			if progress && (exported.is_multiple_of(100) || exported == total_blocks) {
				print_info(&format!(
					"Exported {}/{} blocks ({}%)",
					exported,
					total_blocks,
					(exported * 100) / total_blocks
				));
			}
		}
	}

	Ok(ExportSummary { path, start, end: end_block, exported, batch_size })
}

#[allow(dead_code)]
async fn show_block(
	identifier: BlockId,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	if !state.json_output {
		print_info(&format!("Fetching block: {identifier}"));
	}
	let block = match identifier {
		BlockId::Hash(hash) => client.get_block(hash, true).await,
		BlockId::Index(index) => client.get_block_by_index(index, true).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get block {identifier}: {e}")))?;
	if state.json_output {
		return super::output_json(state, &block);
	}
	display_block(block)
}

async fn show_header(
	identifier: BlockId,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let header = match identifier {
		BlockId::Hash(hash) => client.get_block_header(hash).await,
		BlockId::Index(index) => client.get_block_header_by_index(index).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get header {identifier}: {e}")))?;
	super::output_json(state, &header)
}

async fn show_raw_block(
	identifier: BlockId,
	header_only: bool,
	hex: bool,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let raw = match (header_only, hex, identifier) {
		(true, true, _) => client.get_block_header_bytes(identifier).await.map(hex::encode),
		(false, true, _) => client.get_block_bytes(identifier).await.map(hex::encode),
		(true, false, BlockId::Hash(hash)) => client.get_raw_block_header(hash).await,
		(true, false, BlockId::Index(index)) => client.get_raw_block_header_by_index(index).await,
		(false, false, BlockId::Hash(hash)) => client.get_raw_block(hash).await,
		(false, false, BlockId::Index(index)) => client.get_raw_block_by_index(index).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to fetch raw data for block {identifier}: {e}")))?;
	if state.json_output {
		return super::output_json(state, &raw);
	}
	println!("{raw}");
	Ok(())
}

fn display_block(block: NeoBlock) -> Result<(), CliError> {
	// Display block information
	println!("Block Hash: {:#x}", block.hash);
	println!("Block Index: {}", block.index);
	println!("Block Time: {}", block.time);
	println!("Block Size: {}", block.size);
	println!("Transaction Count: {}", block.transactions.as_ref().map_or(0, |tx| tx.len()));
	println!("Merkle Root: {:#x}", block.merkle_root_hash);
	println!("Previous Block: {:#x}", block.prev_block_hash);
	println!("Next Consensus: {}", block.next_consensus);

	// Show transactions if there are any
	if let Some(transactions) = &block.transactions
		&& !transactions.is_empty()
	{
		println!("\nTransactions:");
		for (i, tx) in transactions.iter().enumerate() {
			println!("  {}. Hash: {:#x}", i + 1, tx.hash);
		}
	}

	print_success("Block information retrieved successfully");
	Ok(())
}

#[allow(dead_code)]
async fn show_transaction(
	hash: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	if !state.json_output {
		print_info(&format!("Fetching transaction information for: {hash}"));
	}
	let rpc_client = state.get_rpc_client()?;

	let hash = parse_h256(&hash, "transaction hash")?;
	let tx = rpc_client
		.get_transaction(hash)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to retrieve transaction: {}", e)))?;

	let script = STANDARD
		.decode(&tx.script)
		.map_err(|error| CliError::Rpc(format!("Invalid Base64 transaction script: {error}")))?;
	if state.json_output {
		return super::output_json(state, &tx);
	}

	// Display transaction information
	println!("Transaction Hash: {:#x}", tx.hash);
	println!("Transaction Type: {}", tx.type_name());
	println!("Transaction Size: {}", tx.size);
	println!("Transaction Version: {}", tx.version);
	println!("Transaction Nonce: {}", tx.nonce);
	println!("Transaction Sender: {}", tx.sender);
	println!("Transaction System Fee: {}", tx.sys_fee);
	println!("Transaction Network Fee: {}", tx.net_fee);
	println!("Transaction Valid Until Block: {}", tx.valid_until_block);

	// Display signers
	println!("\nTransaction Signers ({}):", tx.signers.len());
	for (i, signer) in tx.signers.iter().enumerate() {
		println!("  {}. Account: {:#x}", i + 1, signer.account);
		println!("     Scopes: {:?}", signer.scope);
		if !signer.allowed_contracts.is_empty() {
			println!("     Allowed Contracts: {:?}", signer.allowed_contracts);
		}
		if !signer.allowed_groups.is_empty() {
			println!("     Allowed Groups: {:?}", signer.allowed_groups);
		}
	}

	// Show witnesses if any
	if !tx.witnesses.is_empty() {
		println!("\nWitnesses ({}):", tx.witnesses.len());
		for (i, witness) in tx.witnesses.iter().enumerate() {
			println!("  {}. Invocation Script: {}", i + 1, witness.invocation);
			println!("     Verification Script: {}", witness.verification);
		}
	}

	// Display script
	println!("\nTransaction Script: 0x{}", hex::encode(script));

	print_success("Transaction information retrieved successfully");
	Ok(())
}

async fn show_transaction_height(
	hash: String,
	wait: Option<std::num::NonZeroU64>,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let tx_hash = parse_h256(&hash, "transaction hash")?;
	let height = match wait {
		Some(seconds) => {
			rpc_client
				.wait_for_transaction_inclusion(
					tx_hash,
					std::time::Duration::from_secs(seconds.get()),
				)
				.await?
		},
		None => rpc_client
			.get_transaction_height(tx_hash)
			.await
			.map_err(|e| CliError::Rpc(format!("Failed to get transaction height: {e}")))?,
	};
	println!("{height}");
	Ok(())
}

async fn show_application_log(
	hash: String,
	block: bool,
	state: &crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let log = if block {
		client.get_block_application_trace(parse_h256(&hash, "block hash")?).await
	} else {
		client.get_application_trace(parse_h256(&hash, "transaction hash")?).await
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get application log: {e}")))?;
	super::output_json(state, &log)
}

async fn show_mempool(state: &mut crate::commands::wallet::CliState) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let mempool = rpc_client
		.get_raw_mempool()
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to get mempool: {}", e)))?;
	super::output_json(state, &mempool)
}

fn transaction_bytes(input: &str) -> Result<Vec<u8>, CliError> {
	let hex = strip_hex_prefix(input);
	if hex.is_empty() {
		return Err(CliError::Input("Transaction hex cannot be empty".into()));
	}
	if hex.len() > 2 * neo3::neo_config::NeoConstants::MAX_TRANSACTION_SIZE as usize {
		return Err(CliError::Input("Transaction exceeds the size limit".into()));
	}
	hex::decode(hex).map_err(|e| CliError::Input(format!("Invalid transaction hex: {e}")))
}

async fn calculate_network_fee(
	hex: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let fee = rpc_client
		.calculate_network_fee_bytes(&transaction_bytes(&hex)?)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to calculate network fee: {}", e)))?;
	super::output_json(state, &fee)
}

async fn send_raw_transaction(
	hex: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let result = submit_raw_transaction(rpc_client, &hex).await?;
	super::output_json(state, &result)
}

async fn submit_raw_transaction<P: neo3::neo_clients::JsonRpcProvider + 'static>(
	client: &neo3::neo_clients::RpcClient<P>,
	input: &str,
) -> Result<neo3::neo_protocol::RawTransaction, CliError> {
	let bytes = transaction_bytes(input)?;
	let mut tx = neo3::neo_builder::Transaction::<P>::from_bytes(&bytes)?;
	tx.network = Some(client);
	let hash = super::submit_transaction(&mut tx).await?;
	Ok(neo3::neo_protocol::RawTransaction::new(hash))
}

#[allow(dead_code)]
async fn show_contract(
	hash: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	if !state.json_output {
		print_info(&format!("Fetching contract information for: {hash}"));
	}
	let rpc_client = state.get_rpc_client()?;

	let contract_hash = parse_h160(&hash, "contract hash")?;

	let contract = rpc_client
		.get_contract_state(contract_hash)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to retrieve contract: {}", e)))?;

	if state.json_output {
		return super::output_json(state, &contract);
	}
	// Display contract information
	println!("Contract Hash: {}", contract.hash);
	println!("Contract ID: {}", contract.id);
	println!("Update Counter: {}", contract.update_counter);

	println!("\nManifest:");
	println!("  Name: {:?}", contract.manifest.name);
	println!("  Groups: {:?}", contract.manifest.groups);
	println!("  Features: {:?}", contract.manifest.features);
	println!("  Supported Standards: {:?}", contract.manifest.supported_standards);
	println!("  Trusts: {:?}", contract.manifest.trusts);

	let abi = &contract.manifest.abi;
	println!("\n  ABI Methods ({}):", abi.methods.len());
	for (i, method) in abi.methods.iter().enumerate() {
		println!("    {}. {} ({} parameters)", i + 1, method.name, method.parameters.len());
	}

	println!("\n  ABI Events ({}):", abi.events.len());
	for (i, event) in abi.events.iter().enumerate() {
		println!("    {}. {} ({} parameters)", i + 1, event.name, event.parameters.len());
	}

	println!("\nPermissions ({}):", contract.manifest.permissions.len());
	for (i, perm) in contract.manifest.permissions.iter().enumerate() {
		println!("    {}. {:?}", i + 1, perm);
	}

	print_success("Contract information retrieved successfully");
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn send_raw_checks_input_and_node_hash_and_preserves_wire_bytes() {
		use neo3::{
			neo_builder::{AccountSigner, Transaction, Witness},
			neo_clients::{MockProvider, RpcClient},
		};
		use serde_json::json;

		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = Transaction::<MockProvider>::new();
		tx.script = vec![0x40];
		tx.signers
			.push(AccountSigner::none_hash160(H160::from_low_u64_be(1)).unwrap().into());
		tx.valid_until_block = 100;
		tx.witnesses.push(Witness::default());
		let hash = tx.tx_id().unwrap();
		let bytes = tx.try_to_array().unwrap();
		let input = format!("0X{}", hex::encode(&bytes));
		for bad in ["0x", "ff", "0xZZ", &format!("{input}00")] {
			assert!(submit_raw_transaction(&client, bad).await.is_err());
		}
		assert!(provider.take_requests().is_empty());
		provider.push_result("getblockcount", json!(101));
		let expired = submit_raw_transaction(&client, &input).await.unwrap_err().to_string();
		assert!(expired.contains("height 100") && !expired.contains("tx-height"), "{expired}");
		provider.assert_request("getblockcount", json!([])).unwrap();
		assert!(provider.take_requests().is_empty());
		provider.push_result("getblockcount", json!(100));
		let params = json!([STANDARD.encode(&bytes)]);
		provider.push_result_with_params(
			"sendrawtransaction",
			params.clone(),
			json!({"hash":hash}),
		);
		assert_eq!(submit_raw_transaction(&client, &input).await.unwrap().hash, hash);
		provider.push_result_with_params(
			"sendrawtransaction",
			params,
			json!({"hash":H256::zero()}),
		);
		let err = submit_raw_transaction(&client, &input).await.unwrap_err();
		assert!(err.to_string().contains(&format!("{hash:#x}")));
		assert_eq!(
			provider.take_requests().into_iter().map(|r| r.0).collect::<Vec<_>>(),
			["getblockcount", "sendrawtransaction", "getblockcount", "sendrawtransaction"]
		);
		provider.push_result_with_params(
			"sendrawtransaction",
			json!([STANDARD.encode(&bytes)]),
			json!({}),
		);
		let err = submit_raw_transaction(&client, &input).await.unwrap_err().to_string();
		assert!(err.contains(&format!("tx-height --hash {hash:#x}")), "{err}");
	}

	#[tokio::test]
	async fn export_stops_before_writing_a_gap_or_wrong_block() {
		use neo3::neo_clients::{MockProvider, RpcClient};
		use serde_json::json;

		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().to_path_buf();
		provider.push_result("getblockcount", json!(4));
		let hash = H256::zero();
		let block = json!({
			"hash":hash, "size":123, "version":0, "previousblockhash":hash,
			"merkleroot":hash, "time":1000, "nonce":"0", "index":1,
			"nextconsensus":"test", "confirmations":1, "tx":[]
		});
		provider.push_result_with_params("getblock", json!([1, 1]), block.clone());
		let failure = export_blocks(&client, path.clone(), 1, None, 1, false).await.unwrap_err();
		assert!(failure.to_string().contains("stopped at block 2 after 1"));
		assert!(path.join("block_1.json").is_file());
		assert!(!path.join("block_2.json").exists());
		assert_eq!(provider.take_requests().len(), 3);
		provider.push_result_with_params("getblock", json!([2, 1]), block);
		assert!(export_blocks(&client, path.clone(), 2, Some(2), 1, false).await.is_err());
		assert!(!path.join("block_2.json").exists());
	}

	#[test]
	fn failed_export_keeps_the_previous_file_and_removes_staging_files() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("block_1.json");
		std::fs::write(&file, b"original").unwrap();
		let invalid = std::collections::BTreeMap::from([((1, 2), "invalid JSON key")]);
		assert!(write_export(&file, &invalid).is_err());
		assert_eq!(std::fs::read(&file).unwrap(), b"original");
		assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
	}

	#[tokio::test]
	async fn export_stops_at_a_disconnected_parent_without_overwriting_the_next_file() {
		use neo3::neo_clients::{MockProvider, RpcClient};
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("block_2.json");
		std::fs::write(&file, b"previous").unwrap();
		provider.push_result("getblockcount", json!(3));
		for index in [1u8, 2] {
			provider.push_result_with_params(
				"getblock",
				json!([index, 1]),
				json!({
					"hash":H256::repeat_byte(index), "size":123, "version":0, "previousblockhash":H256::zero(),
					"merkleroot":H256::zero(), "time":1000, "nonce":"0", "index":index,
					"nextconsensus":"test", "confirmations":1, "tx":[]
				}),
			);
		}
		let err = export_blocks(&client, dir.path().to_owned(), 1, None, 1, false)
			.await
			.unwrap_err();
		assert!(err.to_string().contains("previous hash"), "{err}");
		assert_eq!(std::fs::read(file).unwrap(), b"previous");
	}

	#[test]
	fn export_bounds_are_inclusive_and_must_exist() {
		assert_eq!(export_end(0, None, 1).unwrap(), 0);
		assert_eq!(export_end(1, Some(2), 3).unwrap(), 2);
		assert!(export_end(0, None, 0).is_err());
		assert!(export_end(2, Some(1), 5).is_err());
		assert!(export_end(0, Some(u32::MAX), u32::MAX).is_err());
	}

	#[test]
	fn hashes_round_trip_without_truncation() {
		let hash = H256::repeat_byte(0x42);
		for prefix in ["", "0x", "0X"] {
			let text = format!("{prefix}{hash:x}");
			assert_eq!(text.parse::<BlockId>().unwrap(), BlockId::Hash(hash));
			assert_eq!(parse_h256(&text, "transaction hash").unwrap(), hash);
		}
		assert!(parse_h256("0x12", "transaction hash").is_err());
	}
}
