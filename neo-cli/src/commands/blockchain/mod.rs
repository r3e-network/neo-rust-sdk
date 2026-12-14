mod export;
mod queries;
#[cfg(test)]
mod tests;

#[cfg(test)]
use crate::commands::parse_h256;
use crate::{commands::parse_h160, errors::CliError};
#[cfg(test)]
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{Args, Subcommand};
use export::export_blockchain;
#[cfg(test)]
use export::{export_blocks, export_end, write_export};
use neo3::neo_clients::{BlockId, MAX_RPC_BATCH_SIZE};
#[cfg(test)]
use primitive_types::{H160, H256};
#[cfg(test)]
use queries::submit_raw_transaction;
use queries::{
	calculate_network_fee, send_raw_transaction, show_application_log, show_block, show_contract,
	show_header, show_mempool, show_raw_block, show_status, show_transaction,
	show_transaction_height,
};
use std::path::PathBuf;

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
