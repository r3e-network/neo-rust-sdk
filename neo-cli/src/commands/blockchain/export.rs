use crate::commands::output_json;
use crate::{
	errors::CliError,
	utils_core::{print_info, print_success},
};
use neo3::neo_clients::{APITrait, BlockId, JsonRpcProvider, MAX_RPC_BATCH_SIZE, RpcClient};
use std::{io, io::Write, path::PathBuf};

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn export_end(start: u32, end: Option<u32>, count: u32) -> Result<u32, CliError> {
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

pub(super) async fn export_blockchain(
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
		return output_json(state, &summary);
	}
	print_success(&format!(
		"Blockchain data exported to: {:?} ({} blocks)",
		summary.path, summary.exported
	));
	Ok(())
}

#[derive(Debug, serde::Serialize)]
pub(super) struct ExportSummary {
	path: PathBuf,
	start: u32,
	end: u32,
	exported: u64,
	batch_size: u32,
}

/// Write a complete JSON document beside the destination before replacing it.
pub(super) fn write_export(
	path: &std::path::Path,
	block: &impl serde::Serialize,
) -> Result<(), CliError> {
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

pub(super) async fn export_blocks(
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
