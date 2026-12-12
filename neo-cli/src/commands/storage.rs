//! Shared implementation of contract and blockchain storage reads.
use super::wallet::CliState;
use crate::errors::CliError;
use neo3::neo_clients::APITrait;
use primitive_types::H160;
use std::io::{self, Write};

#[derive(clap::Args, Debug)]
pub struct Paging {
	/// Starting index provided by the node
	#[arg(long, default_value_t = 0)]
	start: u64,

	/// Read at most this many pages, returning a JSON array
	#[arg(long,value_parser=clap::value_parser!(u32).range(1..),conflicts_with="all")]
	pages: Option<u32>,

	/// Follow every continuation index, returning a JSON array
	#[arg(long)]
	all: bool,
}

pub(super) async fn read(state: &CliState, hash: H160, key: &str) -> Result<(), CliError> {
	let value = state
		.get_rpc_client()?
		.get_storage(hash, key)
		.await
		.map_err(|err| CliError::Rpc(format!("Failed to get storage: {err}")))?;
	let mut out = io::stdout().lock();
	if state.json_output {
		serde_json::to_writer(&mut out, &value)?;
		writeln!(out)?;
	} else {
		writeln!(out, "{value}")?;
	}
	Ok(())
}

pub(super) async fn find(
	state: &CliState,
	hash: H160,
	prefix: &str,
	paging: Paging,
) -> Result<(), CliError> {
	let mut cursor = state.get_rpc_client()?.storage_cursor(hash, prefix, paging.start)?;
	let array = paging.all || paging.pages.is_some();
	let mut remaining = if paging.all { u64::MAX } else { u64::from(paging.pages.unwrap_or(1)) };
	let mut first = true;
	let mut out = io::BufWriter::new(io::stdout());
	while let Some(index) = cursor.next_index() {
		if remaining == 0 {
			break;
		}
		let page = match cursor.next_page().await {
			Ok(Some(page)) => page,
			Ok(None) => break,
			Err(err) => {
				// Keep earlier, complete pages consumable after an interrupted scan.
				if array && !first {
					writeln!(out, "]")?;
					out.flush()?;
				}
				return Err(CliError::Rpc(format!(
					"Storage scan failed at --start {index}: {err}"
				)));
			},
		};
		if array {
			write!(out, "{}", if first { "[" } else { "," })?;
		}
		if state.json_output {
			serde_json::to_writer(&mut out, &page)?;
		} else {
			serde_json::to_writer_pretty(&mut out, &page)?;
		}
		first = false;
		remaining -= 1;
		out.flush()?;
	}
	if array {
		write!(out, "]")?;
	}
	writeln!(out)?;
	out.flush()?;
	Ok(())
}
